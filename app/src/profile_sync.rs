//! Opt-in sync for one local profile. This has its own credentials, storage
//! and worker channel. Switching or locking a profile drops the receiver.
use super::{App, Context, Dialog, Ui, chrome};
use crate::{catalog::Result, library::Profiles};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[path = "profile_sync/data.rs"]
mod data;
#[path = "profile_sync/store.rs"]
mod store;
#[path = "profile_sync/view.rs"]
mod view;
#[path = "profile_sync/wire.rs"]
mod wire;
use super::accounts::ProfileLogin;
use data::{Review, Snapshot};
pub(super) use data::{cover, portable_title};
use store::Link;
pub(super) use view::primary;
use wire::{Access, Credentials, Vault};
pub(super) use wire::{Grant, Provider};

const INTERVAL: Duration = Duration::from_secs(20);
const REVIEW_NOTICE: &str = "Review profile changes in Settings › Account.";

#[derive(Default, Clone, PartialEq)]
enum Page {
    #[default]
    Account,
    Manage,
    Accounts,
    Import,
    Devices,
    Remove(String),
    Leave,
    Delete,
    Resolve,
    Reset,
    Scope,
}
struct Incoming {
    grant: Grant,
    login: Box<ProfileLogin>,
}
struct PendingReview {
    remote: Vault,
    review: Review,
    groups: Option<[bool; 5]>,
}

enum Reply {
    Synced,
    Saved(Vault, String),
    Read(Vault),
    Removed,
    Found(Grant, Box<ProfileLogin>),
    Started(Box<Link>),
    Install(Access, Vault, Box<ProfileLogin>),
}
#[derive(Clone, Copy, PartialEq)]
enum Job {
    Sync,
    Manage,
    Enroll,
    Join,
}

pub(super) struct State {
    loaded: bool,
    link: Option<Link>,
    worker: Option<(Job, mpsc::Receiver<Result<Reply>>)>,
    deferred: Option<Vault>,
    next: Instant,
    scan: Option<Instant>,
    force_read: bool,
    revoked: bool,
    confirmed: bool,
    error: String,
    message: String,
    review: Option<PendingReview>,
    page: Page,
    device_edit: Option<String>,
    groups: [bool; 5],
    provider: Option<Provider>,
    incoming: Option<Incoming>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            loaded: false,
            link: None,
            worker: None,
            deferred: None,
            next: Instant::now(),
            scan: None,
            force_read: false,
            revoked: false,
            confirmed: false,
            error: String::new(),
            message: String::new(),
            review: None,
            page: Page::Account,
            device_edit: None,
            groups: data::DEFAULT_GROUPS,
            provider: None,
            incoming: None,
        }
    }
}

impl State {
    pub(super) fn block_switch(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|(job, _)| *job != Job::Sync)
    }
    pub(super) fn import_enabled(&self, provider: &str) -> bool {
        self.link
            .as_ref()
            .is_some_and(|l| l.base.accounts.keys().any(|p| p.label() == provider))
    }
    pub(super) fn account_page(&mut self, open_sync: bool) {
        self.incoming = None;
        self.page = if !open_sync {
            Page::Account
        } else if self.review.is_some() {
            Page::Resolve
        } else {
            Page::Manage
        };
    }
    pub(super) fn changed(&mut self) {
        self.now();
    }
    fn run(&mut self, ctx: &Context, job: Job, f: impl FnOnce() -> Result<Reply> + Send + 'static) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.worker = Some((job, rx));
        self.error.clear();
        if job != Job::Sync {
            self.message.clear();
        }
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }
    fn now(&mut self) {
        self.scan = None;
        self.next = Instant::now();
        self.error.clear();
        self.confirmed = false;
    }
    fn rename_device(&mut self, ctx: &Context, name: &str) -> Result<()> {
        let name = name.trim();
        if !wire::valid_name(name) {
            return Err("Enter a device name.".into());
        }
        let link = self.link()?;
        let id = link.access.credentials.id();
        if link
            .base
            .devices
            .iter()
            .any(|(k, d)| *k != id && d.name.eq_ignore_ascii_case(name))
        {
            return Err("Choose a different device name.".into());
        }
        let mut vault = link.base.clone();
        vault.devices.get_mut(&id).ok_or(wire::INVALID)?.name = name.to_owned();
        self.change_devices(ctx, vault)
    }
    fn link(&self) -> Result<&Link> {
        self.link.as_ref().ok_or_else(|| wire::INVALID.into())
    }
    fn status(&self) -> &'static str {
        if self.revoked {
            return "Access removed";
        }
        if self.review.is_some() {
            return "Review changes";
        }
        if self.link.as_ref().is_some_and(|l| l.paused) {
            return "Paused";
        }
        if self.error == wire::OFFLINE {
            return "Offline";
        }
        if !self.error.is_empty() {
            return "Needs attention";
        }
        if matches!(self.worker, Some((Job::Sync, _))) && !self.confirmed {
            return "Syncing";
        }
        if self.confirmed {
            "Synced"
        } else if self.link.is_some() {
            "Changes pending"
        } else {
            "Local only"
        }
    }
    fn change_devices(&mut self, ctx: &Context, mut vault: Vault) -> Result<()> {
        let link = self.link()?;
        if link.base.revision == 0 || link.paused || self.revoked || self.review.is_some() {
            return Err("Finish syncing first.".into());
        }
        let access = link.access.clone();
        let alias = link.alias.clone();
        // Device management must not commit unreviewed library changes.
        vault.snapshot = link.base.snapshot.clone();
        self.run(ctx, Job::Manage, move || {
            Ok(Reply::Saved(access.save(vault)?, alias))
        });
        Ok(())
    }
    fn disconnect(&mut self, ctx: &Context) -> Result<()> {
        let access = self.link()?.access.clone();
        self.run(ctx, Job::Manage, move || {
            access.disconnect()?;
            Ok(Reply::Removed)
        });
        Ok(())
    }
    fn unlink_account(&mut self, ctx: &Context, provider: Provider) -> Result<()> {
        let link = self.link()?.clone();
        self.run(ctx, Job::Manage, move || {
            Ok(Reply::Saved(
                link.access.unlink(link.base, provider)?,
                link.alias,
            ))
        });
        Ok(())
    }
}

impl App {
    // Reuse only a pristine, unnamed first-run profile. Never replace another
    // profile's notes, sign-ins, PIN or settings when accepting an import.
    pub(super) fn empty_default_profile(&self) -> bool {
        let slot = self.profiles.active;
        slot == 0
            && self.profiles.names.len() == 1
            && self.profiles.names[&slot] == "Default"
            && self.profiles.sync_ids.is_empty()
            && self.profiles.reconnect.is_empty()
            && self.profiles.avatars.is_empty()
            && !self.gate.protected(slot)
            && !self.accounts.has_connections()
            && self.lib.entries.is_empty()
            && self.lib.notes.is_empty()
            && Profiles::files(&self.root, slot).into_iter().all(|file| {
                file == Profiles::path(&self.root, slot)
                    || Profiles::log_paths(&self.root, slot).contains(&file)
                    || !file.try_exists().unwrap_or(true)
            })
            && serde_json::to_vec(&self.lib).is_ok_and(|v| {
                // The system theme changes light mode without editing the profile.
                let default = crate::library::Library {
                    light: self.lib.light,
                    ..Default::default()
                };
                serde_json::to_vec(&default).is_ok_and(|d| v == d)
            })
    }

    fn check_sync_account(&mut self, ctx: &Context, provider: Provider) -> Result<()> {
        if self.accounts.block_switch()
            || self.profile_sync.worker.is_some()
            || self.gate.locked()
            || self.lib.private
            || self.gate.is_guest()
        {
            return Err("Finish account sync first.".into());
        }
        let user = self
            .accounts
            .connected_user(provider)
            .ok_or("Connect your anime list first.")?
            .to_owned();
        let root = self.root.clone();
        let slot = self.profiles.active;
        self.profile_sync.run(ctx, Job::Enroll, move || {
            let login = ProfileLogin::saved(&root, slot, provider, &user)?;
            Ok(Reply::Found(login.find()?, Box::new(login)))
        });
        Ok(())
    }

    pub(super) fn import_synced_profile(
        &mut self,
        ctx: &Context,
        grant: Grant,
        login: ProfileLogin,
    ) -> Result<()> {
        let profile = grant.profile.as_ref().ok_or(wire::INVALID)?;
        if self.profiles.sync_ids.values().any(|id| id == profile) {
            return Err("This profile is already on this computer.".into());
        }
        if self.lib.private
            || self.gate.locked()
            || self.gate.is_guest()
            || self.accounts.block_switch()
            || self.profile_sync.worker.is_some()
            || self.playing.is_some()
            || self.waiting.is_some()
            || self.transfer.is_some()
            || self.together.connected()
            || self.downloads.busy()
        {
            return Err("Finish playback and syncing before importing.".into());
        }
        self.accounts.notice.clear();
        self.profile_sync.page = Page::Manage;
        self.profile_sync.run(ctx, Job::Join, move || {
            let (access, vault) = match Access::restore(&grant) {
                // A user may leave the offer open, or another device may save
                // while we join. Recheck once, only for the original profile.
                Err(e) if e == wire::EXPIRED || e == wire::STALE => {
                    let updated = login.find()?;
                    if updated.profile != grant.profile {
                        return Err("This account’s profile changed. Connect again.".into());
                    }
                    Access::restore(&updated)?
                }
                result => result?,
            };
            Ok(Reply::Install(access, vault, Box::new(login)))
        });
        Ok(())
    }

    fn start_sync(&mut self, ctx: &Context, grant: Grant) -> Result<()> {
        let slot = self.profiles.active;
        if self.lib.private || self.gate.locked() || self.gate.is_guest() {
            return Err("Select a profile first.".into());
        }
        let s = &mut self.profile_sync;
        if let Some(link) = &s.link {
            if link.paused || s.review.is_some() || s.revoked {
                return Err("Finish syncing first.".into());
            }
            link.check(&self.profiles)?;
            let link = link.clone();
            s.run(ctx, Job::Manage, move || {
                Ok(Reply::Saved(
                    link.access.enroll(link.base, grant)?,
                    link.alias,
                ))
            });
            return Ok(());
        }
        if self.profiles.sync_ids.contains_key(&slot)
            || Profiles::sync_path(&self.root, slot)
                .try_exists()
                .map_err(|e| e.to_string())?
        {
            return Err("Select an unlinked profile.".into());
        }
        let name = self.profiles.names[&slot].clone();
        let owner = Credentials::new()?;
        let snapshot = Snapshot::capture(
            &self.lib,
            name.clone(),
            self.profiles.picture(slot),
            s.groups,
            None,
            &owner.id(),
        );
        snapshot.validate()?;
        let base = Vault::new(&owner, "Desktop", snapshot)?;
        let access = Access::new(base.profile(), owner);
        self.lib
            .save(&Profiles::path(&self.root, slot))
            .map_err(|e| e.to_string())?;
        s.run(ctx, Job::Enroll, move || {
            let base = access.enroll(base, grant)?;
            Ok(Reply::Started(Box::new(Link::new(
                slot, access, base, name,
            ))))
        });
        Ok(())
    }

    fn merge_remote(&mut self, remote: Vault, accept: bool) -> Result<()> {
        let groups = self.profile_sync.review.as_ref().and_then(|r| r.groups);
        self.reconcile(remote, accept, groups)
    }
    fn change_groups(&mut self, groups: [bool; 5]) -> Result<()> {
        let link = self.profile_sync.link()?;
        if self.profile_sync.review.is_some() || self.profile_sync.worker.is_some() || link.paused {
            return Err("Finish syncing first.".into());
        }
        self.reconcile(link.base.clone(), false, Some(groups))?;
        self.profile_sync.page = if self.profile_sync.review.is_some() {
            Page::Resolve
        } else {
            Page::Manage
        };
        Ok(())
    }
    fn reconcile(&mut self, remote: Vault, accept: bool, groups: Option<[bool; 5]>) -> Result<()> {
        let s = &mut self.profile_sync;
        let mut link = s.link()?.clone();
        if let Some(groups) = groups {
            link.set_groups(groups);
        }
        let local = link.capture(&self.profiles, &self.lib)?;
        let choices = s
            .review
            .as_ref()
            .filter(|p| accept && p.review.local.same(&local))
            .map_or(&[][..], |p| p.review.conflicts.as_slice());
        let (merged, conflicts) =
            data::merge(&link.base.snapshot, &local, &remote.snapshot, choices)?;
        if conflicts.iter().any(|c| c.choice.is_none()) {
            if s.review.is_none() && s.page != Page::Scope {
                self.notice = REVIEW_NOTICE.into();
            }
            s.review = Some(PendingReview {
                remote,
                review: Review { local, conflicts },
                groups,
            });
            if accept {
                s.message = "This profile changed. Review it again.".into();
            }
            return Ok(());
        }
        let slot = self.profiles.active;
        let mut profiles = self.profiles.clone();
        let mut lib = self.lib.clone();
        merged.apply(&mut lib, Some(&local), link.enabled)?;
        let name = store::unique_name(&profiles, slot, &merged.name);
        profiles.names.insert(slot, name.clone());
        profiles.avatars.insert(slot, merged.avatar);
        let pending = !merged.same(&remote.snapshot);
        if !merged.same(&local) {
            lib.save(&Profiles::path(&self.root, slot))
                .map_err(|e| e.to_string())?;
            if let Err(e) = profiles.save(&self.root) {
                let _ = self.lib.save(&Profiles::path(&self.root, slot));
                return Err(e.to_string());
            }
            self.lib = lib;
            self.profiles = profiles;
        }
        if merged.name == remote.snapshot.name {
            link.alias = name;
        }
        link.base = remote;
        link.save(&self.root)?;
        s.link = Some(link);
        s.review = None;
        if s.page == Page::Resolve {
            s.message.clear();
        }
        s.confirmed = !pending;
        s.next = Instant::now() + if pending { Duration::ZERO } else { INTERVAL };
        s.scan = (!pending).then_some(self.save_at);
        if s.page == Page::Resolve {
            s.page = Page::Manage;
        }
        self.invalidate_lists();
        Ok(())
    }

    fn apply_reply(&mut self, ctx: &Context, job: Job, reply: Reply) -> Result<()> {
        let s = &mut self.profile_sync;
        s.error.clear();
        match reply {
            Reply::Read(vault) => return self.merge_remote(vault, false),
            Reply::Synced => {
                s.confirmed = true;
                s.next = Instant::now() + INTERVAL;
            }
            Reply::Saved(vault, alias) => {
                let mut link = s.link()?.clone();
                link.check(&self.profiles)?;
                link.base = vault;
                link.alias = alias;
                link.save(&self.root)?;
                s.link = Some(link);
                s.confirmed = true;
                s.next = Instant::now() + INTERVAL;
                if job == Job::Manage {
                    s.device_edit = None;
                    s.message.clear();
                    if matches!(s.page, Page::Remove(_)) {
                        s.page = Page::Devices;
                    }
                }
            }
            Reply::Removed => {
                Link::clear(&self.root, &mut self.profiles)?;
                *s = State {
                    loaded: true,
                    ..Default::default()
                };
            }
            Reply::Found(grant, login) => {
                if self.accounts.connected_user(login.provider) != Some(login.user()) {
                    return Err("Account changed. Try again.".into());
                }
                if let Some(profile) = &grant.profile {
                    if self.profiles.sync_ids.values().any(|id| id == profile) {
                        return Err("This profile is already on this computer.".into());
                    }
                    if s.link.is_some() {
                        return Err("This account already syncs another profile.".into());
                    }
                    s.incoming = Some(Incoming { grant, login });
                    s.page = Page::Import;
                } else {
                    return self.start_sync(ctx, grant);
                }
            }
            Reply::Started(link) => {
                link.register(&self.root, &mut self.profiles)?;
                s.link = Some(*link);
                s.confirmed = true;
                s.loaded = true;
                s.page = Page::Manage;
                s.next = Instant::now();
            }
            Reply::Install(access, vault, login) => {
                let result = self.install_synced_profile(ctx, &access, vault, &login);
                if result.is_err()
                    && !self
                        .profiles
                        .sync_ids
                        .values()
                        .any(|p| p == &access.profile)
                {
                    // A failed disk write must not permanently use up a device slot.
                    thread::spawn(move || {
                        let _ = access.disconnect();
                    });
                }
                return result;
            }
        }
        Ok(())
    }

    fn install_synced_profile(
        &mut self,
        ctx: &Context,
        access: &Access,
        vault: Vault,
        login: &ProfileLogin,
    ) -> Result<()> {
        if self
            .profiles
            .sync_ids
            .values()
            .any(|p| p == &access.profile)
        {
            return Err("This profile is already on this computer.".into());
        }
        if self.playing.is_some()
            || self.waiting.is_some()
            || self.transfer.is_some()
            || self.downloads.busy()
            || self.together.connected()
            || self.accounts.block_switch()
        {
            return Err("Finish playback and syncing before importing.".into());
        }
        let empty = self.empty_default_profile();
        if !empty {
            self.lib
                .save(&Profiles::path(&self.root, self.profiles.active))
                .map_err(|e| e.to_string())?;
        }
        let slot = Link::install(
            &self.root,
            &mut self.profiles,
            access.clone(),
            vault,
            empty,
            login,
        )?;
        if login.moves_anilist(self.profiles.active) && self.lib.public_user == login.user() {
            self.lib.public_user.clear();
            self.friends = Default::default();
            self.lib
                .save(&Profiles::path(&self.root, self.profiles.active))
                .map_err(|e| e.to_string())?;
        }
        self.activate_saved_profile(ctx, slot)
            .map_err(|e| e.to_string())?;
        self.dialog = None;
        self.notice = format!("Imported {}.", self.profiles.names[&slot]);
        Ok(())
    }

    fn send_or_read(&mut self, ctx: &Context) -> Result<()> {
        let s = &mut self.profile_sync;
        let link = s.link()?;
        link.check(&self.profiles)?;
        let access = link.access.clone();
        let revision = link.base.revision;
        let mut next = None;
        if !s.force_read && (s.scan != Some(self.save_at) || revision == 0) {
            let local = link.capture(&self.profiles, &self.lib)?;
            if revision == 0 || !local.same(&link.base.snapshot) {
                let mut vault = link.base.clone();
                vault.snapshot = local;
                next = Some(vault);
            }
        }
        let alias = self.profiles.names[&self.profiles.active].clone();
        if !s.force_read {
            s.scan = Some(self.save_at);
        }
        s.force_read = false;
        if next.is_some() {
            s.confirmed = false;
        }
        s.run(ctx, Job::Sync, move || {
            if let Some(vault) = next {
                return access.save(vault).map(|v| Reply::Saved(v, alias));
            }
            Ok(match access.read(revision)? {
                Some(vault) => Reply::Read(vault),
                None => Reply::Synced,
            })
        });
        Ok(())
    }

    pub(super) fn profile_sync_tick(&mut self, ctx: &Context) {
        if self.gate.locked() || self.gate.is_guest() || self.lib.private {
            return;
        }
        let s = &mut self.profile_sync;
        if !s.loaded {
            s.loaded = true;
            match Link::load(&self.root, &self.profiles) {
                Ok(link) => s.link = link,
                Err(e) => s.error = e,
            }
        }
        let now = Instant::now();
        let editing = self.accounts.block_switch()
            || self.accounts.choosing_profile()
            || self.playing.is_some()
            || self.dirty
            || self.dialog.is_some_and(|d| d != Dialog::Settings)
            || self.profile_name.is_some();
        if s.deferred.is_some() && s.worker.is_none() {
            if s.link.as_ref().is_some_and(|l| l.paused) {
                return;
            }
            if editing {
                ctx.request_repaint_after(Duration::from_secs(1));
                return;
            }
            let remote = s.deferred.take().unwrap();
            if let Err(e) = self.merge_remote(remote, false) {
                self.profile_sync.error = e;
                self.profile_sync.next = now + INTERVAL;
            }
            ctx.request_repaint();
            return;
        }
        if let Some((job, rx)) = &s.worker {
            let job = *job;
            let response = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(wire::OFFLINE.into()),
            };
            s.worker = None;
            // Accept acknowledgements while playback continues. Only a pull
            // that could replace the current edit needs to wait.
            if editing && let Ok(Reply::Read(remote)) = response {
                s.deferred = Some(remote);
                s.confirmed = false;
                ctx.request_repaint_after(Duration::from_secs(1));
                return;
            }
            if let Err(e) = response.and_then(|r| self.apply_reply(ctx, job, r)) {
                let s = &mut self.profile_sync;
                if matches!(job, Job::Sync | Job::Manage) {
                    s.scan = None;
                    s.confirmed = false;
                    s.revoked = e == wire::DENIED;
                    s.force_read = e == wire::STALE;
                    s.next = now
                        + if s.force_read {
                            Duration::ZERO
                        } else {
                            Duration::from_secs(30)
                        };
                    if e == wire::STALE && job == Job::Sync {
                        ctx.request_repaint();
                        return;
                    }
                }
                if job == Job::Join {
                    s.page = Page::Account;
                    self.accounts.notice = e;
                    ctx.request_repaint();
                    return;
                }
                s.error = e;
            }
            ctx.request_repaint();
            return;
        }

        let Some(link) = &s.link else {
            return;
        };
        if link.paused || s.revoked || s.review.is_some() {
            return;
        }
        if s.scan.is_some_and(|at| at != self.save_at) {
            s.confirmed = false;
            if self.playing.is_none() {
                s.next = s.next.min(self.save_at + Duration::from_secs(2));
            }
        }
        if now < s.next {
            ctx.request_repaint_after(s.next - now);
        } else if self.dirty || self.accounts.block_switch() || self.accounts.choosing_profile() {
            ctx.request_repaint_after(Duration::from_secs(1));
        } else if let Err(e) = self.send_or_read(ctx) {
            let s = &mut self.profile_sync;
            s.error = e;
            s.next = now + Duration::from_secs(30);
            ctx.request_repaint_after(Duration::from_secs(30));
        }
    }
}
