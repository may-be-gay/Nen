use super::data::Snapshot;
use crate::catalog::{self, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use crypto_box::{PublicKey, SecretKey, aead::OsRng};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
};

pub(super) const STALE: &str = "Another device made changes.";
pub(super) const DENIED: &str = "This device no longer has access.";
pub(super) const EXPIRED: &str = "Sign-in check expired. Try again.";
pub(super) const OFFLINE: &str = "Profile sync unavailable.";
pub(super) const INVALID: &str = "Could not verify this profile.";
pub(super) const LIMIT: &str = "This profile is too large to sync.";
const MAX_PLAIN: u64 = 32 << 20;
const MAX_BODY: usize = (6 << 20) - 8192;
const MAX_DEVICES: usize = 12;
const SERVICE: &str = "https://nen.crygup.com/profile-sync";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::app) enum Provider {
    AniList,
    Mal,
}
impl Provider {
    pub const ALL: [Self; 2] = [Self::AniList, Self::Mal];
    pub fn label(self) -> &'static str {
        match self {
            Self::AniList => "AniList",
            Self::Mal => "MyAnimeList",
        }
    }
    pub fn named(provider: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.label() == provider)
    }
}

// A grant is short lived and never serialized to local storage. Checking
// whether a profile exists does not download its contents or link a device.
#[derive(Clone)]
pub(in crate::app) struct Grant {
    user: String,
    pub profile: Option<String>,
    pub provider: Provider,
    public: [u8; 32],
    ticket: String,
}

impl Grant {
    pub fn find(provider: Provider, bearer: &str, user: &str, setup: bool) -> Result<Option<Self>> {
        if !valid_name(user) {
            return Err(INVALID.into());
        }
        let action = if setup { "account" } else { "discover" };
        let reply = post(json!({"action":action, "provider":provider, "bearer":bearer}))?;
        let profile = match reply.get("profile") {
            Some(Value::Null) if !setup => return Ok(None),
            Some(Value::Null) => None,
            Some(Value::String(id)) => {
                decode::<32>(id)?;
                Some(id.clone())
            }
            _ => return Err(INVALID.into()),
        };
        let ticket = reply["grant"].as_str().ok_or(INVALID)?.to_string();
        decode::<32>(&ticket)?;
        let public = decode(reply["public"].as_str().ok_or(INVALID)?)?;
        Ok(Some(Self {
            profile,
            provider,
            user: user.to_owned(),
            public,
            ticket,
        }))
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 40 && !name.chars().any(char::is_control)
}

pub(super) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "Windows could not create a key.")?;
    Ok(bytes)
}
fn decode<const N: usize>(s: &str) -> Result<[u8; N]> {
    B64.decode(s)
        .map_err(|_| INVALID)?
        .try_into()
        .map_err(|_| INVALID.into())
}
fn digest(data: &[u8]) -> String {
    B64.encode(Sha256::digest(data))
}

pub(super) fn pack<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let data = serde_json::to_vec(value).map_err(|_| INVALID)?;
    if data.len() as u64 > MAX_PLAIN {
        return Err(LIMIT.into());
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&data).map_err(|_| LIMIT)?;
    encoder.finish().map_err(|_| LIMIT.into())
}
pub(super) fn unpack<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut data = Vec::new();
    ZlibDecoder::new(bytes)
        .take(MAX_PLAIN + 1)
        .read_to_end(&mut data)
        .map_err(|_| INVALID)?;
    if data.len() as u64 > MAX_PLAIN {
        return Err(LIMIT.into());
    }
    serde_json::from_slice(&data).map_err(|_| INVALID.into())
}

// The access token and the private key never travel together. The relay sees
// the token over TLS. Other devices only see its hash and the public key.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Credentials {
    token: [u8; 32],
    secret: [u8; 32],
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Device {
    pub name: String,
    pub public: [u8; 32],
}
impl Credentials {
    pub fn new() -> Result<Self> {
        Ok(Self {
            token: random()?,
            secret: random()?,
        })
    }
    pub fn id(&self) -> String {
        digest(&self.token)
    }
    fn public(&self) -> [u8; 32] {
        SecretKey::from(self.secret).public_key().to_bytes()
    }
    pub fn device(&self, name: &str) -> Device {
        Device {
            name: name.to_string(),
            public: self.public(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Access {
    pub server: String,
    pub profile: String,
    pub credentials: Credentials,
}

// A random profile secret commits to the stable, public profile ID. Reject
// a replacement file even if someone sealed it to the correct recipient.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Vault {
    secret: [u8; 32],
    pub revision: u64,
    pub recovery: String,
    // Display names stay in the encrypted snapshot. The relay matches
    // accounts by verified numeric ID, even after a username change.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounts: BTreeMap<Provider, String>,
    pub devices: BTreeMap<String, Device>,
    pub snapshot: Snapshot,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    v: u8,
    revision: u64,
    nonce: String,
    keys: BTreeMap<String, String>,
    body: String,
}
impl Vault {
    pub fn next_device_name(&self) -> String {
        let mut n = self.devices.len();
        while self
            .devices
            .values()
            .any(|d| d.name.eq_ignore_ascii_case(&format!("Device {n}")))
        {
            n += 1;
        }
        format!("Device {n}")
    }
    pub fn new(owner: &Credentials, name: &str, snapshot: Snapshot) -> Result<Self> {
        Ok(Self {
            secret: random()?,
            revision: 0,
            recovery: String::new(),
            accounts: BTreeMap::new(),
            devices: BTreeMap::from([(owner.id(), owner.device(name))]),
            snapshot,
        })
    }
    pub fn profile(&self) -> String {
        digest(&self.secret)
    }

    fn seal(&self) -> Result<Record> {
        // Rotate the data key on every write, including when a device leaves.
        let key = random::<32>()?;
        let nonce = random::<24>()?;
        let data = pack(self)?;
        let aad = format!("nen/1/{}/{}", self.profile(), self.revision);
        let body = XChaCha20Poly1305::new((&key).into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &data,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| INVALID)?;
        let mut keys = BTreeMap::new();
        for (id, device) in &self.devices {
            let wrapped = PublicKey::from(device.public)
                .seal(&mut OsRng, &key)
                .map_err(|_| INVALID)?;
            keys.insert(id.clone(), B64.encode(wrapped));
        }
        let body = B64.encode(body);
        if body.len() > MAX_BODY {
            return Err(LIMIT.into());
        }
        Ok(Record {
            v: 1,
            revision: self.revision,
            nonce: B64.encode(nonce),
            keys,
            body,
        })
    }
}

// Only a fixed HTTPS host receives explicit sign-in checks. Access tokens
// are sent via stdin and never included in arguments, errors or redirects.
fn post(body: Value) -> Result<Value> {
    let bytes = serde_json::to_vec(&body).map_err(|_| INVALID)?;
    drop(body);
    if bytes.len() > (6 << 20) - 4096 {
        return Err(LIMIT.into());
    }
    let bytes = catalog::fetch_bytes(
        &format!("{SERVICE}/v1"),
        Some(&bytes),
        &[
            "-H",
            "Content-Type: application/json",
            "--proto",
            "=https",
            "--max-redirs",
            "0",
            "--max-time",
            "15",
            "--connect-timeout",
            "4",
        ],
    )
    .map_err(|_| OFFLINE)?;
    let reply: Value = serde_json::from_slice(&bytes).map_err(|_| OFFLINE)?;
    match reply["error"].as_str() {
        None if reply.is_object() => Ok(reply),
        Some("stale") => Err(STALE.into()),
        Some("denied") => Err(DENIED.into()),
        Some("expired") => Err(EXPIRED.into()),
        Some("auth") => Err("Reconnect your anime list and try again.".into()),
        Some("linked") => Err("This account is already linked to a profile.".into()),
        Some("large") => Err(LIMIT.into()),
        Some("busy" | "provider") => Err(OFFLINE.into()),
        Some("capacity") => Err("Remove a device before adding another.".into()),
        _ => Err(INVALID.into()),
    }
}

impl Access {
    pub fn new(profile: String, credentials: Credentials) -> Self {
        Self {
            server: SERVICE.to_owned(),
            profile,
            credentials,
        }
    }
    pub fn validate(&self) -> Result<()> {
        decode::<32>(&self.profile)?;
        if self.server != SERVICE {
            return Err("This profile uses a different sync service.".into());
        }
        Ok(())
    }

    fn open(&self, record: Record, known: u64, restore: Option<(&Grant, &str)>) -> Result<Vault> {
        let id = self.credentials.id();
        if record.v != 1
            || record.revision <= known
            || record.revision > i64::MAX as u64
            || !(1..=MAX_DEVICES).contains(&record.keys.len())
            || record.body.len() > MAX_BODY
        {
            return Err(INVALID.into());
        }
        let wrapped = decode::<80>(match restore {
            Some((_, wrapped)) => wrapped,
            None => record.keys.get(&id).ok_or(DENIED)?,
        })?;
        let key = SecretKey::from(self.credentials.secret)
            .unseal(&wrapped)
            .map_err(|_| INVALID)?;
        let nonce = decode::<24>(&record.nonce)?;
        let aad = format!("nen/1/{}/{}", self.profile, record.revision);
        let body = B64.decode(record.body).map_err(|_| INVALID)?;
        let plain = XChaCha20Poly1305::new_from_slice(&key)
            .map_err(|_| INVALID)?
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &body,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| INVALID)?;
        let vault: Vault = unpack(&plain)?;
        if vault.profile() != self.profile
            || vault.revision != record.revision
            || vault.accounts.values().any(|name| !valid_name(name))
            || !vault.devices.contains_key(&vault.recovery)
            || !vault.devices.keys().eq(record.keys.keys())
            || match restore {
                Some((grant, _)) => {
                    vault.devices.contains_key(&id)
                        || !vault.accounts.contains_key(&grant.provider)
                        || vault.devices[&vault.recovery].public != grant.public
                }
                None => vault
                    .devices
                    .get(&id)
                    .is_none_or(|d| d.public != self.credentials.public()),
            }
            || vault.devices.iter().any(|(key, device)| {
                decode::<32>(key).is_err()
                    || if key == &vault.recovery {
                        !device.name.is_empty()
                    } else {
                        !valid_name(&device.name)
                    }
            })
        {
            return Err(INVALID.into());
        }
        vault.snapshot.validate()?;
        Ok(vault)
    }

    fn call(&self, mut body: Value) -> Result<Value> {
        self.validate()?;
        body["profile"] = json!(self.profile);
        body["token"] = json!(B64.encode(self.credentials.token));
        post(body)
    }

    pub fn read(&self, known: u64) -> Result<Option<Vault>> {
        let mut reply = self.call(json!({"action":"read","known":known}))?;
        if reply["unchanged"] == true {
            return Ok(None);
        }
        let record = serde_json::from_value(reply["record"].take()).map_err(|_| INVALID)?;
        self.open(record, known, None).map(Some)
    }
    fn write(&self, mut next: Vault, mut body: Value) -> Result<Vault> {
        if next.profile() != self.profile || next.devices.len() > MAX_DEVICES {
            return Err(INVALID.into());
        }
        next.revision = next.revision.checked_add(1).ok_or(INVALID)?;
        body["record"] = json!(next.seal()?);
        if self.call(body)?["ok"] != true {
            return Err(INVALID.into());
        }
        Ok(next)
    }
    pub fn save(&self, next: Vault) -> Result<Vault> {
        self.write(next, json!({"action":"put"}))
    }
    pub fn enroll(&self, mut vault: Vault, grant: Grant) -> Result<Vault> {
        if grant.profile.is_some() || vault.accounts.contains_key(&grant.provider) {
            return Err("This account is already linked.".into());
        }
        if vault.accounts.is_empty() {
            // The first account replaces the file recipient on legacy profiles.
            vault.devices.remove(&vault.recovery);
            vault.recovery = digest(&random::<32>()?);
            vault.devices.insert(
                vault.recovery.clone(),
                Device {
                    name: String::new(),
                    public: grant.public,
                },
            );
        } else if vault
            .devices
            .get(&vault.recovery)
            .is_none_or(|d| d.public != grant.public)
        {
            return Err(INVALID.into());
        }
        vault.accounts.insert(grant.provider, grant.user);
        self.write(vault, json!({"action":"enroll","grant":grant.ticket}))
    }
    pub fn unlink(&self, mut vault: Vault, provider: Provider) -> Result<Vault> {
        if vault.accounts.len() < 2 || vault.accounts.remove(&provider).is_none() {
            return Err("Keep one account linked.".into());
        }
        self.write(vault, json!({"action":"unlink","provider":provider}))
    }
    pub fn restore(grant: &Grant) -> Result<(Self, Vault)> {
        let profile = grant.profile.clone().ok_or(INVALID)?;
        let access = Self::new(profile, Credentials::new()?);
        let mut reply = access.call(json!({"action":"restore","grant":grant.ticket,
            "public": B64.encode(access.credentials.public())}))?;
        let record = serde_json::from_value(reply["record"].take()).map_err(|_| INVALID)?;
        let wrapped = reply["wrapped"].as_str().ok_or(INVALID)?;
        let mut vault = access.open(record, 0, Some((grant, wrapped)))?;
        vault.accounts.insert(grant.provider, grant.user.clone());
        let name = vault.next_device_name();
        vault
            .devices
            .insert(access.credentials.id(), access.credentials.device(&name));
        let vault = access.write(vault, json!({"action":"join","grant":grant.ticket}))?;
        Ok((access, vault))
    }
    pub fn delete(&self, revision: u64) -> Result<()> {
        if self.call(json!({"action":"delete","known":revision}))?["ok"] != true {
            return Err(INVALID.into());
        }
        Ok(())
    }
    // Use the current server record. Disconnecting must not publish local
    // changes or require resolving unrelated conflicts on a paused device.
    pub fn disconnect(&self) -> Result<()> {
        let mut vault = match self.read(0) {
            Ok(Some(v)) => v,
            Err(e) if e == DENIED => return Ok(()),
            Err(e) => return Err(e),
            _ => return Err(INVALID.into()),
        };
        let id = self.credentials.id();
        if id == vault.recovery {
            return Err(INVALID.into());
        }
        vault.devices.remove(&id);
        self.save(vault).map(|_| ())
    }
}
