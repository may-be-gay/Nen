use super::*;
#[path = "profile_picture.rs"]
mod picture;
pub(super) use picture::{comment_avatar, load_comment_avatar};
#[path = "sync_preview.rs"]
mod preview;
use crate::library::Entry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

const REQUEST_FAILED: &str = "Account request failed. Please try again later.";
const INVALID_QUERY: &str = "AniList could not process the request.";
const ANI: &str = "AniList";
const MAL: &str = "MyAnimeList";
const GRAPH: &str = "https://graphql.anilist.co";
const REDIRECT: &str = "http://127.0.0.1:43188/callback";
pub(super) const CLIENT: &str = match option_env!("mal_app_id") {
    Some(s) => s,
    None => "464ce8e95064e45ef657cfb068f9aa32",
};

#[derive(Serialize, Deserialize, Default)]
struct Credentials {
    user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picture: Option<String>,
    token: String,
    refresh: String,
    expires: u64,
    synced: u64,
    #[serde(default)]
    baseline: Option<WatchList>,
    #[serde(default)]
    favorites: HashSet<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totals: Option<WatchTotals>,
}

// Provider totals are snapshots, not additional minutes for the local timer.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct WatchTotals {
    pub minutes: Option<u64>,
    pub episodes: Option<u64>,
    pub completed: Option<u64>,
    pub score: Option<f64>,
}

impl WatchTotals {
    fn anilist(viewer: &Value) -> Option<Self> {
        let a = viewer.pointer("/statistics/anime")?.as_object()?;
        Some(Self {
            minutes: a.get("minutesWatched").and_then(Value::as_u64),
            episodes: a.get("episodesWatched").and_then(Value::as_u64),
            completed: a
                .get("statuses")
                .and_then(Value::as_array)
                .and_then(|rows| {
                    rows.iter()
                        .find(|row| row["status"] == "COMPLETED")
                        .map_or(Some(0), |row| row["count"].as_u64())
                }),
            score: a
                .get("meanScore")
                .and_then(Value::as_f64)
                .filter(|v| *v > 0.)
                .map(|v| v / 10.),
        })
    }

    fn mal(user: &Value) -> Option<Self> {
        let a = user.get("anime_statistics")?.as_object()?;
        Some(Self {
            minutes: a
                .get("num_days_watched")
                .and_then(Value::as_f64)
                .filter(|days| *days >= 0.)
                .map(|days| (days * 1440.).round() as u64),
            episodes: a.get("num_episodes").and_then(Value::as_u64),
            completed: a.get("num_items_completed").and_then(Value::as_u64),
            score: a
                .get("mean_score")
                .and_then(Value::as_f64)
                .filter(|v| *v > 0.),
        })
    }
}

pub(super) fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes
            .len()
            .try_into()
            .map_err(|_| "Account data too large")?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI owns the returned block. Copy it before releasing it with LocalFree.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err("Windows could not access the saved sign-in.".into());
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
impl Credentials {
    fn read(path: &Path) -> Result<Self> {
        let b = fs::read(path).map_err(|e| e.to_string())?;
        serde_json::from_slice(&protect(&b, false)?).map_err(|_| "Invalid account data.".into())
    }
    fn login_only(&self) -> Self {
        Self {
            user: self.user.clone(),
            picture: self.picture.clone(),
            token: self.token.clone(),
            refresh: self.refresh.clone(),
            expires: self.expires,
            totals: self.totals,
            ..Default::default()
        }
    }
    fn save(&self, path: &Path) -> Result<()> {
        let b = protect(&serde_json::to_vec(self).map_err(|e| e.to_string())?, true)?;
        let mut f = tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing account folder")?)
            .map_err(|e| e.to_string())?;
        f.write_all(&b).map_err(|e| e.to_string())?;
        f.as_file().sync_all().map_err(|e| e.to_string())?;
        f.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

// The installer seals this one-use handoff with current-user DPAPI. Only
// accept sessions that still belong to an unchanged, connected Nen profile.
#[derive(Deserialize)]
struct PreviousSession {
    id: String,
    key: String,
    user: String,
    hash: String,
    session: String,
}

pub(crate) struct AccountUpgrade {
    path: PathBuf,
    accounts: Vec<PreviousSession>,
}

fn regular_bytes(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if crate::library::is_link(&meta) || !meta.is_file() || !(1..=limit).contains(&meta.len()) {
        return None;
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 == meta.len()).then_some(data)
}

impl AccountUpgrade {
    pub(crate) fn load(parent: &Path) -> Self {
        let path = parent.join("pending-signins.bin");
        let accounts = regular_bytes(&path, 5 * 1024 * 1024)
            .and_then(|sealed| protect(&sealed, false).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { path, accounts }
    }

    pub(crate) fn restore(
        &self,
        legacy: &Path,
        old_id: &str,
        staging: &Path,
        id: u32,
        providers: &mut BTreeMap<String, String>,
    ) {
        use sha2::{Digest, Sha256};
        if self.accounts.is_empty() || providers.is_empty() {
            return;
        }
        // old_id comes from the validated profile index, never from the handoff.
        let folder = if old_id.is_empty() {
            legacy.to_owned()
        } else {
            legacy.join("profiles").join(old_id)
        };
        for (key, provider) in [("anilist", ANI), ("mal", MAL)] {
            let Some(user) = providers.get(provider) else {
                continue;
            };
            let Some(previous) = self
                .accounts
                .iter()
                .find(|v| v.id == old_id && v.key == key && v.user == *user)
            else {
                continue;
            };
            let Some(bytes) = regular_bytes(&folder.join(format!("{key}-token.bin")), 32768) else {
                continue;
            };
            let digest: String = Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if digest != previous.hash {
                continue;
            }
            if let Some(auth) = previous.credentials(provider)
                && auth.save(&account_file(staging, id, provider)).is_ok()
            {
                providers.remove(provider);
            }
        }
    }

    pub(crate) fn finish(self) {
        // Keep the protected handoff on disk until the entire library is published.
        let _ = fs::remove_file(self.path);
    }
}

impl PreviousSession {
    fn credentials(&self, provider: &str) -> Option<Credentials> {
        #[derive(Deserialize)]
        struct MalSession {
            access_token: String,
            refresh_token: String,
            expires_at: u64,
        }
        // No remote baseline or pending uploads. The first sync verifies the
        // provider identity and compares the lists without writing to either service.
        let mut auth = Credentials {
            user: self.user.clone(),
            ..Default::default()
        };
        if provider == MAL {
            let saved: MalSession = serde_json::from_str(&self.session).ok()?;
            if saved.refresh_token.is_empty()
                || saved.refresh_token.len() > 8192
                || saved.refresh_token.chars().any(char::is_control)
                || saved.expires_at == 0
            {
                return None;
            }
            auth.token = saved.access_token;
            auth.refresh = saved.refresh_token;
            // Electron used Date.now() in milliseconds. An expired access token
            // is still usable with a valid refresh token on the next sync.
            auth.expires = saved.expires_at / 1000;
        } else {
            auth.token = self.session.clone();
        }
        valid_token(&auth.token).then_some(auth)
    }
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|v| format!("{v:02x}")).collect())
}
fn form(params: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish()
}
// Send tokens through stdin. Keep them out of process arguments and diagnostics.
fn request(url: &str, token: &str, method: &str, data: &str) -> Result<Value> {
    use std::process::Stdio;
    let curl = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing Windows directory.")?)
        .join("System32/curl.exe");
    let mut c = catalog::command(curl);
    let _access = crate::network::curl(&mut c, url)?;
    c.args([
        "--silent",
        "--proto",
        "=https",
        "--globoff",
        "--write-out",
        "\\n%{http_code}",
        "--max-time",
        "30",
        "--max-filesize",
        "16777216",
        "-X",
        method,
        "--config",
        "-",
        "--",
        url,
    ]);
    let mut config = String::new();
    if !token.is_empty() {
        if !valid_token(token) {
            return Err("Invalid access token.".into());
        }
        config.push_str(&format!("header = \"Authorization: Bearer {token}\"\n"));
    }
    if !data.is_empty() {
        if url == GRAPH {
            config.push_str("header = \"Content-Type: application/json\"\n");
        }
        config.push_str(&format!("data-raw = {}\n", json!(data)));
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Err(e) = child.stdin.take().unwrap().write_all(config.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e.to_string());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Could not reach the account service. Check your connection.".into());
    }
    parse_response(&out.stdout, url)
}

fn parse_response(bytes: &[u8], url: &str) -> Result<Value> {
    let mut parts = bytes.rsplitn(2, |b| *b == b'\n');
    match parts.next() {
        Some(b"200" | b"201") => (),
        Some(b"401" | b"403") => {
            return Err("Account access denied. Disconnect and sign in again.".into());
        }
        Some(b"429") => {
            return Err("The service is limiting requests. Wait a minute and try again.".into());
        }
        Some(b"400") if url.ends_with("/oauth2/token") => {
            return Err("Sign-in expired. Disconnect and sign in again.".into());
        }
        _ => return Err(REQUEST_FAILED.into()),
    }
    let v: Value = serde_json::from_slice(parts.next().unwrap_or_default())
        .map_err(|_| "Invalid account response.")?;
    if url == GRAPH {
        if !v["data"].is_object() || v["errors"].as_array().is_some_and(|a| !a.is_empty()) {
            return Err(INVALID_QUERY.into());
        }
        return Ok(v["data"].clone());
    }
    if !v.is_object() {
        return Err("Invalid account response.".into());
    }
    Ok(v)
}
fn graph(token: &str, query: &str, vars: Value) -> Result<Value> {
    request(
        GRAPH,
        token,
        "POST",
        &json!({"query":query,"variables":vars}).to_string(),
    )
}
fn exchange(args: &[(&str, &str)]) -> Result<Credentials> {
    let body = format!("{}&{}", form(&[("client_id", CLIENT)]), form(args));
    let v = request("https://myanimelist.net/v1/oauth2/token", "", "POST", &body)?;
    Ok(Credentials {
        token: v["access_token"]
            .as_str()
            .filter(|s| valid_token(s))
            .ok_or("Missing access token.")?
            .into(),
        refresh: v["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 8192)
            .ok_or("Missing refresh token.")?
            .into(),
        expires: now()
            + v["expires_in"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("Missing expiry.")?
                .min(365 * 86400),
        ..Default::default()
    })
}
fn valid_token(token: &str) -> bool {
    (20..=5000).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+=/".contains(&b))
}

enum Reply {
    Fragment,
    Cancelled,
    Accepted(String),
}

fn callback(params: &str, nonce: &str, mal: bool) -> Option<Reply> {
    let mut values = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(params.as_bytes()) {
        if values.insert(key, value).is_some() {
            return None;
        }
    }
    if values.get("state")? != nonce {
        return None;
    }
    if values.contains_key("error") {
        return Some(Reply::Cancelled);
    }
    let code = values.get(if mal { "code" } else { "access_token" })?;
    if mal {
        if code.is_empty() || code.len() > 5000 || !code.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
    } else if !valid_token(code) {
        return None;
    }
    Some(Reply::Accepted(code.to_string()))
}

fn parse_callback(mut reader: impl BufRead, nonce: &str, mal: bool) -> Option<Reply> {
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let mut fields = first.strip_suffix("\r\n")?.split(' ');
    let (method, path) = (fields.next()?, fields.next()?);
    if !matches!(fields.next(), Some("HTTP/1.0" | "HTTP/1.1")) || fields.next().is_some() {
        return None;
    }
    let host = if mal {
        "127.0.0.1:43188"
    } else {
        "127.0.0.1:43187"
    };
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.strip_suffix("\r\n")?.split_once(':')?;
        let key = key.to_ascii_lowercase();
        if key == "transfer-encoding" || headers.insert(key, value.trim().to_owned()).is_some() {
            return None;
        }
    }
    if headers.get("host")? != host {
        return None;
    }
    match (mal, method, path) {
        (true, "GET", path) => callback(path.strip_prefix("/callback?")?, nonce, true),
        (false, "GET", "/callback") => Some(Reply::Fragment),
        (false, "POST", "/token") => {
            if headers.get("origin")? != "http://127.0.0.1:43187" {
                return None;
            }
            let n = headers.get("content-length")?.parse::<usize>().ok()?;
            if !(1..=8192).contains(&n) {
                return None;
            }
            let mut body = vec![0; n];
            reader.read_exact(&mut body).ok()?;
            callback(std::str::from_utf8(&body).ok()?, nonce, false)
        }
        _ => None,
    }
}

type Cancel = Arc<AtomicBool>;
fn active(cancel: &Cancel) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Account operation cancelled.".into())
    } else {
        Ok(())
    }
}
struct Login {
    listener: TcpListener,
    state: String,
    verifier: String,
    mal: bool,
}
impl Login {
    // Open the browser during the UI frame, after reserving the redirect port.
    fn begin(provider: &str, ctx: &Context) -> Result<Self> {
        let mal = provider == MAL;
        let port = if mal { 43188 } else { 43187 };
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|_| "The sign-in port is in use. Close the other sign-in and try again.")?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let state = random()?;
        let verifier = random()?;
        let url = if mal {
            format!(
                "https://myanimelist.net/v1/oauth2/authorize?{}",
                form(&[
                    ("client_id", CLIENT),
                    ("response_type", "code"),
                    ("redirect_uri", REDIRECT),
                    ("state", &state),
                    ("code_challenge", &verifier),
                    ("code_challenge_method", "plain")
                ])
            )
        } else {
            format!(
                "https://anilist.co/api/v2/oauth/authorize?client_id=51914&response_type=token&state={state}"
            )
        };
        ctx.open_url(egui::OpenUrl::new_tab(url));
        Ok(Self {
            listener,
            state,
            verifier,
            mal,
        })
    }
    fn finish(self, cancel: &Cancel) -> Result<Credentials> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(180) {
            active(cancel)?;
            let mut socket = match self.listener.accept() {
                Ok((socket, _)) => socket,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(80));
                    continue;
                }
                Err(_) => return Err("The sign-in listener closed.".into()),
            };
            if socket.set_nonblocking(false).is_err()
                || socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .is_err()
                || socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .is_err()
            {
                continue;
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            let read = std::io::Read::take(&socket, 16 * 1024);
            let reader = BufReader::new(Deadline {
                read,
                deadline,
                cancel,
            });
            let reply = parse_callback(reader, &self.state, self.mal);
            active(cancel)?;
            let (status, page) = match &reply {
                Some(Reply::Fragment) => (
                    "200 OK",
                    r#"<!doctype html><meta charset="utf-8"><p>Connecting to Nen.</p><script>
const body=location.hash.slice(1);history.replaceState(null,'','/callback');
if(body)fetch('/token',{method:'POST',body}).then(async r=>{document.body.textContent=r.ok?await r.text():'Invalid response. Try signing in again.'}).catch(()=>document.body.textContent='Sign-in closed. Return to Nen.');
else document.body.textContent='No sign-in response. Return to Nen.';</script>"#,
                ),
                Some(Reply::Cancelled) => ("200 OK", "Sign-in cancelled. Return to Nen."),
                Some(Reply::Accepted(_)) => ("200 OK", "Return to Nen to finish signing in."),
                None => ("400 Bad Request", "Invalid sign-in response."),
            };
            let _ = write!(
                socket,
                "HTTP/1.1 {status}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Type: text/html; charset=utf-8\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'\r\nReferrer-Policy: no-referrer\r\n\r\n{page}"
            );
            match reply {
                Some(Reply::Cancelled) => return Err("Sign-in cancelled.".into()),
                Some(Reply::Accepted(code)) => {
                    drop(socket);
                    drop(self.listener);
                    if self.mal {
                        return exchange(&[
                            ("grant_type", "authorization_code"),
                            ("redirect_uri", REDIRECT),
                            ("code", &code),
                            ("code_verifier", &self.verifier),
                        ]);
                    }
                    return Ok(Credentials {
                        token: code,
                        ..Default::default()
                    });
                }
                _ => {}
            }
        }
        Err("Sign-in timed out.".into())
    }
}
// Bound the whole request as well as each individual socket read.
struct Deadline<'a, R> {
    read: R,
    deadline: Instant,
    cancel: &'a Cancel,
}
impl<R: Read> Read for Deadline<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() >= self.deadline || self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.read.read(buf)
    }
}

struct Remote {
    rows: Vec<Entry>,
    // Includes titles with no AniList match, so an unknown title is never
    // mistaken for a new one during an import.
    mal_ids: HashSet<u64>,
}

fn anilist_viewer(auth: &mut Credentials) -> Result<u64> {
    let v = graph(&auth.token,
        "query {Viewer{id name avatar{medium large} statistics{anime{minutesWatched episodesWatched meanScore statuses{status count}}}}}",
        json!({}),
    ).or_else(|err| {
        // An unavailable statistics field must not prevent normal list sync.
        if matches!(err.as_str(), INVALID_QUERY | REQUEST_FAILED) {
            graph(&auth.token, "query {Viewer{id name}}", json!({}))
        } else {
            Err(err)
        }
    })?;
    let name = v["Viewer"]["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing AniList viewer.")?;
    if !auth.user.is_empty() && auth.user != name {
        return Err("The connected account changed. Connect again.".into());
    }
    auth.user = name.to_string();
    if let Some(avatar) = v["Viewer"].get("avatar") {
        auth.picture = picture::anilist(avatar);
    }
    auth.totals = WatchTotals::anilist(&v["Viewer"]);
    v["Viewer"]["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| "Missing AniList viewer ID.".into())
}

fn mal_viewer(auth: &mut Credentials) -> Result<()> {
    let user = request(
        "https://api.myanimelist.net/v2/users/@me?fields=anime_statistics,picture",
        &auth.token,
        "GET",
        "",
    )
    .or_else(|err| {
        if err == REQUEST_FAILED {
            request(
                "https://api.myanimelist.net/v2/users/@me",
                &auth.token,
                "GET",
                "",
            )
        } else {
            Err(err)
        }
    })?;
    let name = user["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing MyAnimeList viewer.")?;
    if !auth.user.is_empty() && auth.user != name {
        return Err("The connected account changed. Connect again.".into());
    }
    auth.user = name.to_owned();
    auth.picture = picture::myanimelist(&user["picture"]);
    auth.totals = WatchTotals::mal(&user);
    Ok(())
}

// Some MAL entries cover more than one AniList title. A single episode
// count cannot safely be copied to each part, or written back from one part.
// Read every page before deciding that a mapping is unique.
fn mal_catalog(ids: &[u64], cancel: &Cancel) -> Result<BTreeMap<u64, Anime>> {
    let mut matches = BTreeMap::<u64, Option<Anime>>::new();
    for group in ids.chunks(50) {
        let mut page = 1;
        loop {
            active(cancel)?;
            let media = graph(
                "",
                "query($ids:[Int],$page:Int){Page(page:$page,perPage:50){pageInfo{hasNextPage} media(idMal_in:$ids,type:ANIME,sort:ID){id idMal isAdult format title{romaji english} episodes seasonYear status genres startDate{year month day} endDate{year month day} coverImage{large}}}}",
                json!({"ids":group, "page":page}),
            )?;
            let results = &media["Page"];
            for item in results["media"]
                .as_array()
                .ok_or("Could not map MyAnimeList IDs.")?
            {
                let a = catalog::parse(item)
                    .filter(|a| a.id != 0 && group.contains(&a.mal))
                    .ok_or("Invalid MyAnimeList mapping.")?;
                matches
                    .entry(a.mal)
                    .and_modify(|old| {
                        if old.as_ref().is_some_and(|prev| prev.id != a.id) {
                            *old = None;
                        }
                    })
                    .or_insert(Some(a));
            }
            match results["pageInfo"]["hasNextPage"].as_bool() {
                Some(false) => break,
                Some(true) if page < 100 => page += 1,
                _ => return Err("Incomplete MyAnimeList mappings.".into()),
            }
        }
    }
    Ok(matches
        .into_iter()
        .filter_map(|(id, a)| Some((id, a?)))
        .collect())
}

enum Viewer {
    AniList(u64),
    MyAnimeList,
}

fn viewer(auth: &mut Credentials, provider: &str, cancel: &Cancel) -> Result<Viewer> {
    active(cancel)?;
    if provider == ANI {
        anilist_viewer(auth).map(Viewer::AniList)
    } else {
        mal_viewer(auth)?;
        Ok(Viewer::MyAnimeList)
    }
}

fn read_list(auth: &mut Credentials, provider: &str, cancel: &Cancel) -> Result<Remote> {
    let viewer = viewer(auth, provider, cancel)?;
    read_entries(auth, viewer, cancel)
}

fn read_entries(auth: &Credentials, viewer: Viewer, cancel: &Cancel) -> Result<Remote> {
    active(cancel)?;
    let mut rows = BTreeMap::new();
    let mut mal_ids = HashSet::new();
    if let Viewer::AniList(id) = viewer {
        let list = graph(
            &auth.token,
            "query($id:Int!){MediaListCollection(userId:$id,type:ANIME){lists{entries{status progress repeat updatedAt media{id idMal isAdult format title{romaji english} episodes seasonYear status genres startDate{year month day} endDate{year month day} coverImage{large}}}}}}",
            json!({"id":id}),
        )?;
        for group in list["MediaListCollection"]["lists"]
            .as_array()
            .ok_or("Missing AniList entries.")?
        {
            for row in group["entries"]
                .as_array()
                .ok_or("Missing AniList group entries.")?
            {
                if let Some(anime) = catalog::parse(&row["media"])
                    && anime.format != "MUSIC"
                {
                    let progress = row["progress"]
                        .as_u64()
                        .and_then(|n| n.try_into().ok())
                        .ok_or("Missing AniList progress.")?;
                    rows.insert(
                        anime.id,
                        Entry {
                            anime,
                            progress,
                            episode: progress.saturating_add(1),
                            repeat: repeat_count(&row["repeat"])?,
                            status: row["status"].as_str().unwrap_or_default().into(),
                            updated: row["updatedAt"].as_u64().unwrap_or(0),
                            ..Default::default()
                        },
                    );
                }
            }
        }
    } else {
        for page in 0..100 {
            active(cancel)?;
            let v = request(
                &format!(
                    "https://api.myanimelist.net/v2/users/@me/animelist?limit=1000&offset={}&nsfw=true&fields=list_status{{status,num_episodes_watched,is_rewatching,num_times_rewatched}},num_episodes,media_type",
                    page * 1000
                ),
                &auth.token,
                "GET",
                "",
            )?;
            for chunk in v["data"]
                .as_array()
                .ok_or("Missing MyAnimeList entries.")?
                .chunks(50)
            {
                active(cancel)?;
                let map: BTreeMap<_, _> = chunk
                    .iter()
                    .filter_map(|row| Some((row["node"]["id"].as_u64()?, &row["list_status"])))
                    .collect();
                if map.len() != chunk.len()
                    || map.contains_key(&0)
                    || map.keys().any(|id| !mal_ids.insert(*id))
                {
                    return Err(
                        "The MyAnimeList response was incomplete. Refresh to compare again.".into(),
                    );
                }
                let ids: Vec<_> = map.keys().copied().collect();
                for (mal, a) in mal_catalog(&ids, cancel)? {
                    let value = map[&mal];
                    let status = if value["is_rewatching"] == true {
                        "REPEATING"
                    } else {
                        match value["status"].as_str().unwrap_or_default() {
                            "watching" => "CURRENT",
                            "completed" => "COMPLETED",
                            "on_hold" => "PAUSED",
                            "dropped" => "DROPPED",
                            "plan_to_watch" => "PLANNING",
                            _ => return Err("Unknown MyAnimeList watch status.".into()),
                        }
                    };
                    let progress = value["num_episodes_watched"]
                        .as_u64()
                        .and_then(|n| n.try_into().ok())
                        .ok_or("Missing MyAnimeList progress.")?;
                    rows.insert(
                        a.id,
                        Entry {
                            anime: a,
                            status: status.into(),
                            repeat: repeat_count(&value["num_times_rewatched"])?,
                            progress,
                            episode: progress.saturating_add(1),
                            ..Default::default()
                        },
                    );
                }
            }
            if !v["paging"]["next"].is_string() {
                break;
            }
            if page == 99 {
                return Err("MyAnimeList list exceeds the supported size.".into());
            }
        }
    }
    if rows
        .values()
        .any(|r| !valid_status(&r.status) || r.progress > 100000)
    {
        return Err("Invalid watch list response.".into());
    }
    active(cancel)?;
    Ok(Remote {
        mal_ids,
        rows: rows
            .into_values()
            .filter(|r| r.anime.format != "MUSIC")
            .collect(),
    })
}

// Resolve the destination IDs from current catalog data. A local backup can
// have outdated mappings and must not direct changes to a different title.
fn verify_destinations(
    changes: &mut [Change],
    remote: &BTreeMap<u64, Entry>,
    mal_ids: &HashSet<u64>,
    cancel: &Cancel,
    skip_unmatched: bool,
) -> Result<()> {
    let mut mappings: BTreeMap<_, _> = remote.iter().map(|(id, e)| (*id, e.anime.mal)).collect();
    let missing: Vec<_> = changes
        .iter()
        .filter(|c| c.choice == Choice::Upload && !mappings.contains_key(&c.id()))
        .map(Change::id)
        .collect();
    let mut new_ids = BTreeMap::new();
    for ids in missing.chunks(50) {
        active(cancel)?;
        let response = graph(
            "",
            "query($ids:[Int]){Page(perPage:50){media(id_in:$ids,type:ANIME){id idMal}}}",
            json!({"ids":ids}),
        )?;
        for row in response["Page"]["media"]
            .as_array()
            .ok_or("Missing MyAnimeList mappings.")?
        {
            if let (Some(id), Some(mal)) = (row["id"].as_u64(), row["idMal"].as_u64())
                && ids.contains(&id)
                && mal != 0
                && !mal_ids.contains(&mal)
            {
                new_ids.insert(id, mal);
            }
        }
    }
    // A new local title may also share its MAL destination with another
    // part. Check the reverse mapping before the first upload.
    let mut candidates: Vec<_> = new_ids.values().copied().collect();
    candidates.sort_unstable();
    candidates.dedup();
    for (mal, anime) in mal_catalog(&candidates, cancel)? {
        if new_ids.get(&anime.id) == Some(&mal) {
            mappings.insert(anime.id, mal);
        }
    }
    let mut destinations = HashSet::new();
    for change in changes.iter_mut().filter(|c| c.choice == Choice::Upload) {
        let item = change.here.as_mut().ok_or("Missing local entry.")?;
        let mal = mappings.get(&item.anime.id).copied().unwrap_or_default();
        if mal == 0 {
            if skip_unmatched {
                change.choice = Choice::Keep;
                continue;
            }
            return Err(format!(
                "No unique MyAnimeList match for {}. Skip this title and try again.",
                item.anime.title
            ));
        }
        if !destinations.insert(mal)
            || change.there.is_some() != mal_ids.contains(&mal)
            || change.there.as_ref().is_some_and(|e| e.anime.mal != mal)
        {
            return Err(
                "The MyAnimeList match changed or is ambiguous. Refresh to compare again.".into(),
            );
        }
        item.anime.mal = mal;
    }
    Ok(())
}
// Existing titles only send fields that changed. Never send a stale value
// for an independent edit that needs review.
fn changed_fields(entry: &Entry, old: Option<&Entry>) -> [bool; 3] {
    [
        old.is_none_or(|v| entry.status != v.status),
        old.is_none_or(|v| entry.progress != v.progress),
        old.is_none_or(|v| entry.repeat != v.repeat),
    ]
}
fn anilist_payload(entry: &Entry, fields: [bool; 3]) -> (String, Value) {
    let mut variables = json!({"id":entry.anime.id});
    let mut args = String::from("mediaId:$id");
    let mut decl = String::from("$id:Int!");
    for (send, (name, kind, value)) in fields.into_iter().zip([
        ("status", "MediaListStatus", json!(entry.status)),
        ("progress", "Int", json!(entry.progress)),
        ("repeat", "Int", json!(entry.repeat)),
    ]) {
        if send {
            variables[name] = value;
            decl.push_str(&format!(",${name}:{kind}!"));
            args.push_str(&format!(",{name}:${name}"));
        }
    }
    (
        format!("mutation({decl}){{SaveMediaListEntry({args}){{id}}}}"),
        variables,
    )
}
fn mal_payload(entry: &Entry, [status, progress, repeat]: [bool; 3]) -> Result<String> {
    let mut args = vec![];
    let count = entry.progress.to_string();
    let repeats = entry.repeat.to_string();
    if status {
        args.push((
            "status",
            match entry.status.as_str() {
                "CURRENT" | "REPEATING" => "watching",
                "PLANNING" => "plan_to_watch",
                "DROPPED" => "dropped",
                "PAUSED" => "on_hold",
                "COMPLETED" => "completed",
                _ => return Err("Unknown list status.".into()),
            },
        ));
        args.push((
            "is_rewatching",
            if entry.status == "REPEATING" {
                "true"
            } else {
                "false"
            },
        ));
    }
    if progress {
        args.push(("num_watched_episodes", &count));
    }
    if repeat {
        args.push(("num_times_rewatched", &repeats));
    }
    Ok(form(&args))
}
fn push_entry(
    provider: &str,
    auth: &Credentials,
    entry: &Entry,
    old: Option<&Entry>,
    cancel: &Cancel,
) -> Result<()> {
    active(cancel)?;
    if entry.anime.id == 0
        || !valid_status(&entry.status)
        || exceeds_total(entry)
        || entry.progress > 100000
        || entry.repeat > 100000
    {
        return Err("Invalid watch status or progress.".into());
    }
    let fields = changed_fields(entry, old);
    if !fields.contains(&true) {
        return Ok(());
    }
    if provider == ANI {
        let (query, vars) = anilist_payload(entry, fields);
        let saved = graph(&auth.token, &query, vars)?;
        if !saved["SaveMediaListEntry"]["id"].is_number() {
            return Err("AniList did not confirm the change.".into());
        }
    } else {
        let mal = entry.anime.mal;
        if mal == 0 {
            return Err(format!("No MyAnimeList ID for {}.", entry.anime.title));
        }
        let payload = mal_payload(entry, fields)?;
        let saved = request(
            &format!("https://api.myanimelist.net/v2/anime/{mal}/my_list_status"),
            &auth.token,
            "PATCH",
            &payload,
        )?;
        if !saved["status"].is_string() {
            return Err("MyAnimeList did not confirm the change.".into());
        }
    }
    Ok(())
}
fn valid_status(value: &str) -> bool {
    matches!(
        value,
        "PLANNING" | "CURRENT" | "REPEATING" | "COMPLETED" | "PAUSED" | "DROPPED"
    )
}

// These match the desktop queue, retry and periodic refresh intervals.
const OPEN_WAIT: Duration = Duration::from_secs(3);
const EDIT_WAIT: Duration = Duration::from_secs(12);
const RETRY_WAIT: Duration = Duration::from_secs(60);
const PERIOD: Duration = Duration::from_secs(300);
enum SyncIssue {
    Failed(String),
    Review,
    Unverified(usize, Option<String>),
    InvalidProgress(usize),
    Unmatched(usize),
}

impl SyncIssue {
    fn label(&self) -> String {
        match self {
            Self::Failed(_) => "Sync failed".into(),
            Self::Review => "Review".into(),
            Self::Unverified(count, _) => format!("{count} unverified"),
            Self::InvalidProgress(count) | Self::Unmatched(count) => format!("{count} skipped"),
        }
    }

    fn detail(&self) -> &str {
        match self {
            Self::Failed(reason) => reason,
            Self::Review => "Sync this list to review conflicting changes.",
            Self::Unverified(_, Some(title)) => title,
            Self::Unverified(_, None) => "Waiting for title information.",
            Self::InvalidProgress(_) => "Progress exceeds the episode count.",
            Self::Unmatched(_) => "No unique MyAnimeList match.",
        }
    }
}

struct Connected {
    preview: Option<preview::LastCheck>,
    picture: picture::Portrait,
    totals: Option<WatchTotals>,
    before_import: Option<Arc<HashSet<u64>>>,
    user: String,
    synced: u64,
    due: Instant,
    startup: bool,
    retry: bool,
    issue: Option<SyncIssue>,
}
impl Connected {
    fn loaded(auth: &Credentials, at: Instant) -> Self {
        Self {
            totals: auth.totals,
            picture: picture::Portrait::new(auth.picture.clone()),
            preview: None,
            user: auth.user.clone(),
            synced: auth.synced,
            due: at + OPEN_WAIT,
            startup: true,
            before_import: None,
            retry: false,
            issue: None,
        }
    }
    fn queue(&mut self, at: Instant) {
        if !self.retry && !self.startup {
            self.due = self.due.min(at + EDIT_WAIT);
        }
    }
    fn failed(&mut self, at: Instant, message: String) {
        self.due = at + RETRY_WAIT;
        self.retry = true;
        self.issue = Some(SyncIssue::Failed(message));
    }
    fn completed(&mut self, at: Instant, synced: u64) {
        self.due = at + PERIOD;
        self.synced = synced;
        self.startup = false;
        self.retry = false;
        self.issue = None;
    }
}
#[derive(Default, Clone, Copy, PartialEq)]
enum ProfileEdit {
    #[default]
    Create,
    FromFile,
    Rename(u32),
}

enum AccountPrompt {
    Connect(&'static str, u32, Box<AccountsResult>),
    Switch(u32),
    Disconnect(&'static str),
    Import(&'static str),
    Restore(Box<Library>),
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum AccountPage {
    #[default]
    Overview,
    Profiles,
    Preview(&'static str),
    Data,
}

#[derive(Default)]
pub(super) struct Accounts {
    pub(super) page: AccountPage,
    range: preview::RangeEdit,
    comparing: bool,
    edit: ProfileEdit,
    focus_editor: bool,
    prompt: Option<AccountPrompt>,
    users: BTreeMap<&'static str, Connected>,
    favorite_edits: BTreeMap<u64, bool>,
    observed: WatchList,
    last_save: Option<Instant>,
    loaded: bool,
    pub(super) busy: bool,
    pub(super) notice: String,
    review: Option<Review>,
    active: Option<(&'static str, Cancel)>,
    linking: bool,
    watch_pending: bool,
    background: bool,
}

impl Accounts {
    pub(super) fn choosing_profile(&self) -> bool {
        matches!(self.prompt, Some(AccountPrompt::Connect(..)))
    }
    pub(super) fn has_connections(&self) -> bool {
        !self.users.is_empty()
    }
    pub(super) fn connected_user(&self, provider: profile_sync::Provider) -> Option<&str> {
        self.users
            .get(provider.label())
            .map(|account| account.user.as_str())
    }

    pub(super) fn comment_users(&self) -> (Option<String>, Option<String>) {
        let user = |provider| self.users.get(provider).map(|account| account.user.clone());
        (user(ANI), user(MAL))
    }
    pub(super) fn block_switch(&self) -> bool {
        self.busy || self.review.is_some()
    }
    pub(super) fn watch_totals(
        &self,
    ) -> impl ExactSizeIterator<Item = (&'static str, Option<WatchTotals>, u64)> + '_ {
        self.users
            .iter()
            .map(|(&provider, user)| (provider, user.totals, user.synced))
    }

    pub(super) fn library_imported(&mut self) {
        // Each connected provider must compare new backup entries before
        // normal sync resumes. Preserve the baseline for unrelated edits.
        self.cancel();
        self.review = None;
        let before = Arc::new(self.observed.keys().copied().collect::<HashSet<_>>());
        for account in self.users.values_mut() {
            account.before_import.get_or_insert_with(|| before.clone());
            account.startup = true;
            account.due = Instant::now() + OPEN_WAIT;
        }
    }
    pub(super) fn favorite_changed(&mut self, id: u64, favorite: bool, private: bool) {
        if !private && id != 0 && self.users.contains_key(ANI) {
            self.favorite_edits.insert(id, favorite);
        }
    }
    fn observe(&mut self, watches: WatchList, at: Instant) {
        if self.observed != watches {
            if self.watch_pending {
                self.cancel();
            }
            self.observed = watches;
            for account in self.users.values_mut() {
                account.queue(at);
            }
        }
    }
    fn load(&mut self, root: &Path, id: u32) {
        // Accounts belongs to one profile and is replaced on every switch.
        if self.loaded {
            return;
        }
        self.loaded = true;
        for provider in [ANI, MAL] {
            let path = account_file(root, id, provider);
            if path.exists() {
                match Credentials::read(&path) {
                    Ok(auth) if !auth.user.is_empty() && valid_token(&auth.token) => {
                        self.users
                            .insert(provider, Connected::loaded(&auth, Instant::now()));
                    }
                    _ => {
                        self.notice = format!(
                            "Could not read the {provider} sign-in. Disconnect and sign in again."
                        )
                    }
                }
            }
        }
    }
    pub(super) fn cancel_if_private(&mut self, private: bool) {
        if private {
            self.cancel();
            if self.choosing_profile() {
                self.prompt = None;
            }
            if self.review.take().is_some() {
                self.notice = "Account review cancelled for private session.".into();
            }
        }
    }
    fn cancel(&mut self) {
        if let Some((_, c)) = &self.active {
            c.store(true, Ordering::Relaxed);
            self.notice = "Cancelling account request…".into();
        }
    }
}
impl Drop for Accounts {
    fn drop(&mut self) {
        // A profile switch replaces the UI and its receiver. Stop the old worker too.
        if let Some((_, c)) = &self.active {
            c.store(true, Ordering::Relaxed);
        }
    }
}
#[derive(PartialEq, Clone, Copy)]
enum Choice {
    Keep,
    Download,
    Upload,
}
struct Change {
    here: Option<Entry>,
    there: Option<Entry>,
    choice: Choice,
}
impl Change {
    fn id(&self) -> u64 {
        self.here.as_ref().or(self.there.as_ref()).unwrap().anime.id
    }
}
struct Review {
    choices: BTreeMap<u64, [Choice; 3]>,
    provider: &'static str,
    source: Option<&'static str>,
    changes: Vec<Change>,
}
fn repeat_count(v: &Value) -> Result<u32> {
    if v.is_null() {
        return Ok(0);
    }
    v.as_u64()
        .filter(|n| *n <= 100000)
        .map(|n| n as u32)
        .ok_or_else(|| "Invalid rewatch count.".into())
}
fn watch_label(e: &Entry) -> &'static str {
    status_label(&e.status)
}
pub(super) fn status_label(status: &str) -> &'static str {
    match status {
        "CURRENT" => "Watching",
        "COMPLETED" => "Completed",
        "PLANNING" => "Watch Later",
        "DROPPED" => "Dropped",
        "PAUSED" => "Paused",
        "REPEATING" => "Rewatching",
        _ => "Local",
    }
}

fn describe_entry(e: &Entry) -> String {
    let mut text = format!("{} · {}", watch_label(e), e.progress);
    if e.repeat > 0 {
        let times = if e.repeat == 1 {
            "rewatch"
        } else {
            "rewatches"
        };
        text.push_str(&format!(" · {} {times}", e.repeat))
    }
    text
}
fn state(e: Option<&Entry>) -> Option<(&str, u32, u32)> {
    e.map(|v| (v.status.as_str(), v.progress, v.repeat))
}
fn exceeds_total(e: &Entry) -> bool {
    e.anime
        .episode_total()
        .is_some_and(|total| e.progress > total)
}
// Keep only the metadata needed to check an incoming row.
// Full local entries include private history and media paths.
struct TitleMatch {
    mal: u64,
    movie: Option<bool>,
    total: Option<u32>,
    legacy_movie: Option<String>,
}
impl TitleMatch {
    fn of(a: &Anime) -> Self {
        Self {
            mal: a.mal,
            movie: (!a.format.is_empty()).then_some(a.format == "MOVIE"),
            total: a.episode_total(),
            legacy_movie: (a.format == "MOVIE"
                && !a.catalog_only
                && a.mal == 0
                && a.airing_status.is_empty()
                && a.year == 0
                && a.total_known
                && a.episodes > 1
                && !a.title.trim().is_empty())
            .then(|| a.title.clone()),
        }
    }
    // Some old backups stored multi-episode OVAs as movies. Only repair
    // metadata from a matching live record, never infer a different list ID.
    fn matches_legacy_ova(&self, a: &Anime) -> bool {
        self.legacy_movie.as_ref() == Some(&a.title)
            && !a.catalog_only
            && a.format == "OVA"
            && a.mal != 0
            && a.total_known
            && self.total == a.episode_total()
    }
    fn allows(&self, other: &Entry, local_progress: u32) -> bool {
        let b = Self::of(&other.anime);
        (self.mal == 0 || b.mal == 0 || self.mal == b.mal)
            && self.movie.zip(b.movie).is_none_or(|(a, b)| a == b)
            && self.total.zip(b.total).is_none_or(|(a, b)| a == b)
            && self.total.is_none_or(|n| other.progress <= n)
            && b.total.is_none_or(|n| local_progress <= n)
    }
}
fn compatible_entries(a: &Entry, b: &Entry) -> bool {
    a.anime.id != 0
        && a.anime.id == b.anime.id
        && !a.anime.catalog_only
        && !b.anime.catalog_only
        && !exceeds_total(a)
        && !exceeds_total(b)
        && TitleMatch::of(&a.anime).allows(b, a.progress)
}
fn can_send(e: &Entry) -> bool {
    valid_status(&e.status)
        && !exceeds_total(e)
        && e.anime.format != "MUSIC"
        && (e.status != "CURRENT"
            || e.progress > 0
            || e.repeat > 0
            || e.count_updated>0
            // A later edit can finish before episode 1. Do not create a
            // zero-progress entry online just to remember the gap.
            || (!e.watched.is_empty() && !e.edit_progress_protected())
            || e.history
                .iter()
                .any(|run| run.episodes.values().any(|ep| ep.watched)))
}
// The protected provider file holds only the last agreed watch fields. Playback
// positions, file paths and library credentials never enter a sync request.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Watch {
    status: String,
    progress: u32,
    repeat: u32,
}
type WatchList = BTreeMap<u64, Watch>;

impl Watch {
    fn from_entry(e: &Entry) -> Self {
        Self {
            status: e.status.clone(),
            progress: e.progress,
            repeat: e.repeat,
        }
    }
    fn put(&self, e: &mut Entry) {
        e.status.clone_from(&self.status);
        e.progress = self.progress;
        e.repeat = self.repeat;
    }
    fn as_entry(&self, id: u64) -> Entry {
        let mut e = Entry {
            anime: Anime {
                id,
                ..Default::default()
            },
            ..Default::default()
        };
        self.put(&mut e);
        e
    }
}
fn snapshot(lib: &Library) -> WatchList {
    lib.entries
        .iter()
        .filter(|(id, e)| **id != 0 && e.anime.id == **id && can_send(e))
        .map(|(&id, e)| (id, Watch::from_entry(e)))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    // Connecting, opening a profile and refreshing are pulls. In particular,
    // connecting an existing library must never upload its local-only titles.
    Refresh,
    Startup,
    Automatic,
}

struct SyncInput {
    from_devices: HashSet<u64>,
    before_import: Option<Arc<HashSet<u64>>>,
    mode: Mode,
    local: WatchList,
    titles: BTreeMap<u64, TitleMatch>,
    // Never send metadata from the public search index to either account.
    unverified: BTreeMap<u64, Anime>,
    // Local only. Neither provider gets edit IDs, offsets or partial episodes.
    // Only the two series with alternate editions can be present.
    protected_progress: Vec<u64>,
    // When two services share a profile, a lower count may have come
    // from the other service. Only a local edit can authorize a reset.
    linked_edits: Option<HashSet<u64>>,
    favorite_edits: BTreeMap<u64, bool>,
}
impl SyncInput {
    fn compatible(&self, row: &Entry) -> bool {
        let id = row.anime.id;
        self.titles.get(&id).is_none_or(|info| {
            let local = self.local.get(&id);
            info.allows(row, local.map_or(0, |watch| watch.progress))
                || (info.matches_legacy_ova(&row.anime)
                    && !exceeds_total(row)
                    && local == Some(&Watch::from_entry(row)))
        })
    }
    fn for_library(lib: &Library, mode: Mode) -> Self {
        Self {
            from_devices: lib
                .entries
                .iter()
                .filter_map(|(&id, e)| e.has_synced_progress().then_some(id))
                .collect(),
            before_import: None,
            mode,
            linked_edits: None,
            local: snapshot(lib),
            titles: lib
                .entries
                .iter()
                .filter(|(id, e)| **id == e.anime.id && !e.anime.catalog_only)
                .map(|(&id, e)| (id, TitleMatch::of(&e.anime)))
                .collect(),
            unverified: lib
                .entries
                .iter()
                .filter(|(id, e)| e.anime.catalog_only && **id == e.anime.id)
                .map(|(&id, e)| (id, e.anime.clone()))
                .collect(),
            protected_progress: lib
                .entries
                .iter()
                .filter_map(|(&id, e)| e.edit_progress_protected().then_some(id))
                .collect(),
            favorite_edits: BTreeMap::new(),
        }
    }
}
#[derive(Default)]
struct Plan {
    downloads: Vec<Entry>,
    uploads: Vec<Change>,
    conflicts: Vec<Entry>,
    skipped: usize,
    invalid_progress: usize,
    unverified: HashSet<u64>,
    follow_up: bool,
}

// Use a live list record when available. For a new watch or favorite, check
// the AniList record directly. Offline search and cached responses are never
// used here, including when MAL is the only linked account.
fn verify_catalog(
    input: &mut SyncInput,
    remote: &BTreeMap<u64, Entry>,
    auth: &Credentials,
    cancel: &Cancel,
) -> Result<Vec<Anime>> {
    let mut confirmed = Vec::new();
    let mut missing = Vec::new();
    let automatic = input.mode == Mode::Automatic && input.before_import.is_none();
    // Establish a read-only baseline on sign-in or import. On an ordinary
    // restart, keep a new offline entry pending for the next automatic sync.
    if input.before_import.is_some() || auth.baseline.is_none() {
        input
            .unverified
            .retain(|id, _| remote.contains_key(id) || input.favorite_edits.contains_key(id));
    }
    let valid = |a: &Anime| {
        input.unverified.get(&a.id).is_some_and(|local| {
            local.matches_official(a)
                && input.local.get(&a.id).is_none_or(|watch| {
                    // A stale catalog can mark a shorter season complete.
                    // Never send that status until the official count agrees.
                    let total = a.episode_total();
                    if watch.status == "COMPLETED" {
                        total == Some(watch.progress)
                    } else {
                        total.is_none_or(|n| watch.progress <= n)
                    }
                })
        })
    };
    for &id in input.unverified.keys() {
        if let Some(row) = remote.get(&id) {
            if valid(&row.anime) {
                confirmed.push(row.anime.clone());
            }
        } else if input.favorite_edits.contains_key(&id)
            || automatic && input.local.contains_key(&id) && !input.from_devices.contains(&id)
        {
            missing.push(id);
        }
    }
    for ids in missing.chunks(50) {
        active(cancel)?;
        let response = graph(
            "",
            "query($ids:[Int]){Page(perPage:50){media(type:ANIME,id_in:$ids){id idMal isAdult format title{romaji english native} synonyms episodes seasonYear status genres coverImage{large}}}}",
            json!({"ids":ids}),
        )?;
        for row in response["Page"]["media"]
            .as_array()
            .ok_or("Missing AniList titles.")?
        {
            if let Some(a) = catalog::parse(row)
                && ids.contains(&a.id)
                && valid(&a)
            {
                confirmed.push(a);
            }
        }
    }
    for a in &confirmed {
        input.unverified.remove(&a.id);
    }
    if input
        .favorite_edits
        .keys()
        .any(|id| input.unverified.contains_key(id))
    {
        return Err("AniList could not verify a favorite. Nen will retry later.".into());
    }
    confirmed.retain(|a| !remote.contains_key(&a.id));
    Ok(confirmed)
}

// Merge fields separately. For example, a status edit in Nen and a progress
// edit on the provider can both succeed, even if the repeat count conflicts.
fn merge_field<T: Clone + Eq>(here: &mut T, there: &mut T, base: &mut T, automatic: bool) -> bool {
    if here == there {
        base.clone_from(here);
    } else if here == base {
        here.clone_from(there);
        base.clone_from(there);
    } else if there == base {
        if automatic {
            there.clone_from(here);
            base.clone_from(here);
        }
    } else {
        return true;
    }
    false
}
fn plan_sync(
    input: &SyncInput,
    remote: &BTreeMap<u64, Entry>,
    baseline: &mut WatchList,
    initial: bool,
) -> Plan {
    let mut plan = Plan::default();
    let automatic = input.mode == Mode::Automatic && input.before_import.is_none();
    if let Some(before) = &input.before_import {
        baseline.retain(|id, _| !input.local.contains_key(id) || before.contains(id));
    }
    for (&id, row) in remote {
        if input.from_devices.contains(&id) {
            continue;
        }
        if input.unverified.contains_key(&id) || row.anime.id != id || !input.compatible(row) {
            plan.unverified.insert(id);
            continue;
        }
        // Older builds could copy the full progress of a combined listing
        // to every part. Keep valid local data and never echo a correction.
        if exceeds_total(row) {
            if !input.local.contains_key(&id) {
                let mut bounded = row.clone();
                bounded.progress = row.anime.episodes;
                bounded.episode = bounded.progress.saturating_add(1);
                plan.downloads.push(bounded);
            }
            plan.invalid_progress += 1;
            continue;
        }
        let value = Watch::from_entry(row);
        let Some(local) = input.local.get(&id) else {
            plan.downloads.push(row.clone());
            baseline.insert(id, value);
            continue;
        };
        let protect = input.protected_progress.contains(&id);
        let Some(base) = baseline.get_mut(&id) else {
            if local == &value {
                baseline.insert(id, value);
            } else if !initial
                || input.mode != Mode::Refresh
                || local.progress > value.progress
                || local.repeat > value.repeat
                || (local.status == "COMPLETED" && value.status != "COMPLETED")
                || (local.status == "REPEATING" && value.status != "REPEATING")
            {
                // A second list can be behind the first. Ask for review before
                // discarding progress or switching runs without a shared baseline.
                plan.conflicts.push(row.clone());
            } else {
                plan.downloads.push(row.clone());
                baseline.insert(id, value);
            }
            continue;
        };
        let mut here = local.clone();
        let mut there = value.clone();
        // A deliberate rewatch starts a new run. Manual changes in Nen
        // already clear the edit guard.
        let new_run = base.status == "COMPLETED"
            && (here.status == "REPEATING" || there.status == "REPEATING");
        if let Some(edits) = &input.linked_edits
            && !new_run
            && ((here.progress != there.progress
                && (there.progress < base.progress
                    || (here.progress < base.progress && !edits.contains(&id))))
                || (here.repeat != there.repeat && here.repeat.min(there.repeat) < base.repeat))
        {
            // Keep both versions until the user resolves the discrepancy.
            plan.conflicts.push(row.clone());
            continue;
        }
        let status = merge_field(
            &mut here.status,
            &mut there.status,
            &mut base.status,
            automatic,
        );
        let progress = if protect && !new_run && here.progress != there.progress {
            if there.progress < base.progress {
                // The remote count was lowered independently. Keep both
                // values for review instead of overwriting either one.
                true
            } else {
                // Both counts describe an unbroken prefix of the TV series.
                // Take the longer prefix even if an earlier sync timed out.
                here.progress = here.progress.max(there.progress);
                base.progress = there.progress;
                if automatic {
                    there.progress = here.progress;
                    base.progress = here.progress;
                }
                false
            }
        } else {
            merge_field(
                &mut here.progress,
                &mut there.progress,
                &mut base.progress,
                automatic,
            )
        };
        let repeat = merge_field(
            &mut here.repeat,
            &mut there.repeat,
            &mut base.repeat,
            automatic,
        );
        if &here != local {
            let mut change = row.clone();
            here.put(&mut change);
            plan.downloads.push(change);
        }
        if there != value {
            let mut target = row.clone();
            there.put(&mut target);
            plan.uploads.push(Change {
                here: Some(target),
                there: Some(row.clone()),
                choice: Choice::Upload,
            });
        }
        if status || progress || repeat {
            let mut change = row.clone();
            there.put(&mut change);
            plan.conflicts.push(change);
        } else if !automatic && here != there && input.before_import.is_none() {
            plan.follow_up = true;
        }
    }
    for (&id, watch) in &input.local {
        if remote.contains_key(&id) || input.from_devices.contains(&id) {
            continue;
        }
        if input.unverified.contains_key(&id) {
            if automatic {
                plan.unverified.insert(id);
            }
            continue;
        }
        // A restart or refresh can race a queued upload. Only sign-in and
        // import should treat an unsent local title as already synchronized.
        if !automatic && (initial || input.before_import.is_some()) {
            baseline.entry(id).or_insert_with(|| watch.clone());
        } else if baseline.get(&id) != Some(watch)
            && !(input.protected_progress.contains(&id)
                && baseline.get(&id).is_some_and(|base| {
                    watch.progress < base.progress
                        && !(base.status == "COMPLETED" && watch.status == "REPEATING")
                }))
        {
            // A remote removal does not remove local history or recreate the
            // entry remotely until the user actually changes the local entry.
            if !automatic {
                plan.follow_up = true;
                continue;
            }
            plan.uploads.push(Change {
                here: Some(watch.as_entry(id)),
                there: None,
                choice: Choice::Upload,
            });
        }
    }
    plan
}

struct Pull {
    preview: preview::LastCheck,
    input: SyncInput,
    plan: Plan,
    favorites: Option<Favorites>,
    catalog: Vec<Anime>,
}

#[derive(Default)]
struct Favorites {
    add: BTreeMap<u64, Anime>,
    remove: HashSet<u64>,
}

fn write_favorites(auth: &Credentials, edits: &BTreeMap<u64, bool>, cancel: &Cancel) -> Result<()> {
    // Only an explicit Favorite action can request a toggle. A restored
    // library or a public AniList username is not a list of pending writes.
    for (&id, &desired) in edits {
        active(cancel)?;
        let media = graph(
            &auth.token,
            "query($id:Int!){Media(id:$id,type:ANIME){isFavourite}}",
            json!({"id":id}),
        )?;
        let favorite = media["Media"]["isFavourite"]
            .as_bool()
            .ok_or("Could not check the AniList favorite.")?;
        if desired != favorite {
            active(cancel)?;
            let result = graph(
                &auth.token,
                "mutation($id:Int!){ToggleFavourite(animeId:$id){anime{nodes{id}}}}",
                json!({"id":id}),
            )?;
            if !result["ToggleFavourite"].is_object() {
                return Err("AniList did not confirm the favorite change.".into());
            }
        }
    }
    Ok(())
}
fn sync_favorites(
    auth: &mut Credentials,
    edits: &BTreeMap<u64, bool>,
    cancel: &Cancel,
) -> Result<Favorites> {
    write_favorites(auth, edits, cancel)?;
    let mut add = BTreeMap::new();
    for page in 1..=100 {
        active(cancel)?;
        let result = graph(
            &auth.token,
            "query($page:Int!){Viewer{favourites{anime(page:$page,perPage:50){pageInfo{hasNextPage} nodes{id idMal title{english romaji} coverImage{large} episodes seasonYear format isAdult}}}}}",
            json!({"page":page}),
        )?;
        let data = &result["Viewer"]["favourites"]["anime"];
        for node in data["nodes"]
            .as_array()
            .ok_or("Missing AniList favorites.")?
        {
            let anime = catalog::parse(node).ok_or("Invalid AniList favorite.")?;
            if anime.format != "MUSIC" {
                add.insert(anime.id, anime);
            }
        }
        if !data["pageInfo"]["hasNextPage"]
            .as_bool()
            .ok_or("Missing favorites page information.")?
        {
            // Never clear a favorite that was saved only on this device.
            let ids: HashSet<_> = add.keys().copied().collect();
            if edits.iter().any(|(id, v)| ids.contains(id) != *v) {
                return Err("AniList has not updated the favorites yet. Try again later.".into());
            }
            let remove = auth.favorites.difference(&ids).copied().collect();
            auth.favorites = ids;
            return Ok(Favorites { add, remove });
        }
    }
    Err("The AniList favorites list exceeds the supported size.".into())
}
fn apply_favorites(lib: &mut Library, changes: Favorites, pending: &BTreeMap<u64, bool>) -> bool {
    let mut changed = false;
    for (id, anime) in changes.add {
        if pending.contains_key(&id) {
            continue;
        }
        let e = lib.entries.entry(id).or_insert_with(|| Entry {
            anime,
            ..Default::default()
        });
        if e.device_favorite {
            continue;
        }
        changed |= !e.favorite;
        e.favorite = true;
    }
    for id in changes.remove {
        if !pending.contains_key(&id)
            && let Some(e) = lib.entries.get_mut(&id)
            && !e.device_favorite
        {
            changed |= e.favorite;
            e.favorite = false;
        }
    }
    changed
}
// Provider imports only add titles or advance existing progress. A review
// cannot downgrade a completed title or overwrite an ongoing rewatch.
fn merge_changes(source: Vec<Entry>, target: Remote, provider: &str) -> Vec<Change> {
    let mut targets: BTreeMap<_, _> = target.rows.into_iter().map(|v| (v.anime.id, v)).collect();
    let mut changes = vec![];
    for mut item in source {
        if exceeds_total(&item) {
            continue;
        }
        // Don't offer to create a second copy of an unresolved MAL entry.
        if provider == MAL
            && (item.anime.mal == 0
                || (target.mal_ids.contains(&item.anime.mal)
                    && !targets.contains_key(&item.anime.id)))
        {
            continue;
        }
        let there = targets.remove(&item.anime.id);
        if let Some(old) = &there {
            if !compatible_entries(&item, old)
                || old.status == "REPEATING"
                || old.progress > item.progress
            {
                continue;
            }
            if old.status == "COMPLETED" {
                item.status.clone_from(&old.status);
            }
            item.repeat = item.repeat.max(old.repeat);
            if old.progress == item.progress {
                if old.status != "PLANNING" && item.status != "COMPLETED" {
                    item.status.clone_from(&old.status);
                }
                if state(Some(old)) == state(Some(&item)) {
                    continue;
                }
            }
        }
        changes.push(Change {
            here: Some(item),
            there,
            choice: Choice::Upload,
        });
    }
    changes
}
// Keep catalog updates independent of profile edits and upload decisions.
fn update_catalog(local: &mut Anime, remote: Anime) -> bool {
    if local.catalog_only {
        if !local.matches_official(&remote) {
            return false;
        }
        let mut remote = remote;
        if remote.episodes == 0 && !remote.total_known && remote.airing_status == "RELEASING" {
            remote.episodes = local.episodes;
        }
        if remote.description.is_empty() {
            remote.description = std::mem::take(&mut local.description);
        }
        if remote.cover.is_empty() {
            remote.cover = std::mem::take(&mut local.cover);
        }
        *local = remote;
        return true;
    }
    let mut changed = false;
    if local.id == remote.id && TitleMatch::of(local).matches_legacy_ova(&remote) {
        local.format.clone_from(&remote.format);
        changed = true;
    }
    if local.mal == 0 && remote.mal > 0 {
        local.mal = remote.mal;
        changed = true;
    }
    // A cached number of aired episodes is not a complete season length.
    if remote.total_known
        && remote.episodes > 0
        && (local.episodes == 0 || !local.total_known && remote.episodes >= local.episodes)
    {
        local.episodes = remote.episodes;
        local.total_known = true;
        changed = true;
    }
    if local.genres.is_empty() && !remote.genres.is_empty() {
        local.genres = remote.genres;
        changed = true;
    }
    if !remote.airing_status.is_empty() && remote.airing_status != local.airing_status {
        local.airing_status = remote.airing_status;
        changed = true;
    }
    if remote.premiere.is_some() && remote.premiere != local.premiere {
        local.premiere = remote.premiere;
        changed = true;
    }
    if remote.end_date.is_some() && remote.end_date != local.end_date {
        local.end_date = remote.end_date;
        changed = true;
    }
    if remote.adult && !local.adult {
        local.adult = true;
        changed = true;
    }
    changed
}

// Return true if the provider filled a gap and the next sync can report
// additional episodes already finished in Nen.
fn import(lib: &mut Library, row: Entry) -> bool {
    let e = lib
        .entries
        .entry(row.anime.id)
        .or_insert_with(|| row.clone());
    if e.status == "COMPLETED" && row.status == "REPEATING" {
        e.start_rewatch();
    }
    e.repeat = row.repeat;
    e.allow_progress_sync();
    e.status = row.status;
    let advanced = row.progress > e.progress;
    e.progress = row.progress;
    e.updated = e.updated.max(row.updated);
    if e.anime.format.is_empty() {
        e.anime.format.clone_from(&row.anime.format);
    }
    update_catalog(&mut e.anime, row.anime);
    e.watched.retain(|n| *n > e.progress);
    e.edits.pending.retain(|n| e.watched.contains(n));
    if advanced && !e.watched.is_empty() {
        e.advance_pending();
        if e.progress > row.progress {
            e.check_completion();
        }
    }
    if e.episode <= e.progress || !e.positions.contains_key(&e.episode) {
        e.episode = e.progress.saturating_add(1)
    }
    e.progress > row.progress
}

pub(super) struct AccountsResult {
    auth: Credentials,
    result: Outcome,
}
enum Outcome {
    Profile(profile_sync::Grant),
    Compared(preview::LastCheck),
    Favorites(BTreeMap<u64, bool>),
    Synced(Box<Pull>),
    Merge(&'static str, Vec<Change>),
    Applied {
        downloads: Vec<Change>,
        sent: usize,
        merged: bool,
    },
}
enum Task {
    Compare,
    Favorites(BTreeMap<u64, bool>),
    Sync(SyncInput),
    Merge(&'static str, PathBuf),
    Apply(Vec<Change>, Option<WatchList>),
}

fn authorize(
    path: &Path,
    provider: &str,
    login: Option<Login>,
    cancel: &Cancel,
) -> Result<Credentials> {
    active(cancel)?;
    let saved_login = login.is_none();
    // Sync and comments may both need the same rotating MyAnimeList token.
    // Read it after the other worker has finished renewing it.
    static MAL_RENEWAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _renewal = (saved_login && provider == MAL)
        .then(|| MAL_RENEWAL.lock().unwrap_or_else(|e| e.into_inner()));
    let mut auth = if let Some(login) = login {
        login.finish(cancel)?
    } else {
        Credentials::read(path)?
    };
    active(cancel)?;
    if provider == MAL && auth.expires < now() + 60 {
        let renewed = exchange(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &auth.refresh),
        ])?;
        active(cancel)?;
        if saved_login {
            // The user may have disconnected or replaced this account during the request.
            let current = Credentials::read(path)?;
            if current.user != auth.user
                || current.refresh != auth.refresh
                || current.token != auth.token
            {
                return Err("The linked account changed. Check it again.".into());
            }
            auth = current;
        }
        auth.token = renewed.token;
        auth.refresh = renewed.refresh;
        auth.expires = renewed.expires;
        // A renewal may invalidate the previous refresh token.
        if saved_login {
            auth.save(path)?;
        }
    }
    Ok(auth)
}
fn current(changes: &[Change], entries: &BTreeMap<u64, Entry>, local: bool) -> bool {
    changes.iter().all(|row| {
        if row.choice == Choice::Keep {
            return true;
        }
        let previous = if local {
            row.here.as_ref()
        } else {
            row.there.as_ref()
        };
        let present = entries.get(&row.id());
        if state(present) != state(previous) {
            return false;
        }
        let Some((a, b)) = present.zip(previous) else {
            return true;
        };
        // A refreshed list can move an entry to a different mapping even
        // when its watch count is identical. Require another review then.
        a.anime.id == row.id()
            && compatible_entries(a, b)
            && (a.anime.mal == b.anime.mal || (local && b.anime.mal == 0))
            && (a.anime.format == "MOVIE") == (b.anime.format == "MOVIE")
    })
}

fn upload_changes(
    provider: &str,
    auth: &mut Credentials,
    changes: &[Change],
    cancel: &Cancel,
) -> Result<usize> {
    let mut sent = 0;
    for change in changes.iter().filter(|c| c.choice == Choice::Upload) {
        let item = change.here.as_ref().ok_or("Missing local entry.")?;
        push_entry(provider, auth, item, change.there.as_ref(), cancel).map_err(|e| {
            format!("Stopped after {sent} uploads. {e} Refresh before trying again.")
        })?;
        sent += 1;
    }
    if sent > 0 && auth.totals.is_some() {
        // read_list captured the pre-upload totals. Refresh once per batch.
        // A failed statistics lookup must not retry an accepted list edit.
        active(cancel)?;
        let refreshed = if provider == ANI {
            anilist_viewer(auth).map(|_| ())
        } else {
            mal_viewer(auth)
        };
        if refreshed.is_err() {
            auth.totals = None;
        }
    }
    Ok(sent)
}

// Applying a review uses a fresh read of the remote list. The local snapshot
// is checked when Apply is clicked and again when the worker returns.
fn resolve_changes(
    changes: Vec<Change>,
    desired: &WatchList,
) -> Result<(Vec<Change>, Vec<Change>)> {
    let mut send = vec![];
    let mut receive = vec![];
    for change in changes {
        let id = change.id();
        let value = desired.get(&id).ok_or("Missing review choice.")?;
        let here = change.here.as_ref().ok_or("Missing local entry.")?;
        let there = change.there.as_ref().ok_or("Missing provider entry.")?;
        let mut row = there.clone();
        value.put(&mut row);
        if !valid_status(&row.status)
            || !compatible_entries(here, there)
            || !compatible_entries(here, &row)
        {
            return Err(
                "The title or episode count needs verification. Refresh to compare again.".into(),
            );
        }
        if value != &Watch::from_entry(there) {
            send.push(Change {
                here: Some(row.clone()),
                there: change.there,
                choice: Choice::Upload,
            });
        }
        if value != &Watch::from_entry(here) {
            receive.push(Change {
                here: change.here,
                there: Some(row),
                choice: Choice::Download,
            });
        }
    }
    Ok((send, receive))
}

fn perform(
    task: Task,
    provider: &'static str,
    path: PathBuf,
    login: Option<Login>,
    cancel: Cancel,
) -> Result<AccountsResult> {
    let connecting = login.is_some();
    let mut auth = authorize(&path, provider, login, &cancel)?;
    let result = match task {
        Task::Favorites(edits) => {
            if provider != ANI || auth.user.is_empty() {
                return Err("Connect AniList first.".into());
            }
            active(&cancel)?;
            anilist_viewer(&mut auth)?;
            write_favorites(&auth, &edits, &cancel)?;
            active(&cancel)?;
            for (&id, &desired) in &edits {
                if desired {
                    auth.favorites.insert(id);
                } else {
                    auth.favorites.remove(&id);
                }
            }
            return Ok(AccountsResult {
                auth,
                result: Outcome::Favorites(edits),
            });
        }
        Task::Compare => {
            let Remote { rows, mal_ids } = read_list(&mut auth, provider, &cancel)?;
            active(&cancel)?;
            let entries = rows.into_iter().map(|e| (e.anime.id, e)).collect();
            let comparison = preview::LastCheck::read(&entries, &auth, &mal_ids);
            return Ok(AccountsResult {
                auth,
                result: Outcome::Compared(comparison),
            });
        }
        Task::Sync(mut input) => {
            let viewer = viewer(&mut auth, provider, &cancel)?;
            active(&cancel)?;
            // Check only on an explicit sign-in. A match lets the user choose
            // the destination before fetching a list or calculating any changes.
            // The tracker still works when the profile service is unavailable.
            if connecting
                && let Some(p) = profile_sync::Provider::named(provider)
                && let Ok(Some(grant)) =
                    profile_sync::Grant::find(p, &auth.token, &auth.user, false)
            {
                active(&cancel)?;
                return Ok(AccountsResult {
                    auth,
                    result: Outcome::Profile(grant),
                });
            }
            let Remote { rows, mal_ids } = read_entries(&auth, viewer, &cancel)?;
            // A build without a stored baseline always initializes in read-only
            // mode, even if it already had a protected sign-in.
            if auth.baseline.is_none() && input.mode == Mode::Automatic {
                input.mode = Mode::Startup;
                input.favorite_edits.clear();
            }
            let remote: BTreeMap<_, _> = rows.into_iter().map(|e| (e.anime.id, e)).collect();
            let confirmed = verify_catalog(&mut input, &remote, &auth, &cancel)?;
            let initial = auth.baseline.is_none();
            let mut plan = plan_sync(
                &input,
                &remote,
                auth.baseline.get_or_insert_with(WatchList::new),
                initial,
            );
            if provider == MAL {
                plan.skipped = mal_ids.len().saturating_sub(remote.len());
            }
            if input.mode == Mode::Automatic && input.before_import.is_none() {
                if provider == MAL {
                    verify_destinations(&mut plan.uploads, &remote, &mal_ids, &cancel, true)?;
                    plan.skipped += plan
                        .uploads
                        .iter()
                        .filter(|v| v.choice == Choice::Keep)
                        .count();
                }
                upload_changes(provider, &mut auth, &plan.uploads, &cancel)?;
                // A skipped MAL mapping is not a successful sync. Leave it
                // eligible for the next poll if a mapping becomes available.
                let baseline = auth.baseline.get_or_insert_with(WatchList::new);
                for change in &plan.uploads {
                    if change.choice == Choice::Upload && change.there.is_none() {
                        baseline.insert(change.id(), input.local[&change.id()].clone());
                    }
                }
            }
            let favorites = if provider == ANI && input.mode == Mode::Automatic {
                Some(sync_favorites(&mut auth, &input.favorite_edits, &cancel)?)
            } else {
                None
            };
            let mut preview = preview::LastCheck::read(&remote, &auth, &mal_ids);
            for change in &plan.uploads {
                if change.choice == Choice::Upload
                    && let Some(e) = &change.here
                {
                    preview.entries.insert(change.id(), e.clone());
                }
            }
            let catalog = remote
                .into_values()
                .filter(|e| !input.unverified.contains_key(&e.anime.id) && input.compatible(e))
                .map(|e| e.anime)
                .chain(confirmed)
                .collect();
            Outcome::Synced(Box::new(Pull {
                preview,
                input,
                plan,
                favorites,
                catalog,
            }))
        }
        Task::Merge(source, path) => {
            let target = read_list(&mut auth, provider, &cancel)?;
            let mut other = authorize(&path, source, None, &cancel)?;
            let list = read_list(&mut other, source, &cancel)?;
            Outcome::Merge(source, merge_changes(list.rows, target, provider))
        }
        Task::Apply(changes, desired) => {
            let Remote { rows, mal_ids } = read_list(&mut auth, provider, &cancel)?;
            let remote = rows.into_iter().map(|e| (e.anime.id, e)).collect();
            if !current(&changes, &remote, false) {
                return Err(
                    "The online list changed during review. Refresh to compare again.".into(),
                );
            }
            let (mut uploads, downloads) = if let Some(values) = &desired {
                resolve_changes(changes, values)?
            } else {
                (changes, Vec::new())
            };
            if provider == MAL {
                verify_destinations(&mut uploads, &remote, &mal_ids, &cancel, false)?;
            }
            let sent = upload_changes(provider, &mut auth, &uploads, &cancel)?;
            let merged = desired.is_none();
            if let Some(values) = desired {
                auth.baseline
                    .get_or_insert_with(WatchList::new)
                    .extend(values);
            }
            Outcome::Applied {
                downloads,
                sent,
                merged,
            }
        }
    };
    active(&cancel)?;
    auth.synced = now();
    Ok(AccountsResult { auth, result })
}
fn account_file(root: &Path, id: u32, provider: &str) -> PathBuf {
    root.join(format!("{provider}-{id}.bin"))
}

// Keep the sign-in in memory until the user chooses a destination. No
// watch list baseline or favorite edits can follow it into another profile.
pub(super) struct ProfileLogin {
    pub provider: profile_sync::Provider,
    auth: Credentials,
    source: Option<u32>,
}

impl ProfileLogin {
    pub fn saved(
        root: &Path,
        slot: u32,
        provider: profile_sync::Provider,
        user: &str,
    ) -> Result<Self> {
        let path = account_file(root, slot, provider.label());
        let auth = authorize(&path, provider.label(), None, &Cancel::default())?;
        if auth.user != user || user.is_empty() || !valid_token(&auth.token) {
            return Err(format!("Refresh {} and try again.", provider.label()));
        }
        Ok(Self {
            provider,
            auth: auth.login_only(),
            source: Some(slot),
        })
    }
    pub fn find(&self) -> Result<profile_sync::Grant> {
        profile_sync::Grant::find(self.provider, &self.auth.token, &self.auth.user, true)?
            .ok_or_else(|| "Could not verify this account.".into())
    }
    pub fn user(&self) -> &str {
        &self.auth.user
    }
    pub fn moves_anilist(&self, slot: u32) -> bool {
        self.source == Some(slot) && self.provider.label() == ANI
    }
    pub fn install(
        &self,
        root: &Path,
        slot: u32,
        lib: &mut Library,
        register: impl FnOnce(&Library) -> Result<()>,
    ) -> Result<()> {
        let target = account_file(root, slot, self.provider.label());
        let changed = "The linked account changed. Check it again.";
        if target.try_exists().map_err(|_| changed)? {
            return Err(changed.into());
        }
        let source = self
            .source
            .map(|id| account_file(root, id, self.provider.label()));
        // Move a previously connected list only after an explicit import.
        // Keep the old protected file until the new profile is on disk.
        let parked = if let Some(source) = source {
            let auth = Credentials::read(&source)?;
            if auth.user != self.auth.user || auth.token != self.auth.token {
                return Err(changed.into());
            }
            let backup = tempfile::NamedTempFile::new_in(root)
                .map_err(|e| e.to_string())?
                .into_temp_path();
            fs::rename(&source, &backup)
                .map_err(|_| "Could not move the connected list. Try again.")?;
            Some((source, backup))
        } else {
            None
        };
        if self.provider.label() == ANI {
            lib.public_user.clone_from(&self.auth.user);
        }
        if let Err(e) = self.auth.save(&target).and_then(|_| register(lib)) {
            let _ = fs::remove_file(&target);
            if let Some((source, backup)) = parked
                && let Err(e) = backup.persist_noclobber(source)
            {
                // Do not discard the original on a second disk error.
                let _ = e.path.keep();
                return Err("Could not restore the connection. Reconnect your list.".into());
            }
            return Err(e);
        }
        Ok(())
    }
}

// Use the active profile's saved accounts on the comments worker. Never
// switch to a different commenter if one of the two accounts changes.
pub(super) fn comment_access_tokens(
    root: &Path,
    profile: u32,
    anilist: Option<&str>,
    mal: Option<&str>,
) -> Option<BTreeMap<&'static str, String>> {
    let mut tokens = BTreeMap::new();
    for (provider, key, user) in [(MAL, "mal", mal), (ANI, "anilist", anilist)] {
        let Some(expected) = user else { continue };
        let path = account_file(root, profile, provider);
        let auth = authorize(&path, provider, None, &Cancel::default()).ok()?;
        if auth.user != expected || expected.is_empty() || !valid_token(&auth.token) {
            return None;
        }
        tokens.insert(key, auth.token);
    }
    (!tokens.is_empty()).then_some(tokens)
}

fn account_heading(ui: &mut Ui, label: &str) {
    ui.label(
        egui::RichText::new(label)
            .font(chrome::bold(15.))
            .extra_letter_spacing(-0.4),
    );
}

fn account_rule(ui: &mut Ui) {
    let (line, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.), egui::Sense::hover());
    ui.painter()
        .hline(line.x_range(), line.center().y, ui.visuals().window_stroke);
}

fn account_separator(ui: &mut Ui) {
    let gap = if ui.clip_rect().height() < 360. {
        8.
    } else {
        15.
    };
    ui.add_space(gap);
    account_rule(ui);
    ui.add_space(gap);
}

fn local_sync_time(seconds: u64) -> Option<windows_sys::Win32::Foundation::SYSTEMTIME> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    if seconds == 0 {
        return None;
    }
    let ticks = seconds.checked_add(11644473600)?.checked_mul(10_000_000)?;
    let filetime = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // A null timezone selects the system timezone at the time of the sync.
    if unsafe {
        FileTimeToSystemTime(&filetime, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) == 0
    } {
        return None;
    }
    Some(local)
}

pub(super) fn sync_stamp(seconds: u64) -> Option<String> {
    let local = local_sync_time(seconds)?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][local.wMonth as usize - 1];
    Some(format!(
        "{month} {}, {}:{:02} {}",
        local.wDay,
        (local.wHour + 11) % 12 + 1,
        local.wMinute,
        if local.wHour < 12 { "AM" } else { "PM" }
    ))
}

pub(super) fn sync_time(seconds: u64) -> Option<String> {
    let local = local_sync_time(seconds)?;
    Some(format!(
        "{}/{}/{}, {}:{:02}:{:02} {}",
        local.wMonth,
        local.wDay,
        local.wYear,
        (local.wHour + 11) % 12 + 1,
        local.wMinute,
        local.wSecond,
        if local.wHour < 12 { "AM" } else { "PM" }
    ))
}

pub(super) fn account_button(ui: &Ui, label: &str, selected: bool) -> egui::Button<'static> {
    let mut text = egui::RichText::new(label);
    if selected {
        text = text.color(if ui.visuals().dark_mode {
            Color32::from_rgb(36, 32, 46)
        } else {
            Color32::WHITE
        });
    }
    let button = egui::Button::new(text).min_size(egui::vec2(0., 36.));
    if selected {
        button
            .fill(ui.visuals().hyperlink_color)
            .stroke(egui::Stroke::NONE)
    } else {
        button
    }
}

// Fit the same 50vh list in the 85vh dialog, leaving room for its actions.
fn review_height(ui: &Ui, controls: f32) -> f32 {
    let height = ui.ctx().content_rect().height();
    (height * 0.5).min((height * 0.85 - controls).max(76.))
}

fn review_field(
    ui: &mut Ui,
    provider: &str,
    row: (&Entry, &Entry, usize),
    choice: &mut Choice,
    one_title: bool,
    stacked: bool,
) {
    let (here, there, i) = row;
    let field = ["Watch status", "Episode progress", "Rewatches"][i];
    let value = |entry: &Entry| match i {
        0 => watch_label(entry).to_owned(),
        1 => entry.progress.to_string(),
        _ => entry.repeat.to_string(),
    };

    let width = ui.available_width();
    let button = if stacked {
        (width - 8.) * 0.5
    } else if provider == MAL {
        184.
    } else {
        148.
    };
    let label = if stacked {
        width
    } else {
        width - button * 2. - 16.
    };
    ui.horizontal_wrapped(|ui| {
        ui.set_row_height(36.);
        if one_title {
            ui.allocate_ui_with_layout(
                egui::vec2(label, 36.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(label);
                    ui.label(field);
                },
            );
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(label, 36.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(label);
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&here.anime.title).font(chrome::bold(13.)),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&here.anime.title);
                    ui.weak(egui::RichText::new(field).size(12.));
                },
            );
        }
        if stacked {
            ui.end_row();
        }
        for (name, side, entry) in [
            ("Nen", Choice::Upload, here),
            (provider, Choice::Download, there),
        ] {
            let name = if name == MAL && button < 172. {
                "MAL"
            } else {
                name
            };
            let text = format!("{name} · {}", value(entry));
            if ui
                .add_sized(
                    [button, 36.],
                    account_button(ui, &text, *choice == side).truncate(),
                )
                .on_hover_text(format!("Keep {text}"))
                .clicked()
            {
                *choice = side;
            }
        }
    });
}

fn review_fields(ui: &mut Ui, review: &mut Review) {
    let provider = review.provider;
    let mut rows = vec![];
    for change in &review.changes {
        let (Some(here), Some(there)) = (&change.here, &change.there) else {
            continue;
        };
        for (i, differs) in changed_fields(here, Some(there)).into_iter().enumerate() {
            if differs {
                rows.push((here, there, i));
            }
        }
    }
    let one_title = review.changes.len() == 1 && rows.len() > 1;
    if one_title && let Some(&(entry, _, _)) = rows.first() {
        let title = &entry.anime.title;
        ui.add(egui::Label::new(egui::RichText::new(title).font(chrome::bold(14.))).truncate())
            .on_hover_text(title);
    }
    account_rule(ui);
    let stacked = ui.available_width() < 480.;
    let bulk = rows.len() > 1;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        ui.spacing_mut().button_padding = egui::vec2(9., 6.);
        // Fit complete rows without cutting a pair of choices in half.
        let row = if stacked { 78. } else { 36. };
        let gap = ui.spacing().item_spacing.y;
        let height = review_height(ui, if one_title { 268. } else { 240. });
        let visible = ((height + gap) / (row + gap)).floor().max(1.);
        chrome::vertical_scroll()
            .id_salt(("review", provider))
            .max_height(visible * (row + gap) - gap)
            .show_rows(ui, row, rows.len(), |ui, range| {
                for &(here, there, i) in &rows[range] {
                    let choice = &mut review
                        .choices
                        .entry(here.anime.id)
                        .or_insert([Choice::Keep; 3])[i];
                    review_field(ui, provider, (here, there, i), choice, one_title, stacked);
                }
            });
        if bulk {
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(29.);
                ui.spacing_mut().item_spacing.x = 18.;
                for (label, choice) in [("Nen", Choice::Upload), (provider, Choice::Download)] {
                    if chrome::quiet_button(ui, &format!("Use {label} for all"), false) {
                        for (here, _, _) in &rows {
                            review.choices.insert(here.anime.id, [choice; 3]);
                        }
                    }
                }
            });
        }
    });
    account_rule(ui);
}
// Each selection names the value to keep. The action names its destination.
fn sync_action(review: &Review) -> String {
    let provider = review.provider;
    let (mut local, mut remote) = (false, false);
    let mut single = None;
    let mut count = 0;
    for change in &review.changes {
        let (Some(here), Some(there)) = (&change.here, &change.there) else {
            continue;
        };
        let choices = review
            .choices
            .get(&change.id())
            .copied()
            .unwrap_or([Choice::Keep; 3]);
        for (field, changed) in changed_fields(here, Some(there)).into_iter().enumerate() {
            if !changed {
                continue;
            }
            let (name, from, to) = match choices[field] {
                Choice::Download => {
                    local = true;
                    ("Nen", here, there)
                }
                Choice::Upload => {
                    remote = true;
                    (provider, there, here)
                }
                Choice::Keep => return "Choose values".into(),
            };
            count += 1;
            single = Some((field, name, from, to));
        }
    }
    if count == 1
        && let Some((field, name, from, to)) = single
    {
        return match field {
            0 => format!("Set {name} to {}", watch_label(to)),
            1 if to.progress < from.progress => format!("Set {name} back to {}", to.progress),
            1 => format!("Update {name} to {}", to.progress),
            _ => format!("Set {name} rewatches to {}", to.repeat),
        };
    }
    match (local, remote) {
        (true, true) => format!("Update Nen and {provider}"),
        (true, false) => "Update Nen".into(),
        (false, true) => format!("Update {provider}"),
        _ => "No changes".into(),
    }
}

fn resolved_values(review: &Review) -> Option<WatchList> {
    let mut resolved = WatchList::new();
    for change in &review.changes {
        let here = change.here.as_ref()?;
        let there = change.there.as_ref()?;
        let choices = review.choices.get(&change.id())?;
        if changed_fields(here, Some(there))
            .into_iter()
            .enumerate()
            .any(|(i, differs)| differs && choices[i] == Choice::Keep)
        {
            return None;
        }
        resolved.insert(
            change.id(),
            Watch {
                status: if choices[0] == Choice::Download {
                    there.status.clone()
                } else {
                    here.status.clone()
                },
                progress: if choices[1] == Choice::Download {
                    there.progress
                } else {
                    here.progress
                },
                repeat: if choices[2] == Choice::Download {
                    there.repeat
                } else {
                    here.repeat
                },
            },
        );
    }
    Some(resolved)
}

fn review_merge(ui: &mut Ui, review: &mut Review, source: &str) {
    let provider = review.provider;
    let changes = &mut review.changes;
    ui.label(format!(
        "Import {} changes from {source} to {provider}",
        changes.len()
    ));
    account_rule(ui);
    chrome::vertical_scroll()
        .id_salt(provider)
        .max_height(review_height(ui, 228.))
        .show_rows(ui, 76., changes.len(), |ui, range| {
            for change in &mut changes[range] {
                let Some(here) = &change.here else { continue };
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    ui.add(egui::Label::new(&here.anime.title).truncate());
                    let current = change
                        .there
                        .as_ref()
                        .map(describe_entry)
                        .unwrap_or_else(|| "New entry".into());
                    ui.weak(
                        egui::RichText::new(format!(
                            "{source}: {} · {provider}: {current}",
                            describe_entry(here)
                        ))
                        .size(11.),
                    );
                    ui.horizontal(|ui| {
                        for (label, choice) in [("Skip", Choice::Keep), ("Send", Choice::Upload)] {
                            if ui
                                .add(account_button(ui, label, change.choice == choice))
                                .clicked()
                            {
                                change.choice = choice;
                            }
                        }
                    });
                });
            }
        });
    account_rule(ui);
}
impl App {
    pub(super) fn account_tick(&mut self, ctx: &Context) {
        if self.dialog != Some(Dialog::Settings)
            || self.tab != "Account"
            || !matches!(self.accounts.page, AccountPage::Preview(_))
            || !self.find_setting.query.trim().is_empty()
            || self.lib.private
        {
            self.accounts.comparing = false;
        }
        if self.lib.private {
            return;
        }
        self.accounts.load(&self.root, self.profiles.active);
        if self.accounts.users.is_empty() {
            return;
        }
        let at = Instant::now();
        // The library save timestamp changes once per save. A position-only
        // save yields an identical snapshot and does not queue a provider call.
        if self.accounts.last_save != Some(self.save_at) {
            self.accounts.last_save = Some(self.save_at);
            self.accounts.observe(snapshot(&self.lib), at);
        }
        if self.accounts.busy
            || self.accounts.review.is_some()
            || self.accounts.prompt.is_some()
            || self.profile_sync.block_switch()
            || crate::network::status().is_err()
        {
            return;
        }
        if self.accounts.comparing || self.dialog == Some(Dialog::Panel(Panel::Range)) {
            return;
        }
        if !self.accounts.favorite_edits.is_empty()
            && self
                .accounts
                .users
                .get(ANI)
                .is_some_and(|account| !account.startup && !account.retry)
        {
            if self.accounts.favorite_edits.keys().any(|id| {
                self.lib
                    .entries
                    .get(id)
                    .is_some_and(|e| e.anime.catalog_only)
            }) {
                self.sync_request(ctx, ANI, Mode::Automatic);
            } else {
                self.account_request(
                    ctx,
                    ANI,
                    Task::Favorites(self.accounts.favorite_edits.clone()),
                );
            }
            return;
        }
        let Some((&provider, account)) = self.accounts.users.iter().min_by_key(|(_, a)| a.due)
        else {
            return;
        };
        if account.due > at {
            ctx.request_repaint_after(account.due - at);
            return;
        }
        self.sync_request(
            ctx,
            provider,
            if account.startup {
                Mode::Startup
            } else {
                Mode::Automatic
            },
        );
    }

    fn sync_input(&self, provider: &'static str, mode: Mode) -> SyncInput {
        let account = self.accounts.users.get(provider);
        let linked_edits = account
            .filter(|_| self.accounts.users.len() > 1)
            .map(|account| {
                self.lib
                    .entries
                    .iter()
                    .filter(|(_, e)| e.count_updated > account.synced.saturating_mul(1000))
                    .map(|(&id, _)| id)
                    .collect()
            });
        let edits = if provider == ANI && mode == Mode::Automatic {
            self.accounts.favorite_edits.clone()
        } else {
            BTreeMap::new()
        };
        SyncInput {
            before_import: account.and_then(|account| account.before_import.clone()),
            linked_edits,
            favorite_edits: edits,
            ..SyncInput::for_library(&self.lib, mode)
        }
    }

    pub(super) fn connect_for_sync(&mut self, ctx: &Context, provider: profile_sync::Provider) {
        if !self.accounts.users.contains_key(provider.label()) {
            self.sync_request(ctx, provider.label(), Mode::Refresh);
        }
    }

    fn sync_request(&mut self, ctx: &Context, provider: &'static str, mode: Mode) {
        self.account_request(ctx, provider, Task::Sync(self.sync_input(provider, mode)));
    }

    fn account_path(&self, provider: &str) -> PathBuf {
        account_file(&self.root, self.profiles.active, provider)
    }
    pub(super) fn account_result(
        &mut self,
        provider: &'static str,
        result: Result<AccountsResult>,
    ) {
        self.accounts.invalidate_previews();
        self.accounts.busy = false;
        self.accounts.watch_pending = false;
        let background = std::mem::take(&mut self.accounts.background);
        let linking = std::mem::take(&mut self.accounts.linking);
        let at = Instant::now();
        if self
            .accounts
            .active
            .take()
            .is_none_or(|(name, c)| name != provider || active(&c).is_err())
            || self.lib.private
        {
            if let Some(account) = self.accounts.users.get_mut(provider) {
                account.due = at + RETRY_WAIT;
                account.retry = true;
            }
            self.accounts.notice =
                "Account request cancelled. Refresh to check any changes already sent.".into();
            return;
        }
        // The browser on a shared PC may still be signed into another
        // person's tracker. Confirm the identities before storing the login.
        if linking
            && (matches!(&result, Ok(r) if matches!(r.result, Outcome::Profile(_)))
                || self.profiles.names.len() > 1
                || self.profiles.sync_ids.contains_key(&self.profiles.active))
            && let Ok(data) = result
        {
            self.accounts.notice.clear();
            self.accounts.prompt = Some(AccountPrompt::Connect(
                provider,
                self.profiles.active,
                Box::new(data),
            ));
            if self.dialog != Some(Dialog::Settings) || self.tab != "Account" {
                self.notice = format!("Confirm {provider} in Settings › Account.");
            }
            return;
        }
        let Err(error) =
            result.and_then(|v| self.apply_account_result(provider, v, background, at))
        else {
            return;
        };
        if let Some(account) = self.accounts.users.get_mut(provider) {
            account.failed(at, error);
            if !background {
                self.accounts.notice.clear();
            }
        } else if !background {
            self.accounts.notice = error;
        }
    }

    fn apply_account_result(
        &mut self,
        provider: &'static str,
        data: AccountsResult,
        background: bool,
        at: Instant,
    ) -> Result<()> {
        let AccountsResult { mut auth, result } = data;
        if let Outcome::Compared(comparison) = result {
            let account = self
                .accounts
                .users
                .get_mut(provider)
                .ok_or("Account disconnected.")?;
            if auth.user != account.user {
                return Err("Account changed.".into());
            }
            account.preview = Some(comparison);
            account.picture.update(auth.picture);
            if matches!(account.issue, Some(SyncIssue::Failed(_))) {
                account.issue = None;
            }
            account.retry = false;
            self.accounts.notice.clear();
            return Ok(());
        }
        let stale = match &result {
            Outcome::Synced(pull) => {
                pull.input.local != snapshot(&self.lib)
                    || pull.plan.downloads.iter().any(|row| {
                        self.lib.entries.get(&row.anime.id).is_some_and(|local| {
                            !local.anime.catalog_only
                                && !TitleMatch::of(&local.anime).allows(row, local.progress)
                        })
                    })
            }
            Outcome::Applied { downloads, .. } => !current(downloads, &self.lib.entries, true),
            Outcome::Compared(_)
            | Outcome::Merge(..)
            | Outcome::Favorites(_)
            | Outcome::Profile(_) => false,
        };
        let path = self.account_path(provider);
        if stale {
            // Retain a new sign-in, but ignore this read if the user watched
            // another episode while the service was responding.
            if !self.accounts.users.contains_key(provider) && !path.exists() {
                auth.baseline = None;
                auth.synced = 0;
                auth.save(&path)?;
                self.accounts
                    .users
                    .insert(provider, Connected::loaded(&auth, at));
            }
            return Err("The local library changed. Refresh to compare again.".into());
        }
        auth.save(&path)
            .map_err(|err| format!("Could not save the sign-in. {err}"))?;
        // Clear this display-only migration hint only after a new sign-in is saved.
        if let Some(hints) = self.profiles.reconnect.get_mut(&self.profiles.active)
            && hints.remove(provider).is_some()
        {
            if hints.is_empty() {
                self.profiles.reconnect.remove(&self.profiles.active);
            }
            if let Err(error) = self.profiles.save(&self.root) {
                self.notice = error.to_string();
            }
        }
        if provider == ANI
            && !self.accounts.users.contains_key(provider)
            && self.lib.public_user != auth.user
        {
            self.lib.public_user.clone_from(&auth.user);
            self.friends = Default::default();
            self.dirty = true;
        }
        let account = self
            .accounts
            .users
            .entry(provider)
            .or_insert_with(|| Connected::loaded(&auth, at));
        account.picture.update(auth.picture);
        account.totals = auth.totals;
        if !matches!(result, Outcome::Favorites(_) | Outcome::Profile(_)) {
            account.completed(at, auth.synced);
        }
        if !background {
            self.accounts.notice.clear();
        }
        match result {
            Outcome::Compared(_) => return Ok(()),
            Outcome::Profile(_) => {
                // Connect only. Read the list on the normal startup path.
                account.startup = true;
                account.due = at;
            }
            Outcome::Favorites(edits) => {
                self.accounts
                    .favorite_edits
                    .retain(|id, value| edits.get(id) != Some(value));
            }
            Outcome::Synced(pull) => {
                let Pull {
                    preview,
                    input,
                    plan,
                    favorites,
                    catalog,
                } = *pull;
                account.before_import = None;
                account.preview = Some(preview);
                if plan.follow_up {
                    account.queue(at);
                }
                // A matching progress record may still predate genres and release dates.
                for anime in catalog {
                    if let Some(entry) = self.lib.entries.get_mut(&anime.id) {
                        self.dirty |= update_catalog(&mut entry.anime, anime);
                    }
                }
                let mut filled_gap = false;
                for row in plan.downloads {
                    filled_gap |= import(&mut self.lib, row);
                    self.dirty = true;
                }
                if let Some(changes) = favorites {
                    self.accounts
                        .favorite_edits
                        .retain(|id, value| input.favorite_edits.get(id) != Some(value));
                    self.dirty |=
                        apply_favorites(&mut self.lib, changes, &self.accounts.favorite_edits);
                }
                if !plan.conflicts.is_empty() {
                    if background {
                        account.issue = Some(SyncIssue::Review);
                    } else {
                        let changes = plan
                            .conflicts
                            .into_iter()
                            .filter_map(|there| {
                                let here = self.lib.entries.get(&there.anime.id)?.clone();
                                Some(Change {
                                    here: Some(here),
                                    there: Some(there),
                                    choice: Choice::Keep,
                                })
                            })
                            .collect();
                        self.accounts.review = Some(Review {
                            provider,
                            source: None,
                            changes,
                            choices: BTreeMap::new(),
                        });
                    }
                } else if !plan.unverified.is_empty() {
                    let count = plan.unverified.len();
                    let title = if count == 1 {
                        plan.unverified
                            .iter()
                            .next()
                            .and_then(|id| self.lib.entries.get(id))
                            .filter(|e| !e.anime.adult || self.lib.show_adult)
                            .map(|e| e.anime.title.clone())
                    } else {
                        None
                    };
                    account.issue = Some(SyncIssue::Unverified(count, title));
                } else if plan.invalid_progress > 0 {
                    account.issue = Some(SyncIssue::InvalidProgress(plan.invalid_progress));
                } else if plan.skipped > 0 {
                    account.issue = Some(SyncIssue::Unmatched(plan.skipped));
                } else if !background {
                    self.notice = format!("{provider} refreshed.");
                }
                self.accounts.observed = snapshot(&self.lib);
                // A download from one service can release completed edits for both.
                if filled_gap {
                    for user in self.accounts.users.values_mut() {
                        user.queue(at);
                    }
                }
            }
            Outcome::Merge(source, changes) => {
                if changes.is_empty() {
                    self.accounts.notice = "No changes to review.".into();
                } else {
                    self.accounts.review = Some(Review {
                        provider,
                        source: Some(source),
                        changes,
                        choices: BTreeMap::new(),
                    });
                }
            }
            Outcome::Applied {
                downloads,
                sent,
                merged,
            } => {
                account.preview = None;
                self.accounts.notice =
                    format!("Imported {} titles. Sent {sent} titles.", downloads.len());
                for change in downloads {
                    if let Some(row) = change.there {
                        if import(&mut self.lib, row) {
                            account.queue(at);
                        }
                        self.dirty = true;
                    }
                }
                if merged {
                    account.startup = true;
                    account.due = at + OPEN_WAIT;
                }
            }
        }
        Ok(())
    }

    fn account_request(&mut self, ctx: &Context, provider: &'static str, task: Task) {
        if self.accounts.busy || self.lib.private || self.profile_sync.block_switch() {
            return;
        }
        let path = self.account_path(provider);
        let background = matches!(task, Task::Favorites(_))
            || matches!(&task,Task::Sync(input) if input.mode!=Mode::Refresh);
        let login = if !path.exists() {
            // A missing token during an automatic refresh is a disconnect.
            // Only the Connect button is allowed to launch the browser.
            if background
                || !matches!(task, Task::Sync(_))
                || self.accounts.users.contains_key(provider)
            {
                self.accounts.users.remove(provider);
                self.accounts.invalidate_previews();
                if provider == ANI {
                    self.accounts.favorite_edits.clear();
                }
                self.accounts.notice = "Reconnect and refresh to compare again.".into();
                return;
            }
            match Login::begin(provider, ctx) {
                Ok(v) => Some(v),
                Err(e) => {
                    self.accounts.notice = e;
                    return;
                }
            }
        } else {
            None
        };
        self.accounts.busy = true;
        self.accounts.watch_pending = matches!(&task,Task::Sync(input) if input.mode==Mode::Automatic)
            || matches!(&task, Task::Apply(_, Some(_)));
        if self.accounts.watch_pending {
            self.accounts.observed = snapshot(&self.lib);
        }
        self.accounts.background = background;
        self.accounts.linking = login.is_some();
        if !background {
            self.accounts.notice = if login.is_some() {
                "Finish signing in in your browser."
            } else if matches!(task, Task::Compare) {
                "Checking watch progress…"
            } else {
                "Updating list…"
            }
            .into();
        }
        let cancel = Cancel::default();
        self.accounts.active = Some((provider, cancel.clone()));
        self.work(ctx, move || {
            Msg::Account(provider, perform(task, provider, path, login, cancel))
        });
    }
    pub(super) fn account_confirmation(&mut self, ctx: &Context) -> bool {
        if self.profile_sync.block_switch() {
            return false;
        }
        if let Some(id) = self.delete_profile {
            let Some(name) = self.profiles.names.get(&id) else {
                self.delete_profile = None;
                return false;
            };
            let question = format!("Delete the {name} profile?");
            let details = "This removes its lists, progress, settings and account connections from this PC. Saved videos stay on disk, including files in Nen Smart Downloads. AniList and MyAnimeList keep their data.";
            if let Some(yes) =
                self.confirm_settings_action(ctx, &question, &[details], "Delete profile")
            {
                self.delete_profile = None;
                if yes {
                    match self.profiles.delete(&self.root, id) {
                        Ok(()) => self.notice = "Profile deleted.".into(),
                        Err(e) => self.notice = e.to_string(),
                    }
                }
            }
            return true;
        }
        if let Some(action) = self.data_action {
            let cache = action == "Clear downloaded cache";
            let description = if cache {
                "Remove temporary streams and catalog data for all profiles? Saved videos will stay."
            } else {
                "Clear saved positions, sources, watch dates, watch time and local Watch together history in this profile? Lists, notes and watched episodes will stay."
            };
            if let Some(yes) =
                self.confirm_settings_action(ctx, &format!("{action}?"), &[description], action)
            {
                self.data_action = None;
                if yes {
                    if self.playing.is_some()
                        || self.torrent.is_some()
                        || self.together.connected()
                        || self.source_switch.is_some()
                        || self.transfer.is_some()
                        || self.downloads.busy()
                    {
                        self.notice =
                            "Stop playback, finish downloads and leave Watch together first."
                                .into();
                    } else if cache {
                        let root = self.root.clone();
                        // Snapshot under the UI lock. Never sweep a session created
                        // after the user confirmed cleanup.
                        let old = crate::stream_cache::Cleanup::startup(&root);
                        self.work(ctx, move || {
                            Msg::CacheCleared(
                                old.clear_unused()
                                    .and_then(|_| crate::library::clear_downloads(&root))
                                    .map_err(|e| e.to_string()),
                            )
                        });
                    } else {
                        self.lib.local_positions.clear();
                        self.lib.local_stamps.clear();
                        self.lib.watch_millis.clear();
                        self.lib.title_millis.clear();
                        self.lib.together_history.clear();
                        self.lib.player.release_names.clear();
                        self.lib.player.release_providers.clear();
                        for entry in self.lib.entries.values_mut() {
                            entry.clear_playback_history();
                        }
                        self.dirty = true;
                        self.notice = "Watch history cleared.".into();
                    }
                }
            }
            return true;
        }
        if let Some(review) = self.accounts.review.take() {
            self.account_review(ctx, review);
            return true;
        }
        let Some(prompt) = self.accounts.prompt.take() else {
            if self.profile_name.is_some()
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.profile_name = None;
            }
            return false;
        };
        let mut import_profile = false;
        let decision = match &prompt {
            AccountPrompt::Connect(provider, slot, data) => {
                if *slot != self.profiles.active || self.lib.private || self.gate.is_guest() {
                    return true;
                }
                if let Outcome::Profile(grant) = &data.result
                    && let Some(profile) = &grant.profile
                    && self.profiles.sync_ids.get(slot) != Some(profile)
                {
                    let user = &data.auth.user;
                    let local = self
                        .profiles
                        .sync_ids
                        .iter()
                        .find_map(|(id, p)| (p == profile).then_some(*id));
                    if let Some(id) = local {
                        let name = self.profiles.names[&id].clone();
                        if let Some(yes) = self.confirm_settings_action(
                            ctx,
                            "Profile already here",
                            &[&format!("{provider} · {user} is linked to {name}.")],
                            "Switch profile",
                        ) {
                            if yes {
                                self.switch_profile(ctx, id);
                            }
                        } else {
                            self.accounts.prompt = Some(prompt);
                        }
                        return true;
                    }
                    let separate = !self.empty_default_profile();
                    let local_name = self.profiles.names[slot].clone();
                    let error = self.accounts.notice.clone();
                    self.settings_prompt(ctx, "Import synced profile?", |ui| {
                        ui.label(format!("{provider}  ·  {user}"));
                        if separate {
                            ui.weak(format!("The {local_name} profile will stay separate."));
                        }
                        if !error.is_empty() {
                            ui.colored_label(ui.visuals().warn_fg_color, error);
                        }
                        ui.horizontal_wrapped(|ui| {
                            if profile_sync::primary(ui, "Import profile").clicked() {
                                import_profile = true;
                                Some(true)
                            } else if ui
                                .button("Connect only")
                                .on_hover_text(format!(
                                    "Use {provider} for the watch list in {local_name}."
                                ))
                                .clicked()
                            {
                                Some(true)
                            } else {
                                None
                            }
                        })
                        .inner
                    })
                } else {
                    self.confirm_settings_action(
                        ctx,
                        &format!("Connect {provider}?"),
                        &[&format!(
                            "Import {}’s watch list into the {} profile?",
                            data.auth.user, self.profiles.names[slot]
                        )],
                        "Connect",
                    )
                }
            }
            AccountPrompt::Switch(_) => {
                let leaving = if self.together.connected() {
                    "leave Watch together"
                } else {
                    "change your active profile"
                };
                self.confirm_settings_action(
                    ctx,
                    "Switch profiles?",
                    &[&format!("Switching profiles will {leaving}. Continue?")],
                    "Switch",
                )
            }
            AccountPrompt::Disconnect(provider) => self.confirm_settings_action(
                ctx,
                &format!("Disconnect {provider} on this device?"),
                &[if self.profile_sync.import_enabled(provider) {
                    "This disconnects the watch list. Profile sync stays on."
                } else {
                    "Your lists and watch history will stay on this device."
                }],
                "Disconnect",
            ),
            AccountPrompt::Import(source) => {
                let target = if *source == ANI { MAL } else { ANI };
                self.confirm_settings_action(
                    ctx,
                    &format!("Import from {source} to {target}?"),
                    &["Nen adds missing titles and fills gaps. It keeps existing scores, notes and the higher episode and rewatch counts."],
                    "Review changes",
                )
            }
            AccountPrompt::Restore(lib) => {
                let new = lib
                    .entries
                    .keys()
                    .filter(|id| !self.lib.entries.contains_key(id))
                    .count();
                let summary = format!("{} anime, {new} new anime.", lib.entries.len());
                let details = "Merge adds missing anime, lists and personal notes. It keeps the higher watch time for each month. Existing entries, preferences and sign-ins stay unchanged.";
                self.confirm_settings_action(ctx, "Restore backup", &[&summary, details], "Merge")
            }
        };
        match decision {
            None => self.accounts.prompt = Some(prompt),
            Some(false) => {}
            Some(true) => match prompt {
                AccountPrompt::Connect(provider, slot, data) => {
                    if self.accounts.users.contains_key(provider)
                        || self.account_path(provider).try_exists().unwrap_or(true)
                    {
                        self.accounts.notice = "The linked account changed. Check it again.".into();
                    } else if import_profile && let Outcome::Profile(grant) = &data.result {
                        let login = ProfileLogin {
                            provider: grant.provider,
                            auth: data.auth.login_only(),
                            source: None,
                        };
                        if let Err(error) = self.import_synced_profile(ctx, grant.clone(), login) {
                            self.accounts.notice = error;
                        }
                        // Switching to the new profile drops the pending login. On
                        // failure keep the choice available without another sign-in.
                        self.accounts.prompt = Some(AccountPrompt::Connect(provider, slot, data));
                    } else if let Err(error) =
                        self.apply_account_result(provider, *data, false, Instant::now())
                    {
                        self.accounts.notice = error;
                    }
                }
                AccountPrompt::Switch(id) => self.switch_profile(ctx, id),
                AccountPrompt::Disconnect(provider) => {
                    if self.accounts.busy {
                        self.accounts.notice = "Wait for the current sync to finish.".into();
                    } else {
                        match fs::remove_file(self.account_path(provider)) {
                            Ok(_) => {
                                self.accounts.users.remove(provider);
                                self.accounts.invalidate_previews();
                                if provider == ANI {
                                    self.accounts.favorite_edits.clear();
                                    self.lib.public_user.clear();
                                    self.friends = Default::default();
                                    self.dirty = true;
                                }
                                self.accounts.notice.clear();
                            }
                            Err(e) => self.accounts.notice = e.to_string(),
                        }
                    }
                }
                AccountPrompt::Import(source) => {
                    let target = if source == ANI { MAL } else { ANI };
                    self.account_request(
                        ctx,
                        target,
                        Task::Merge(source, self.account_path(source)),
                    );
                }
                AccountPrompt::Restore(lib) => {
                    if self.profiles.sync_ids.contains_key(&self.profiles.active) {
                        self.accounts.notice =
                            "Use Import profile to open a backup separately.".into();
                        return true;
                    }
                    self.accounts.library_imported();
                    for (k, v) in lib.entries {
                        self.lib.entries.entry(k).or_insert(v);
                    }
                    for (key, note) in lib.notes {
                        self.lib.notes.entry(key).or_insert(note);
                    }
                    for (month, millis) in lib.watch_millis {
                        let current = self.lib.watch_millis.entry(month).or_default();
                        if millis > *current {
                            *current = millis;
                            if let Some(titles) = lib.title_millis.get(&month) {
                                let total =
                                    titles.values().fold(0u64, |sum, n| sum.saturating_add(*n));
                                if total <= millis {
                                    self.lib.title_millis.insert(month, titles.clone());
                                }
                            }
                        }
                    }
                    for list in lib.lists {
                        if !self.lib.lists.contains(&list) {
                            self.lib.lists.push(list);
                        }
                    }
                    self.dirty = true;
                    self.notice = "Backup restored.".into();
                }
            },
        }
        true
    }

    fn switch_profile(&mut self, ctx: &Context, id: u32) {
        if self.gate.is_guest() || self.gate.busy() {
            return;
        }
        if self.accounts.block_switch() || self.profile_sync.block_switch() {
            self.notice = "Finish account sync before switching profiles.".into();
        } else if self.waiting.is_some()
            || self.playing.is_some()
            || self.transfer.is_some()
            || self.downloads.busy()
        {
            self.notice = "Finish playback and file transfers before switching profiles.".into();
        } else if self.gate.protected(id) {
            self.lock_profile(id, true);
        } else if let Err(e) = self.change_profile(ctx, id) {
            self.notice = e.to_string();
        } else {
            self.dialog = None;
            self.notice = format!("Switched to {}.", self.profiles.names[&id]);
        }
    }

    fn start_profile_edit(&mut self, edit: ProfileEdit) {
        self.profile_name = Some(match edit {
            ProfileEdit::Rename(id) => self.profiles.names[&id].clone(),
            _ => String::new(),
        });
        self.accounts.edit = edit;
        self.accounts.focus_editor = true;
    }

    fn profile_editor(&mut self, ui: &mut Ui) {
        use egui::{
            Key, TextEdit,
            text::{CCursor, CCursorRange},
        };
        let Some(name) = &mut self.profile_name else {
            return;
        };
        let from_file = self.accounts.edit == ProfileEdit::FromFile;
        let id = ui.id().with("profile name");
        let enter = ui.memory(|m| m.has_focus(id)) && ui.input(|i| i.key_pressed(Key::Enter));
        watch::form_label(ui, "Profile name");
        let edit = ui.add(chrome::input(
            TextEdit::singleline(name)
                .id(id)
                .char_limit(40)
                .font(chrome::bold(11.))
                .min_size(egui::vec2(0., 38.))
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(12, 11))
                .hint_text(
                    egui::RichText::new(if from_file {
                        "Use the name in the file"
                    } else {
                        ""
                    })
                    .weak(),
                ),
        ));
        if std::mem::take(&mut self.accounts.focus_editor) {
            edit.request_focus();
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(name.chars().count()),
            )));
            state.store(ui.ctx(), id);
            edit.scroll_to_me(None);
        }
        let action = match self.accounts.edit {
            ProfileEdit::Create => "Create",
            ProfileEdit::FromFile => "Choose file",
            ProfileEdit::Rename(_) => "Save",
        };
        ui.add_space(9.);
        let mut done = enter;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            done |= ui.add(account_button(ui, action, true)).clicked();
            cancel = ui.button("Cancel").clicked();
        });
        ui.add_space(11.);
        if cancel {
            self.profile_name = None;
        } else if done {
            let path = if from_file {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("Nen backup", &["json"])
                    .pick_file()
                else {
                    return;
                };
                Some(path)
            } else {
                None
            };
            match self.submit_profile(path.as_deref()) {
                Ok(()) => self.profile_name = None,
                Err(e) => self.notice = e.to_string(),
            }
        }
    }

    fn submit_profile(&mut self, path: Option<&Path>) -> std::io::Result<()> {
        use crate::library::Profiles;
        use std::io::Error;
        let mut profiles = self.profiles.clone();
        let except = match self.accounts.edit {
            ProfileEdit::Rename(id) => Some(id),
            _ => None,
        };
        let exists = |name: &str| {
            profiles
                .names
                .iter()
                .any(|(&id, n)| Some(id) != except && n.to_lowercase() == name.to_lowercase())
        };
        let mut name = self
            .profile_name
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if self.accounts.edit == ProfileEdit::FromFile && name.is_empty() {
            let file = crate::backup::load_json(
                path.ok_or_else(|| Error::other("Choose a backup file."))?,
            )?;
            let base = file["profile"]["name"]
                .as_str()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let base = base
                .chars()
                .filter(|c| !c.is_control())
                .take(36)
                .collect::<String>();
            let base = if base.is_empty() {
                "Imported"
            } else {
                base.as_str()
            };
            name = base.to_owned();
            let mut n = 2;
            while exists(&name) {
                name = format!("{base} {n}");
                n += 1;
            }
        }
        if name.is_empty() || name.chars().count() > 40 {
            return Err(Error::other("Use a profile name of 1 to 40 characters."));
        }
        if name.chars().any(char::is_control) {
            return Err(Error::other("Invalid profile name."));
        }
        if exists(&name) {
            return Err(Error::other("A profile with that name already exists."));
        }
        if let Some(id) = except {
            *profiles
                .names
                .get_mut(&id)
                .ok_or_else(|| Error::other("Profile not found."))? = name;
            profiles.save(&self.root)?;
            if id == profiles.active {
                self.profile_sync.changed();
            }
        } else {
            // Creation only adds a profile. Switch is a separate user action.
            let lib = if self.accounts.edit == ProfileEdit::FromFile {
                crate::backup::read(path.ok_or_else(|| Error::other("Choose a backup file."))?)?
            } else {
                Library::default()
            };
            let id = profiles.next_id(&self.root)?;
            let new_path = Profiles::path(&self.root, id);
            lib.save(&new_path)?;
            profiles.names.insert(id, name.clone());
            if let Err(e) = profiles.save(&self.root) {
                // Roll back only the new library when publishing the index fails.
                let _ = fs::remove_file(new_path);
                return Err(e);
            }
            self.notice = if path.is_some() {
                format!("Created profile {name} from the file.")
            } else {
                format!("Created profile {name}.")
            };
        }
        self.profiles = profiles;
        Ok(())
    }

    fn profile_row(&mut self, ui: &mut Ui, id: u32, name: &str) {
        let active = id == self.profiles.active;
        let linked = self.profiles.sync_ids.contains_key(&id);
        let protected = self.gate.protected(id);
        let status = if active {
            "Current profile"
        } else if protected {
            "PIN required"
        } else if linked {
            "Linked profile"
        } else {
            ""
        };
        let actions = match (active, protected) {
            (true, true) => 286.,
            (true, false) => 170.,
            (false, _) => 120.,
        };
        let stack = ui.available_width() < actions + 148.;
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.y = 6.;
            let width = if stack {
                ui.available_width()
            } else {
                ui.available_width() - actions - 8.
            };
            ui.allocate_ui_with_layout(
                egui::vec2(width, 36.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let picture = self.profile_picture(ui, id, 28.);
                    let title = egui::Label::new(egui::RichText::new(name).font(chrome::bold(13.)))
                        .truncate();
                    if status.is_empty() {
                        ui.add(title);
                    } else {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.;
                            ui.add(title);
                            if let Some(picture) = picture {
                                let change = ui.add(egui::Link::new(
                                    egui::RichText::new("Change picture").size(11.),
                                ));
                                self.picture_menu(ui, picture.union(change));
                            } else {
                                ui.weak(egui::RichText::new(status).size(11.));
                            }
                        });
                    }
                },
            );
            if stack {
                ui.end_row();
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(7., 7.);
                    if active {
                        self.pin_actions(ui);
                        if ui.button("Rename").clicked() {
                            self.start_profile_edit(ProfileEdit::Rename(id));
                        }
                        return;
                    }
                    if protected {
                        ui.add_space(43.);
                    } else {
                        let mut menu = Menu::new();
                        menu.add("rename", "Edit", "Rename");
                        if !linked {
                            menu.divide();
                            menu.add("delete", "Remove", "Delete profile");
                        }
                        match menu.more(ui, &format!("{name} options"), true, 32.) {
                            Some("rename") => self.start_profile_edit(ProfileEdit::Rename(id)),
                            Some("delete") => self.delete_profile = Some(id),
                            _ => {}
                        }
                    }
                    if ui.button("Switch").clicked() {
                        if self.together.connected() {
                            self.accounts.prompt = Some(AccountPrompt::Switch(id));
                        } else {
                            self.switch_profile(ui.ctx(), id);
                        }
                    }
                },
            );
        });
        ui.add_space(10.);
        account_rule(ui);
    }

    pub(super) fn open_account_section(&mut self, key: &str) {
        self.profile_sync
            .account_page(key == "profile_sync" && !self.lib.private);
        self.accounts.comparing = false;
        self.profile_name = None;
        self.accounts.page = match key {
            "profiles" | "pin" => AccountPage::Profiles,
            "sync" if !self.lib.private => self
                .accounts
                .users
                .keys()
                .next()
                .map_or(AccountPage::Overview, |&provider| {
                    AccountPage::Preview(provider)
                }),
            "backup" => AccountPage::Data,
            _ => AccountPage::Overview,
        };
    }

    pub(super) fn account_settings(&mut self, ui: &mut Ui) {
        if self.gate.is_guest() {
            self.guest_settings(ui);
            return;
        }
        ui.spacing_mut().button_padding = egui::vec2(14., 9.);
        ui.spacing_mut().interact_size.y = 36.;
        ui.spacing_mut().item_spacing.y = 0.;
        if self.profile_sync_page(ui) {
            return;
        }
        self.accounts.load(&self.root, self.profiles.active);
        if let AccountPage::Preview(provider) = self.accounts.page
            && (self.lib.private || !self.accounts.users.contains_key(provider))
        {
            self.open_account_section("overview");
        }
        let page = self.accounts.page;
        let title = match page {
            AccountPage::Overview => return self.account_overview(ui),
            AccountPage::Profiles => "Profiles",
            AccountPage::Preview(_) => "Sync preview",
            AccountPage::Data => "Data and backups",
        };
        let back = ui
            .horizontal(|ui| {
                ui.label(egui::RichText::new(title).font(chrome::bold(17.)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    chrome::quiet_button(ui, "Back", false)
                })
                .inner
            })
            .inner;
        if back {
            self.open_account_section("overview");
            return;
        }
        ui.add_space(9.);
        account_rule(ui);
        match page {
            AccountPage::Profiles => self.profile_settings(ui),
            AccountPage::Preview(provider) => {
                settings_search::anchor(ui, "sync");
                ui.add_space(12.);
                self.sync_preview(ui, provider);
            }
            AccountPage::Data => self.account_data(ui),
            AccountPage::Overview => unreachable!(),
        }
    }

    fn account_overview(&mut self, ui: &mut Ui) {
        let active = self.profiles.active;
        ui.horizontal(|ui| {
            ui.set_row_height(42.);
            ui.spacing_mut().item_spacing.x = 12.;
            if let Some(picture) = self.profile_picture(ui, active, 36.) {
                self.picture_menu(ui, picture);
            }
            let name = &self.profiles.names[&active];
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - 140.).max(36.));
                ui.add(
                    egui::Label::new(egui::RichText::new(name).font(chrome::bold(17.))).truncate(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::quiet_button(ui, "Manage profiles", true) {
                    self.accounts.page = AccountPage::Profiles;
                }
            });
        });
        ui.add_space(9.);
        settings_search::anchor(ui, "profile_sync");
        self.profile_sync_row(ui);
        account_separator(ui);
        ui.horizontal(|ui| {
            ui.set_row_height(32.);
            account_heading(ui, "Anime lists");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.lib.private {
                    ui.weak("Private session");
                } else if self.accounts.has_connections()
                    && chrome::quiet_button(ui, "Sync preview", true)
                {
                    self.open_account_section("sync");
                }
            });
        });
        for provider in [ANI, MAL] {
            ui.add_space(8.);
            if provider == MAL {
                account_rule(ui);
                ui.add_space(8.);
            }
            settings_search::anchor(ui, if provider == ANI { "anilist" } else { "mal" });
            ui.push_id(provider, |ui| self.account_panel(ui, provider));
        }
        if !self.accounts.notice.is_empty() {
            ui.add_space(6.);
            ui.label(&self.accounts.notice);
        }
        account_separator(ui);
        ui.horizontal(|ui| {
            account_heading(ui, "Data and backups");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::quiet_button(ui, "Manage", true) {
                    self.accounts.page = AccountPage::Data;
                }
            });
        });
    }

    fn profile_settings(&mut self, ui: &mut Ui) {
        let active = self.profiles.active;
        let profiles = self.profiles.names.clone();
        settings_search::anchor(ui, "pin");
        ui.push_id(active, |ui| {
            self.profile_row(ui, active, &profiles[&active])
        });
        if self.pin_editor(ui) {
            return;
        }
        for (id, name) in profiles {
            if id != active {
                ui.push_id(id, |ui| self.profile_row(ui, id, &name));
            }
        }
        ui.add_space(11.);
        if self.profile_name.is_some() {
            self.profile_editor(ui);
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(7., 7.);
                ui.spacing_mut().interact_size.y = 36.;
                if ui.button("New profile").clicked() {
                    self.start_profile_edit(ProfileEdit::Create);
                }
                if ui
                    .button("Import profile")
                    .on_hover_text("Create a profile from a Nen backup.")
                    .clicked()
                {
                    self.start_profile_edit(ProfileEdit::FromFile);
                }
                if ui.available_size_before_wrap().x < 140. {
                    ui.end_row();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.guest_action(ui)
                });
            });
        }
    }

    fn account_data(&mut self, ui: &mut Ui) {
        settings_search::anchor(ui, "backup");
        ui.add_space(12.);
        ui.horizontal(|ui| {
            ui.label("Profile backup");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.profiles.sync_ids.contains_key(&self.profiles.active),
                        egui::Button::new("Restore"),
                    )
                    .on_disabled_hover_text("Use Import profile to open a backup separately.")
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("JSON", &["json"])
                        .pick_file()
                {
                    match crate::backup::read(&path) {
                        Ok(lib) => {
                            self.accounts.prompt = Some(AccountPrompt::Restore(Box::new(lib)))
                        }
                        Err(e) => self.notice = e.to_string(),
                    }
                }
                if ui.button("Export").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_file_name("nen-rust-backup.json")
                        .save_file()
                {
                    self.notice = match self.lib.save(&path) {
                        Ok(()) => format!("Saved backup to {}", path.display()),
                        Err(e) => e.to_string(),
                    };
                }
            });
        });
        for (label, action) in [
            ("Downloaded cache", "Clear downloaded cache"),
            ("Watch history", "Clear watch history"),
        ] {
            ui.add_space(12.);
            account_rule(ui);
            ui.add_space(12.);
            ui.horizontal(|ui| {
                ui.label(label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Clear").on_hover_text(action).clicked() {
                        self.data_action = Some(action);
                    }
                });
            });
        }
    }

    fn account_panel(&mut self, ui: &mut Ui, provider: &'static str) {
        let path = self.account_path(provider);
        let connected = path.exists();
        let busy = self.accounts.busy || self.accounts.review.is_some();
        let active = self
            .accounts
            .active
            .as_ref()
            .is_some_and(|(name, _)| *name == provider);
        let account = self.accounts.users.get(provider);
        let synced = account.map_or(0, |a| a.synced);
        let previous = self
            .profiles
            .reconnect
            .get(&self.profiles.active)
            .and_then(|map| map.get(provider));
        let user = account.map(|a| &a.user).or(previous);
        let issue = account
            .and_then(|a| a.issue.as_ref())
            .filter(|_| connected && !active && !self.lib.private);
        let source = if provider == ANI { MAL } else { ANI };
        let can_import = !self.lib.private && self.account_path(source).exists();
        let mut cancel = false;
        let mut request = false;
        let compact = ui.available_width() < 392.;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 34.),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().interact_size.y = 30.;
                ui.spacing_mut().button_padding = egui::vec2(8., 5.);
                ui.spacing_mut().item_spacing.x = 6.;
                if connected {
                    let mut menu = Menu::new();
                    if can_import {
                        menu.add("import", "Download", format!("Import from {source}"));
                        menu.divide();
                    }
                    menu.add("disconnect", "Close", format!("Disconnect {provider}"));
                    match menu.more(ui, &format!("{provider} options"), !busy, 30.) {
                        Some("import") => {
                            self.accounts.prompt = Some(AccountPrompt::Import(source))
                        }
                        Some("disconnect") => {
                            self.accounts.prompt = Some(AccountPrompt::Disconnect(provider))
                        }
                        _ => {}
                    }
                }
                if active {
                    cancel = ui.button("Cancel").clicked();
                } else if connected {
                    let date = sync_stamp(synced).map_or_else(
                        || "No sync yet".into(),
                        |date| format!("Last sync · {date}"),
                    );
                    request = chrome::square_sized(
                        ui,
                        "Refresh",
                        &format!("Sync {provider}\n{date}"),
                        !busy && !self.lib.private,
                        30.,
                    )
                    .clicked();
                    if let Some(issue) = issue {
                        ui.add_space(5.);
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(issue.label()).weak().size(12.),
                                )
                                .frame(false),
                            )
                            .on_hover_text(issue.detail())
                            .clicked()
                        {
                            self.accounts.page = AccountPage::Preview(provider);
                        }
                    }
                } else {
                    let label = if user.is_some() {
                        "Reconnect"
                    } else {
                        "Connect"
                    };
                    request = ui
                        .add_enabled(!busy && !self.lib.private, egui::Button::new(label))
                        .on_hover_text(format!(
                            "{label} {provider} and check for a synced Nen profile"
                        ))
                        .clicked();
                }
                let layout = if compact && user.is_some() {
                    egui::Layout::top_down(egui::Align::Min)
                } else {
                    egui::Layout::left_to_right(egui::Align::Center)
                };
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.), layout, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    let row = ui.label(egui::RichText::new(provider).font(chrome::bold(13.)));
                    if let Some(name) = user {
                        if !compact {
                            ui.add_space((104. - row.rect.width()).max(0.));
                        }
                        ui.add(egui::Label::new(egui::RichText::new(name).weak()).truncate())
                            .on_hover_text(name);
                    }
                });
            },
        );
        if cancel {
            self.accounts.cancel();
        } else if request {
            self.sync_request(ui.ctx(), provider, Mode::Refresh);
        }
    }

    fn account_review(&mut self, ctx: &Context, mut review: Review) {
        let provider = review.provider;
        let title = if let Some(source) = review.source {
            format!("Import from {source}")
        } else {
            format!("Review {provider} sync")
        };
        let private = self.lib.private;
        let mut desired = None;
        let action = self.settings_prompt(ctx, &title, |ui| {
            let (ready, label) = if let Some(source) = review.source {
                review_merge(ui, &mut review, source);
                (
                    review.changes.iter().any(|c| c.choice == Choice::Upload),
                    format!("Import to {provider}"),
                )
            } else {
                review_fields(ui, &mut review);
                desired = resolved_values(&review);
                (desired.is_some(), sync_action(&review))
            };
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 36.),
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    let apply = ui.add_enabled(!private && ready, account_button(ui, &label, true));
                    let cancel = chrome::quiet_button(ui, "Cancel", false);
                    if apply.clicked() {
                        Some(true)
                    } else if cancel {
                        Some(false)
                    } else {
                        None
                    }
                },
            )
            .inner
        });
        if action.is_none() {
            self.accounts.review = Some(review);
        } else if action == Some(true) {
            if review.source.is_some() {
                review.changes.retain(|c| c.choice == Choice::Upload);
            } else {
                for change in &mut review.changes {
                    change.choice = Choice::Download;
                }
                if !current(&review.changes, &self.lib.entries, true) {
                    self.accounts.notice =
                        "The local library changed. Refresh to compare again.".into();
                    return;
                }
            }
            self.account_request(ctx, provider, Task::Apply(review.changes, desired));
        }
    }
}
