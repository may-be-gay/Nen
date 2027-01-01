use super::{
    data::Snapshot,
    wire::{self, Access, INVALID, Vault},
};
use crate::{
    app::accounts::protect,
    catalog::Result,
    library::{Library, Profiles},
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};
use tempfile::NamedTempFile;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    slot: u32,
    pub access: Access,
    pub base: Vault,
    pub alias: String,
    pub paused: bool,
    pub enabled: [bool; 5],
    // Retain the last common state for groups paused on this computer.
    dormant: Option<Snapshot>,
}

pub(super) fn unique_name(profiles: &Profiles, slot: u32, name: &str) -> String {
    let mut value = name.to_string();
    for n in 2.. {
        if !profiles
            .names
            .iter()
            .any(|(&id, other)| id != slot && other.eq_ignore_ascii_case(&value))
        {
            break;
        }
        let suffix = format!(" ({n})");
        value = name.chars().take(40 - suffix.len()).collect::<String>() + &suffix;
    }
    value
}

impl Link {
    pub fn new(slot: u32, access: Access, base: Vault, alias: String) -> Self {
        Self {
            slot,
            access,
            enabled: base.snapshot.groups,
            base,
            alias,
            paused: false,
            dormant: None,
        }
    }

    pub fn load(root: &Path, profiles: &Profiles) -> Result<Option<Self>> {
        let slot = profiles.active;
        let Some(profile) = profiles.sync_ids.get(&slot) else {
            return Ok(None);
        };
        let bytes =
            fs::read(Profiles::sync_path(root, slot)).map_err(|_| "Missing sync connection.")?;
        let link: Self = wire::unpack(&protect(&bytes, false)?)?;
        link.access.validate()?;
        if link.slot != slot
            || &link.access.profile != profile
            || link.base.profile() != *profile
            || !link
                .base
                .devices
                .contains_key(&link.access.credentials.id())
        {
            return Err(INVALID.into());
        }
        link.base.snapshot.validate()?;
        Ok(Some(link))
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let data = protect(&wire::pack(self)?, true)?;
        let mut tmp = NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
        tmp.write_all(&data)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        tmp.persist(Profiles::sync_path(root, self.slot))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    // The saved library is the durable outbox. Only a verified server reply
    // advances the baseline. Offline changes and deletions survive a restart.
    pub fn capture(&self, profiles: &Profiles, lib: &Library) -> Result<Snapshot> {
        self.check(profiles)?;
        let name = &profiles.names[&self.slot];
        let base = &self.base.snapshot;
        let canonical = if *name == self.alias {
            base.name.clone()
        } else {
            name.clone()
        };
        let mut snapshot = Snapshot::capture(
            lib,
            canonical,
            profiles.picture(self.slot),
            self.enabled,
            Some(base),
            &self.access.credentials.id(),
        );
        if self.enabled != base.groups {
            snapshot.take_groups(base, self.enabled.map(|x| !x));
        }
        snapshot.validate()?;
        Ok(snapshot)
    }
    pub fn set_groups(&mut self, groups: [bool; 5]) {
        let suspend = std::array::from_fn(|i| self.enabled[i] && !groups[i]);
        let resume = std::array::from_fn(|i| !self.enabled[i] && groups[i]);
        let mut dormant = self.dormant.take().unwrap_or_else(Snapshot::blank);
        dormant.take_groups(&self.base.snapshot, suspend);
        // On resume, compare offline edits to the last shared values. Newer
        // changes on another device must not be mistaken for local deletes.
        self.base.snapshot.take_groups(&dormant, resume);
        dormant.take_groups(&Snapshot::blank(), resume);
        self.dormant = dormant.groups.iter().any(|x| *x).then_some(dormant);
        self.enabled = groups;
    }
    pub fn check(&self, profiles: &Profiles) -> Result<()> {
        if self.slot != profiles.active
            || profiles.sync_ids.get(&self.slot) != Some(&self.access.profile)
        {
            return Err(INVALID.into());
        }
        Ok(())
    }
    pub fn register(&self, root: &Path, profiles: &mut Profiles) -> Result<()> {
        if profiles
            .sync_ids
            .values()
            .any(|id| id == &self.access.profile)
        {
            return Err("This profile is already on this computer.".into());
        }
        if profiles.sync_ids.contains_key(&self.slot)
            || Profiles::sync_path(root, self.slot).exists()
        {
            return Err("This profile is already linked.".into());
        }
        let mut index = profiles.clone();
        index.names.insert(self.slot, self.alias.clone());
        index
            .sync_ids
            .insert(self.slot, self.access.profile.clone());
        index.avatars.insert(self.slot, self.base.snapshot.avatar);
        self.save(root)?;
        if let Err(e) = index.save(root) {
            let _ = fs::remove_file(Profiles::sync_path(root, self.slot));
            return Err(e.to_string());
        }
        *profiles = index;
        Ok(())
    }

    pub fn install(
        root: &Path,
        profiles: &mut Profiles,
        access: Access,
        vault: Vault,
        empty_default: bool,
        login: &crate::app::accounts::ProfileLogin,
    ) -> Result<u32> {
        let id = if empty_default {
            profiles.active
        } else {
            profiles.next_id(root).map_err(|e| e.to_string())?
        };
        let name = unique_name(profiles, id, &vault.snapshot.name);
        let mut lib = Library::default();
        vault
            .snapshot
            .apply(&mut lib, None, vault.snapshot.groups)?;
        let path = Profiles::path(root, id);
        let link = Self::new(id, access, vault, name);
        login.install(root, id, &mut lib, |lib| {
            lib.save(&path).map_err(|e| e.to_string())?;
            if let Err(e) = link.register(root, profiles) {
                if empty_default {
                    let _ = Library::default().save(&path);
                } else {
                    let _ = fs::remove_file(path);
                }
                return Err(e);
            }
            Ok(())
        })?;
        Ok(id)
    }

    pub fn clear(root: &Path, profiles: &mut Profiles) -> Result<()> {
        let slot = profiles.active;
        // Keep the slot linked on a sharing violation so the user can retry.
        if let Err(e) = fs::remove_file(Profiles::sync_path(root, slot))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err("Could not disconnect. Try again.".into());
        }
        let mut next = profiles.clone();
        next.sync_ids.remove(&slot);
        next.save(root).map_err(|e| e.to_string())?;
        *profiles = next;
        Ok(())
    }
}
