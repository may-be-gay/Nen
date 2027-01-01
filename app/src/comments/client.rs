use crate::{
    app::{App, accounts, now},
    catalog,
    library::ProfilePicture,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{fmt, path::PathBuf};

// Login carries provider credentials. Never derive this URL from profile
// data, links, redirects, or the configurable private sync endpoint.
const ENDPOINT: &str = "https://nen.crygup.com/comments/v1";
const MAX_RESPONSE: usize = 512 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    root: PathBuf,
    pub profile: u32,
    pub name: String,
    pub anilist: Option<String>,
    pub mal: Option<String>,
    pub picture: ProfilePicture,
}

pub(super) fn identity(app: &App) -> Option<Identity> {
    if app.lib.private || app.gate.is_guest() || app.gate.locked() {
        return None;
    }
    let (anilist, mal) = app.accounts.comment_users();
    if anilist.is_none() && mal.is_none() {
        return None;
    }
    let profile = app.profiles.active;
    Some(Identity {
        root: app.root.clone(),
        profile,
        name: app.profiles.names.get(&profile)?.clone(),
        picture: app.profiles.picture(profile),
        anilist,
        mal,
    })
}

#[derive(Clone, Deserialize)]
pub(super) struct User {
    pub id: String,
    pub name: String,
    pub avatar: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct Session {
    pub me: User,
    pub session: String,
    pub expires: u64,
    pub blocked: bool,
    #[serde(default)]
    pub blocked_until: u64,
}

#[derive(Clone, Deserialize)]
pub(super) struct Comment {
    pub id: u64,
    pub author: User,
    pub body: String,
    pub created: u64,
    pub likes: u64,
    pub dislikes: u64,
    pub vote: i8,
    pub spoiler: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct Page {
    pub items: Vec<Comment>,
    pub more: bool,
    pub me: Option<User>,
    pub blocked: bool,
    #[serde(default)]
    pub blocked_until: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Auth,
    Provider,
    Expired,
    Blocked(u64),
    Rate,
    Invalid,
    Missing,
    Duplicate,
    Unavailable,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Auth => "Check your account in Settings › Account.",
            Self::Provider | Self::Expired => "Could not verify your connected account.",
            Self::Blocked(_) => "You cannot post or vote.",
            Self::Rate => "Too many requests. Try again later.",
            Self::Invalid => "Check your entry and try again.",
            Self::Missing => "This comment is no longer available.",
            Self::Duplicate => "Already submitted.",
            Self::Unavailable => "Comments are unavailable. Try again later.",
        })
    }
}

fn request<T: DeserializeOwned>(payload: impl Serialize) -> Result<T, Error> {
    let body = serde_json::to_vec(&payload).map_err(|_| Error::Invalid)?;
    drop(payload);
    if body.len() > 48 * 1024 {
        return Err(Error::Invalid);
    }
    // Nen applies its network binding and disables curl config files.
    // Keep all credentials in the stdin body and discard transport diagnostics.
    let bytes = catalog::fetch_bytes(
        ENDPOINT,
        Some(&body),
        &[
            "--proto",
            "=https",
            "--max-redirs",
            "0",
            "--max-filesize",
            &MAX_RESPONSE.to_string(),
            "--no-fail",
            "--write-out",
            "\n%{http_code}",
            "-H",
            "Content-Type: application/json",
        ],
    )
    .map_err(|_| Error::Unavailable)?;
    let data = match bytes.strip_suffix(b"\n200") {
        Some(data) if data.len() <= MAX_RESPONSE => data,
        _ if bytes.ends_with(b"\n429") => return Err(Error::Rate),
        _ => return Err(Error::Unavailable),
    };
    let reply: Value = serde_json::from_slice(data).map_err(|_| Error::Unavailable)?;
    match reply["ok"].as_bool() {
        Some(true) => serde_json::from_value(reply).map_err(|_| Error::Unavailable),
        Some(false) => Err(match reply["error"].as_str() {
            Some("auth") => Error::Auth,
            Some("provider") => Error::Provider,
            Some("expired") => Error::Expired,
            Some("blocked") => Error::Blocked(reply["blocked_until"].as_u64().unwrap_or_default()),
            Some("rate") => Error::Rate,
            Some("invalid") => Error::Invalid,
            Some("missing") => Error::Missing,
            Some("duplicate") => Error::Duplicate,
            _ => Error::Unavailable,
        }),
        None => Err(Error::Unavailable),
    }
}

fn opaque(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_text(s: &str, max: usize, multiline: bool) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= max
        && !s.chars().any(|c| {
            matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                || (c.is_control() && !(multiline && matches!(c, '\n' | '\t')))
        })
}

impl User {
    fn check(&mut self) -> Result<(), Error> {
        if !(1..=64).contains(&self.id.len())
            || !opaque(&self.id)
            || !valid_text(&self.name, 64, false)
        {
            return Err(Error::Unavailable);
        }
        if !accounts::comment_avatar(&self.avatar) {
            self.avatar.clear();
        }
        Ok(())
    }
}

impl Comment {
    fn check(&mut self) -> Result<(), Error> {
        if !(1..=i64::MAX as u64).contains(&self.id)
            || !(1..=253_402_300_799).contains(&self.created)
            || !(-1..=1).contains(&self.vote)
            || !valid_text(&self.body, 1500, true)
        {
            return Err(Error::Unavailable);
        }
        self.author.check()
    }
}

pub(super) fn login(who: &Identity) -> Result<Session, Error> {
    if !valid_text(&who.name, 64, false) {
        return Err(Error::Invalid);
    }
    let accounts = accounts::comment_access_tokens(
        &who.root,
        who.profile,
        who.anilist.as_deref(),
        who.mal.as_deref(),
    )
    .ok_or(Error::Auth)?;
    let picture = match who.picture {
        ProfilePicture::Automatic => "auto",
        ProfilePicture::AniList => "anilist",
        ProfilePicture::MyAnimeList => "mal",
        ProfilePicture::UserIcon => "default",
    };
    let mut session: Session = request(json!({
        "op":"login", "accounts":accounts, "name":who.name, "picture":picture
    }))?;
    session.me.check()?;
    if !(20..=256).contains(&session.session.len()) || !opaque(&session.session) {
        return Err(Error::Unavailable);
    }
    let now = now();
    if session.expires <= now {
        return Err(Error::Expired);
    }
    session.expires = session.expires.min(now + 3600);
    Ok(session)
}

pub(super) fn list(
    thread: &str,
    before: Option<u64>,
    session: Option<&str>,
) -> Result<Page, Error> {
    let mut payload = json!({"op":"list", "thread":thread});
    if let Some(id) = before {
        payload["before"] = id.into();
    }
    if let Some(token) = session {
        payload["session"] = token.into();
    }
    let mut page: Page = request(payload)?;
    if page.items.len() > 25 || (page.more && page.items.is_empty()) {
        return Err(Error::Unavailable);
    }
    if let Some(me) = &mut page.me {
        me.check()?;
    }
    let mut previous = before.unwrap_or(u64::MAX);
    for item in &mut page.items {
        if item.id >= previous {
            return Err(Error::Unavailable);
        }
        item.check()?;
        previous = item.id;
    }
    Ok(page)
}

pub(super) fn nonce() -> Result<String, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

#[derive(Deserialize)]
struct Item {
    item: Comment,
}

fn changed(payload: Value) -> Result<Comment, Error> {
    let Item { mut item } = request(payload)?;
    item.check()?;
    Ok(item)
}

pub(super) fn post(
    session: &str,
    thread: &str,
    title: &str,
    body: &str,
    spoiler: bool,
    nonce: &str,
) -> Result<Comment, Error> {
    changed(json!({
        "op":"post", "session":session, "thread":thread, "title":title.chars().take(220).collect::<String>(),
        "body":body, "spoiler":spoiler, "nonce":nonce
    }))
}

pub(super) fn vote(session: &str, id: u64, vote: i8) -> Result<Comment, Error> {
    let item = changed(json!({"op":"vote", "session":session, "id":id, "vote":vote}))?;
    if item.id != id {
        return Err(Error::Unavailable);
    }
    Ok(item)
}

fn action(payload: Value) -> Result<(), Error> {
    request::<Value>(payload).map(|_| ())
}

pub(super) fn feedback(
    kind: &str,
    body: &str,
    nonce: &str,
    device: Option<&str>,
    logs: Option<&str>,
) -> Result<(), Error> {
    // No comments session, service credentials or account fields on this request.
    let build = env!("NEN_BUILD_COMMIT").get(..7).unwrap_or("dev");
    let mut message = json!({
        "op": "feedback", "kind": kind, "body": body, "nonce": nonce,
        "build": build
    });
    if let Some(device) = device {
        message["device"] = device.into();
    }
    if let Some(logs) = logs {
        if !crate::diagnostics::valid_preview(logs) {
            return Err(Error::Invalid);
        }
        message["logs"] = logs.into();
    }
    action(message)
}

pub(super) fn delete(session: &str, id: u64) -> Result<(), Error> {
    action(json!({"op":"delete", "session":session, "id":id}))
}

pub(super) fn report(
    session: &str,
    id: u64,
    target: &str,
    reason: &str,
    detail: &str,
) -> Result<(), Error> {
    action(json!({
        "op":"report", "session":session, "id":id,
        "target":target, "reason":reason, "detail":detail
    }))
}

pub(super) fn logout(session: &str) -> Result<(), Error> {
    action(json!({"op":"logout", "session":session}))
}
