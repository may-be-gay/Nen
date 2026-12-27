use super::*;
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

const ANI: &str = "AniList";
const MAL: &str = "MyAnimeList";
const GRAPH: &str = "https://graphql.anilist.co";
const REDIRECT: &str = "http://127.0.0.1:43188/callback";
const CLIENT: &str = match option_env!("mal_app_id") {
    Some(s) => s,
    None => "464ce8e95064e45ef657cfb068f9aa32",
};

#[derive(Serialize, Deserialize, Default)]
struct Credentials {
    user: String,
    token: String,
    refresh: String,
    expires: u64,
    synced: u64,
    #[serde(default)]
    baseline: Option<WatchList>,
    #[serde(default)]
    favorites: HashSet<u64>,
}
fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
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
#[cfg(not(test))]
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
// Unit tests cannot issue provider requests, including unexpected retries.
#[cfg(test)]
use tests::request;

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
        _ => return Err("Account request failed. Please try again later.".into()),
    }
    let v: Value = serde_json::from_slice(parts.next().unwrap_or_default())
        .map_err(|_| "Invalid account response.")?;
    if url == GRAPH {
        if !v["data"].is_object() || v["errors"].as_array().is_some_and(|a| !a.is_empty()) {
            return Err("AniList could not process the request.".into());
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
    let v = graph(&auth.token, "query {Viewer{id name}}", json!({}))?;
    let name = v["Viewer"]["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing AniList viewer.")?;
    if !auth.user.is_empty() && auth.user != name {
        return Err("The connected account changed. Connect again.".into());
    }
    auth.user = name.to_string();
    v["Viewer"]["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| "Missing AniList viewer ID.".into())
}
fn read_list(auth: &mut Credentials, provider: &str, cancel: &Cancel) -> Result<Remote> {
    active(cancel)?;
    let mut rows = BTreeMap::new();
    let mut mal_ids = HashSet::new();
    if provider == ANI {
        let id = anilist_viewer(auth)?;
        active(cancel)?;
        let list = graph(
            &auth.token,
            "query($id:Int!){MediaListCollection(userId:$id,type:ANIME){lists{entries{status progress repeat updatedAt media{id idMal isAdult format title{romaji english} episodes seasonYear coverImage{large}}}}}}",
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
        let user = request(
            "https://api.myanimelist.net/v2/users/@me",
            &auth.token,
            "GET",
            "",
        )?;
        let name = user["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("Missing MyAnimeList viewer.")?;
        if !auth.user.is_empty() && auth.user != name {
            return Err("The connected account changed. Connect again.".into());
        }
        auth.user = name.to_owned();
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
                let ids: Vec<_> = map.keys().collect();
                let media = graph(
                    "",
                    "query($ids:[Int]){Page(perPage:50){media(idMal_in:$ids,type:ANIME){id idMal isAdult format title{romaji english} episodes seasonYear coverImage{large}}}}",
                    json!({"ids":ids}),
                )?;
                for a in media["Page"]["media"]
                    .as_array()
                    .ok_or("Could not map MyAnimeList IDs.")?
                    .iter()
                    .filter_map(catalog::parse)
                {
                    let Some(value) = map.get(&a.mal) else {
                        continue;
                    };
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
            {
                mappings.insert(id, mal);
            }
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
                "No MyAnimeList ID for {}. Skip this title and try again.",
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
struct Connected {
    before_import: Option<Arc<HashSet<u64>>>,
    user: String,
    synced: u64,
    due: Instant,
    startup: bool,
    retry: bool,
    message: String,
}
impl Connected {
    fn loaded(user: String, synced: u64, at: Instant) -> Self {
        Self {
            user,
            synced,
            due: at + OPEN_WAIT,
            startup: true,
            before_import: None,
            retry: false,
            message: String::new(),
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
        self.message = message;
    }
    fn completed(&mut self, at: Instant, synced: u64) {
        self.due = at + PERIOD;
        self.synced = synced;
        self.startup = false;
        self.retry = false;
        self.message.clear();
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
    Switch(u32),
    Import(&'static str),
    Restore(Box<Library>),
}

#[derive(Default)]
pub(super) struct Accounts {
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
    watch_pending: bool,
    background: bool,
}

impl Accounts {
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
                        self.users.insert(
                            provider,
                            Connected::loaded(auth.user, auth.synced, Instant::now()),
                        );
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
    pub(super) fn profile_label(&mut self, root: &Path, id: u32) -> String {
        self.load(root, id);
        let mut label = String::from("Current profile");
        for (provider, account) in &self.users {
            label.push_str(&format!(" · {provider}: {}", account.user));
        }
        label
    }
    pub(super) fn cancel_if_private(&mut self, private: bool) {
        if private {
            self.cancel();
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
fn describe_entry(e: &Entry) -> String {
    if e.repeat > 0 {
        format!("{} ({}, ×{})", e.status, e.progress, e.repeat)
    } else {
        format!("{} ({})", e.status, e.progress)
    }
}
fn state(e: Option<&Entry>) -> Option<(&str, u32, u32)> {
    e.map(|v| (v.status.as_str(), v.progress, v.repeat))
}
fn can_send(e: &Entry) -> bool {
    valid_status(&e.status)
        && e.anime.format != "MUSIC"
        && (e.status != "CURRENT"
            || e.progress > 0
            || e.repeat > 0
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
    before_import: Option<Arc<HashSet<u64>>>,
    mode: Mode,
    local: WatchList,
    // Local only. Neither provider gets edit IDs, offsets or partial episodes.
    // Only the two series with alternate editions can be present.
    protected_progress: Vec<u64>,
    favorite_edits: BTreeMap<u64, bool>,
}
impl SyncInput {
    fn for_library(lib: &Library, mode: Mode) -> Self {
        Self {
            before_import: None,
            mode,
            local: snapshot(lib),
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
    first_pull: bool,
) -> Plan {
    let mut plan = Plan::default();
    let automatic = input.mode == Mode::Automatic && input.before_import.is_none();
    if let Some(before) = &input.before_import {
        baseline.retain(|id, _| !input.local.contains_key(id) || before.contains(id));
    }
    for (&id, row) in remote {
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
            } else if !first_pull || (protect && local.progress > value.progress) {
                // No common ancestor. Never guess which version is newer.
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
        }
    }
    for (&id, watch) in &input.local {
        if remote.contains_key(&id) {
            continue;
        }
        if !automatic {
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
    input: SyncInput,
    plan: Plan,
    favorites: Option<Favorites>,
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
        changed |= !e.favorite;
        e.favorite = true;
    }
    for id in changes.remove {
        if !pending.contains_key(&id)
            && let Some(e) = lib.entries.get_mut(&id)
        {
            changed |= e.favorite;
            e.favorite = false;
        }
    }
    changed
}
// Provider imports only add titles or advance existing progress. A review
// cannot downgrade a completed title or overwrite an ongoing rewatch.
fn merge_changes(source: Vec<Entry>, target: Vec<Entry>, provider: &str) -> Vec<Change> {
    let mut targets: BTreeMap<_, _> = target.into_iter().map(|v| (v.anime.id, v)).collect();
    let mut changes = vec![];
    for mut item in source {
        if provider == MAL && item.anime.mal == 0 {
            continue;
        }
        let there = targets.remove(&item.anime.id);
        if let Some(old) = &there {
            if old.status == "REPEATING" || old.progress > item.progress {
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
    e.status = row.status;
    let advanced = row.progress > e.progress;
    e.progress = row.progress;
    e.updated = e.updated.max(row.updated);
    if e.anime.mal == 0 {
        e.anime.mal = row.anime.mal
    }
    if e.anime.episodes == 0 {
        e.anime.episodes = row.anime.episodes
    }
    if e.anime.format.is_empty() {
        e.anime.format = row.anime.format
    }
    e.anime.adult |= row.anime.adult;
    e.watched.retain(|n| *n > e.progress);
    if advanced && e.edit_progress_protected() {
        e.advance_pending();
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
    Favorites(BTreeMap<u64, bool>),
    Synced(Pull),
    Merge(&'static str, Vec<Change>),
    Applied {
        downloads: Vec<Change>,
        sent: usize,
        merged: bool,
    },
}
enum Task {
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
    let mut auth = if let Some(login) = login {
        login.finish(cancel)?
    } else {
        Credentials::read(path)?
    };
    active(cancel)?;
    if provider == MAL && auth.expires < now() + 60 {
        let mut renewed = exchange(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &auth.refresh),
        ])?;
        active(cancel)?;
        renewed.user = auth.user;
        renewed.synced = auth.synced;
        renewed.baseline = auth.baseline;
        renewed.favorites = auth.favorites;
        auth = renewed;
        // A renewal may invalidate the previous refresh token.
        auth.save(path)?;
    }
    Ok(auth)
}
fn current(changes: &[Change], entries: &BTreeMap<u64, Entry>, local: bool) -> bool {
    changes.iter().all(|row| {
        row.choice == Choice::Keep
            || state(entries.get(&row.id()))
                == state(if local {
                    row.here.as_ref()
                } else {
                    row.there.as_ref()
                })
    })
}

fn upload_changes(
    provider: &str,
    auth: &Credentials,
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
        Task::Sync(mut input) => {
            let Remote { rows, mal_ids } = read_list(&mut auth, provider, &cancel)?;
            // A build without a stored baseline always initializes in read-only
            // mode, even if it already had a protected sign-in.
            if auth.baseline.is_none() && input.mode == Mode::Automatic {
                input.mode = Mode::Startup;
                input.favorite_edits.clear();
            }
            let remote: BTreeMap<_, _> = rows.into_iter().map(|e| (e.anime.id, e)).collect();
            let first_pull = auth.baseline.is_none() && input.mode == Mode::Refresh;
            let mut plan = plan_sync(
                &input,
                &remote,
                auth.baseline.get_or_insert_with(WatchList::new),
                first_pull,
            );
            if input.mode == Mode::Automatic && input.before_import.is_none() {
                if provider == MAL {
                    verify_destinations(&mut plan.uploads, &remote, &mal_ids, &cancel, true)?;
                    plan.skipped = plan
                        .uploads
                        .iter()
                        .filter(|v| v.choice == Choice::Keep)
                        .count();
                }
                upload_changes(provider, &auth, &plan.uploads, &cancel)?;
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
            Outcome::Synced(Pull {
                input,
                plan,
                favorites,
            })
        }
        Task::Merge(source, path) => {
            let rows = read_list(&mut auth, provider, &cancel)?.rows;
            let mut other = authorize(&path, source, None, &cancel)?;
            let list = read_list(&mut other, source, &cancel)?;
            Outcome::Merge(source, merge_changes(list.rows, rows, provider))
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
            let sent = upload_changes(provider, &auth, &uploads, &cancel)?;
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
    ui.add_space(23.);
    account_rule(ui);
    ui.add_space(20.);
}

fn sync_time(seconds: u64) -> Option<String> {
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

fn account_button(ui: &Ui, label: &str, selected: bool) -> egui::Button<'static> {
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

fn review_fields(ui: &mut Ui, review: &mut Review) {
    let provider = review.provider;
    ui.label(egui::RichText::new("Choose which values to keep.").size(12.));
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
    account_rule(ui);
    chrome::vertical_scroll()
        .id_salt(("review", provider))
        .max_height(review_height(ui, 340.))
        .show_rows(ui, 76., rows.len(), |ui, range| {
            for &(here, there, i) in &rows[range] {
                let field = ["Watch status", "Episode progress", "Rewatches"][i];
                let value = |entry: &Entry| match i {
                    0 => entry.status.clone(),
                    1 => entry.progress.to_string(),
                    _ => entry.repeat.to_string(),
                };
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    ui.add(egui::Label::new(format!("{} - {field}", here.anime.title)).truncate());
                    ui.weak(
                        egui::RichText::new(format!(
                            "Nen: {} · {provider}: {}",
                            value(here),
                            value(there)
                        ))
                        .size(11.),
                    );
                    let choice = &mut review
                        .choices
                        .entry(here.anime.id)
                        .or_insert([Choice::Keep; 3])[i];
                    ui.horizontal(|ui| {
                        for (name, side) in [("Nen", Choice::Upload), (provider, Choice::Download)]
                        {
                            if ui
                                .add(account_button(ui, &format!("Use {name}"), *choice == side))
                                .clicked()
                            {
                                *choice = side;
                            }
                        }
                    });
                });
            }
        });
    account_rule(ui);
    ui.label("Select all");
    ui.horizontal(|ui| {
        for (label, choice) in [("Nen", Choice::Upload), (provider, Choice::Download)] {
            let selected = rows.iter().all(|(here, _, field)| {
                review
                    .choices
                    .get(&here.anime.id)
                    .is_some_and(|v| v[*field] == choice)
            });
            if ui.add(account_button(ui, label, selected)).clicked() {
                for (here, _, _) in &rows {
                    review.choices.insert(here.anime.id, [choice; 3]);
                }
            }
        }
    });
    account_rule(ui);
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
                        .map(|e| describe_entry(e))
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
        if self.accounts.busy || self.accounts.review.is_some() || crate::network::status().is_err()
        {
            return;
        }
        if !self.accounts.favorite_edits.is_empty()
            && self
                .accounts
                .users
                .get(ANI)
                .is_some_and(|account| !account.startup && !account.retry)
        {
            self.account_request(
                ctx,
                ANI,
                Task::Favorites(self.accounts.favorite_edits.clone()),
            );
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

    fn sync_request(&mut self, ctx: &Context, provider: &'static str, mode: Mode) {
        let edits = if provider == ANI && mode == Mode::Automatic {
            self.accounts.favorite_edits.clone()
        } else {
            BTreeMap::new()
        };
        let input = SyncInput {
            before_import: self
                .accounts
                .users
                .get(provider)
                .and_then(|account| account.before_import.clone()),
            favorite_edits: edits,
            ..SyncInput::for_library(&self.lib, mode)
        };
        self.account_request(ctx, provider, Task::Sync(input));
    }

    fn account_path(&self, provider: &str) -> PathBuf {
        account_file(&self.root, self.profiles.active, provider)
    }
    pub(super) fn account_result(
        &mut self,
        provider: &'static str,
        result: Result<AccountsResult>,
    ) {
        self.accounts.busy = false;
        self.accounts.watch_pending = false;
        let background = std::mem::take(&mut self.accounts.background);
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
        let Err(error) =
            result.and_then(|v| self.apply_account_result(provider, v, background, at))
        else {
            return;
        };
        if let Some(account) = self.accounts.users.get_mut(provider) {
            account.failed(at, error.clone());
        }
        if !background {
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
        let stale = match &result {
            Outcome::Synced(pull) => pull.input.local != snapshot(&self.lib),
            Outcome::Applied { downloads, .. } => !current(downloads, &self.lib.entries, true),
            Outcome::Merge(..) | Outcome::Favorites(_) => false,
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
                    .insert(provider, Connected::loaded(auth.user, 0, at));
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
            .or_insert_with(|| Connected::loaded(auth.user, auth.synced, at));
        if !matches!(result, Outcome::Favorites(_)) {
            account.completed(at, auth.synced);
        }
        if !background {
            self.accounts.notice.clear();
        }
        match result {
            Outcome::Favorites(edits) => {
                self.accounts
                    .favorite_edits
                    .retain(|id, value| edits.get(id) != Some(value));
            }
            Outcome::Synced(Pull {
                input,
                plan,
                favorites,
            }) => {
                account.before_import = None;
                for row in plan.downloads {
                    if import(&mut self.lib, row) {
                        account.queue(at);
                    }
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
                        account.message =
                            format!("Some {provider} changes need review. Use Refresh.");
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
                } else if plan.skipped > 0 {
                    account.message =
                        format!("{} entries have no MyAnimeList match.", plan.skipped);
                } else if !background {
                    self.accounts.notice = format!("{provider} refreshed.");
                }
                self.accounts.observed = snapshot(&self.lib);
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
        if self.accounts.busy || self.lib.private {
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
        if !background {
            self.accounts.notice = if login.is_some() {
                "Finish signing in in your browser."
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
                "Clear saved positions, sources, watch time and local Watch together history in this profile? Lists, notes and watched episodes will stay."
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
                        self.lib.together_history.clear();
                        self.lib.player.release_names.clear();
                        self.lib.player.release_providers.clear();
                        for entry in self.lib.entries.values_mut() {
                            entry.positions.clear();
                            entry.durations.clear();
                            entry.sources.clear();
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
        let decision = match &prompt {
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
            AccountPrompt::Import(source) => {
                let target = if *source == ANI { MAL } else { ANI };
                let question =
                    format!("This will import all of your {source} history to {target}, continue?");
                let details = "Missing anime will be added. Existing entries will be updated where data is missing or progress is behind. Higher episode and rewatch counts will be kept. Existing scores and notes will be kept.";
                self.confirm_settings_action(
                    ctx,
                    &format!("Import from {source}"),
                    &[&question, details],
                    "Continue",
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
                AccountPrompt::Switch(id) => self.switch_profile(ctx, id),
                AccountPrompt::Import(source) => {
                    let target = if source == ANI { MAL } else { ANI };
                    self.account_request(
                        ctx,
                        target,
                        Task::Merge(source, self.account_path(source)),
                    );
                }
                AccountPrompt::Restore(lib) => {
                    self.accounts.library_imported();
                    for (k, v) in lib.entries {
                        self.lib.entries.entry(k).or_insert(v);
                    }
                    for (key, note) in lib.notes {
                        self.lib.notes.entry(key).or_insert(note);
                    }
                    for (month, millis) in lib.watch_millis {
                        let current = self.lib.watch_millis.entry(month).or_default();
                        *current = (*current).max(millis);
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
        if self.accounts.busy || self.accounts.review.is_some() {
            self.notice = "Finish account sync before switching profiles.".into();
        } else if self.waiting.is_some()
            || self.playing.is_some()
            || self.transfer.is_some()
            || self.downloads.busy()
        {
            self.notice = "Finish playback and file transfers before switching profiles.".into();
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
        } else {
            // Creation only adds a profile. Switch is a separate user action.
            let lib = if self.accounts.edit == ProfileEdit::FromFile {
                crate::backup::read(path.ok_or_else(|| Error::other("Choose a backup file."))?)?
            } else {
                Library::default()
            };
            let mut id = profiles.names.keys().next_back().copied().unwrap_or(0);
            loop {
                id = id
                    .checked_add(1)
                    .ok_or_else(|| Error::other("Too many profiles."))?;
                let [library, ani, mal, smart] = Profiles::files(&self.root, id);
                if !library.try_exists()?
                    && !ani.try_exists()?
                    && !mal.try_exists()?
                    && !smart.try_exists()?
                {
                    break;
                }
            }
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
        let detail = active.then(|| self.accounts.profile_label(&self.root, id));
        let text = if active {
            ui.visuals().hyperlink_color
        } else {
            ui.visuals().text_color()
        };
        let font = chrome::bold(13.);
        let actions = if active { 74. } else { 219. };
        let stack = ui.available_width()
            < actions
                + 11.
                + ui.painter()
                    .layout_no_wrap(name.to_owned(), font.clone(), text)
                    .size()
                    .x;
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            let width = if stack {
                ui.available_width()
            } else {
                ui.available_width() - actions - 8.
            };
            ui.allocate_ui_with_layout(
                egui::vec2(width, 36.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    if active {
                        ui.add_space(1.);
                    }
                    if detail.is_none() {
                        ui.add_space(9.);
                    }
                    ui.label(egui::RichText::new(name).font(font).color(text));
                    if let Some(detail) = detail {
                        ui.add_space(2.);
                        ui.weak(egui::RichText::new(detail).size(11.));
                    }
                },
            );
            if !active && ui.button("Switch").clicked() {
                if self.together.connected() {
                    self.accounts.prompt = Some(AccountPrompt::Switch(id));
                } else {
                    self.switch_profile(ui.ctx(), id);
                }
            }
            if ui.button("Rename").clicked() {
                self.start_profile_edit(ProfileEdit::Rename(id));
            }
            if !active && ui.button("Delete").clicked() {
                self.delete_profile = Some(id);
            }
        });
        ui.add_space(10.);
        account_rule(ui);
    }

    pub(super) fn account_settings(&mut self, ui: &mut Ui) {
        let ctx = &ui.ctx().clone();
        ui.spacing_mut().button_padding = egui::vec2(14., 9.);
        ui.spacing_mut().interact_size.y = 36.;
        ui.spacing_mut().item_spacing.y = 0.;
        ui.add_space(1.);
        account_heading(ui, "Profiles");
        ui.add_space(13.);
        account_rule(ui);
        let active = self.profiles.active;
        let profiles = self.profiles.names.clone();
        self.profile_row(ui, active, &profiles[&active]);
        for (id, name) in profiles {
            if id != active {
                self.profile_row(ui, id, &name);
            }
        }
        ui.add_space(11.);
        self.profile_editor(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            ui.spacing_mut().interact_size.y = 37.;
            if ui
                .add(egui::Button::new("New profile").min_size(egui::vec2(95., 37.)))
                .clicked()
            {
                self.start_profile_edit(ProfileEdit::Create);
            }
            if ui.button("New profile from file").clicked() {
                self.start_profile_edit(ProfileEdit::FromFile);
            }
        });
        ui.add_space(22.);
        account_rule(ui);
        ui.add_space(21.);
        ui.spacing_mut().item_spacing.y = 8.;
        if !self.accounts.notice.is_empty() {
            ui.label(&self.accounts.notice);
        }
        if self.lib.private {
            ui.weak("End the private session to sync your accounts.");
        }
        ui.spacing_mut().item_spacing.y = 0.;
        self.account_panel(ui, ANI);
        account_separator(ui);
        self.account_panel(ui, MAL);
        account_separator(ui);
        account_heading(ui, "Local data");
        ui.add_space(13.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding.x = 13.;
            for (action, width) in [
                ("Clear downloaded cache", 167.),
                ("Clear watch history", 136.),
            ] {
                if ui
                    .add(egui::Button::new(action).min_size(egui::vec2(width, 36.)))
                    .clicked()
                {
                    self.data_action = Some(action);
                }
            }
        });
        ui.add_space(11.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.5;
            if ui.button("Export backup").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("nen-rust-backup.json")
                    .save_file()
            {
                self.notice = match self.lib.save(&path) {
                    Ok(()) => format!("Saved backup to {}", path.display()),
                    Err(e) => e.to_string(),
                };
            }
            if ui.button("Restore backup").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
            {
                match crate::backup::read(&path) {
                    Ok(lib) => self.accounts.prompt = Some(AccountPrompt::Restore(Box::new(lib))),
                    Err(e) => self.notice = e.to_string(),
                }
            }
        });
        ui.add_space(8.);
        ui.spacing_mut().item_spacing.y = 8.;
        ui.collapsing("Public list and friends", |ui| {
            ui.label("Public AniList username");
            if ui
                .add(chrome::input(egui::TextEdit::singleline(
                    &mut self.lib.public_user,
                )))
                .changed()
            {
                self.friends = Default::default();
                self.dirty = true
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.friend_busy && !self.lib.public_user.trim().is_empty(),
                        egui::Button::new("Refresh friends"),
                    )
                    .clicked()
                {
                    self.refresh_friends(ctx);
                }
                if ui
                    .add_enabled(
                        !self.list_busy && !self.lib.public_user.trim().is_empty(),
                        egui::Button::new("Import missing titles"),
                    )
                    .clicked()
                {
                    self.list_busy = true;
                    let user = self.lib.public_user.trim().to_owned();
                    self.work(ctx, move || {
                        let r = crate::social::list(&user);
                        Msg::PublicList(user, r)
                    });
                }
            });
        });
    }
    fn account_panel(&mut self, ui: &mut Ui, provider: &'static str) {
        self.accounts.load(&self.root, self.profiles.active);
        let path = self.account_path(provider);
        let title = if let Some(account) = self.accounts.users.get(provider) {
            format!("{provider} for {}", account.user)
        } else {
            provider.into()
        };
        account_heading(ui, &title);
        let busy = self.accounts.busy || self.accounts.review.is_some();
        ui.add_space(13.);
        if let Some(account) = self.accounts.users.get(provider) {
            let line = sync_time(account.synced)
                .map(|date| format!("Last sync: {date}."))
                .unwrap_or_else(|| "No sync yet.".into());
            ui.label(line);
            if !account.message.is_empty() {
                ui.label(&account.message);
            }
            ui.add_space(if provider == MAL { 11. } else { 10. });
        } else if !path.exists()
            && let Some(previous) = self
                .profiles
                .reconnect
                .get(&self.profiles.active)
                .and_then(|map| map.get(provider))
        {
            ui.weak(format!(
                "Sign in again to reconnect {previous}. Your local lists and progress are saved."
            ));
            ui.add_space(10.);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            let (action, width) = if path.exists() {
                ("Refresh", 71.)
            } else if provider == ANI {
                ("Connect AniList", 117.)
            } else {
                ("Connect MyAnimeList", 152.)
            };
            if ui
                .add_enabled(
                    !busy && !self.lib.private,
                    egui::Button::new(action).min_size(egui::vec2(width, 36.)),
                )
                .clicked()
            {
                self.sync_request(ui.ctx(), provider, Mode::Refresh);
            }
            if self
                .accounts
                .active
                .as_ref()
                .is_some_and(|(name, _)| *name == provider)
                && ui.button("Cancel").clicked()
            {
                self.accounts.cancel();
            }
            if path.exists()
                && ui
                    .add_enabled(
                        !busy,
                        egui::Button::new("Disconnect").min_size(egui::vec2(92., 36.)),
                    )
                    .clicked()
            {
                match fs::remove_file(&path) {
                    Ok(_) => {
                        self.accounts.users.remove(provider);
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
            let (source, width) = if provider == ANI {
                (MAL, 174.)
            } else {
                (ANI, 139.)
            };
            ui.spacing_mut().button_padding.x = 13.;
            if path.exists()
                && self.account_path(source).exists()
                && ui
                    .add_enabled(
                        !busy && !self.lib.private,
                        egui::Button::new(format!("Import from {source}"))
                            .min_size(egui::vec2(width, 36.)),
                    )
                    .clicked()
            {
                self.accounts.prompt = Some(AccountPrompt::Import(source));
            }
        });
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
                    "Apply changes",
                )
            } else {
                review_fields(ui, &mut review);
                desired = resolved_values(&review);
                (desired.is_some(), "Apply sync")
            };
            ui.horizontal_wrapped(|ui| {
                let apply = ui.add_enabled(!private && ready, account_button(ui, label, true));
                let cancel = ui.button("Cancel");
                if apply.clicked() {
                    Some(true)
                } else if cancel.clicked() {
                    Some(false)
                } else {
                    None
                }
            })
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
#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::library::Profiles;
    use std::{cell::RefCell, collections::VecDeque};
    type Expected = (&'static str, &'static str, Value);
    thread_local! {
        static REPLIES:RefCell<VecDeque<Expected>>=const{RefCell::new(VecDeque::new())};
        static SENT:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
    }
    pub(super) fn request(url: &str, token: &str, method: &str, data: &str) -> Result<Value> {
        assert!(token.is_empty() || token == "fixture-secret-sample");
        assert!(
            url == GRAPH
                || url.starts_with("https://api.myanimelist.net/v2/")
                || url == "https://myanimelist.net/v1/oauth2/token"
        );
        let (verb, expected, reply) = REPLIES
            .with(|v| v.borrow_mut().pop_front())
            .expect("unexpected provider call");
        assert_eq!(method, verb);
        assert!(
            url.contains(expected) || data.contains(expected),
            "missing {expected}"
        );
        SENT.with(|v| v.borrow_mut().push(data.to_owned()));
        let value = if url == GRAPH {
            json!({"data":reply})
        } else {
            reply
        };
        parse_response(format!("{value}\n200").as_bytes(), url)
    }
    fn protected(baseline: Option<WatchList>) -> Credentials {
        Credentials {
            user: "fixture".into(),
            token: "fixture-secret-sample".into(),
            expires: u64::MAX,
            baseline,
            ..Default::default()
        }
    }

    fn mock_run(
        provider: &'static str,
        auth: Credentials,
        task: Task,
        replies: Vec<Expected>,
    ) -> (Result<AccountsResult>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = account_file(dir.path(), 0, provider);
        auth.save(&path).unwrap();
        REPLIES.with(|v| *v.borrow_mut() = replies.into());
        let result = perform(task, provider, path, None, Cancel::default());
        REPLIES.with(|v| assert!(v.borrow().is_empty()));
        let sent = SENT.with(|v| std::mem::take(&mut *v.borrow_mut()));
        (result, sent)
    }
    fn watch(progress: u32, status: &str) -> Watch {
        Watch {
            status: status.into(),
            progress,
            repeat: 0,
        }
    }
    fn sync(mode: Mode, local: WatchList) -> Task {
        Task::Sync(SyncInput {
            before_import: None,
            mode,
            local,
            protected_progress: Vec::new(),
            favorite_edits: BTreeMap::new(),
        })
    }
    fn ani(progress: u32, status: &str, repeat: u32) -> Vec<Expected> {
        let row = json!({"status":status,"progress":progress,"repeat":repeat,
            "media":{"id":21,"idMal":121,"format":"TV","title":{"english":"Fixture"}}});
        vec![
            (
                "POST",
                "Viewer{id name}",
                json!({"Viewer":{"id":7,"name":"fixture"}}),
            ),
            (
                "POST",
                "MediaListCollection",
                json!({"MediaListCollection":{"lists":[{"entries":[row]}]}}),
            ),
        ]
    }
    fn fav(nodes: Value) -> Expected {
        (
            "POST",
            "favourites",
            json!({"Viewer":{"favourites":{"anime":{"pageInfo":{"hasNextPage":false},"nodes":nodes}}}}),
        )
    }

    // Exercise the real catalog, library and HTTP payload builder. Only
    // the provider's HTTP responses are replaced by local test data.
    fn edit_for(id: u64, tv: u32) -> &'static crate::edits::Edit {
        crate::edits::catalog(id)
            .iter()
            .find(|edit| edit.episodes.contains(&tv))
            .unwrap_or_else(|| panic!("Missing edit for series {id}, TV episode {tv}"))
    }
    fn finish_edit(e: &mut Entry, tv: u32) {
        let edit = edit_for(e.anime.id, tv);
        let duration = f64::from(edit.seconds);
        e.record_edit(edit, duration, duration, true);
    }
    pub(in crate::app) fn assert_edit_write(e: &Entry, previous: u32, expected: Option<u32>) {
        check_edit_sync(e, previous, previous, expected);
    }
    fn check_edit_sync(e: &Entry, previous: u32, online: u32, expected: Option<u32>) -> Pull {
        let id = e.anime.id;
        let mut lib = Library::default();
        lib.entries.insert(id, e.clone());
        let baseline = WatchList::from([(id, watch(previous, "CURRENT"))]);
        let mut calls = ani(online, "CURRENT", 0);
        calls[1].2["MediaListCollection"]["lists"][0]["entries"][0]["media"]["id"] = json!(id);
        if expected.is_some() {
            calls.push((
                "POST",
                "SaveMediaListEntry",
                json!({"SaveMediaListEntry":{"id":100}}),
            ));
        }
        calls.push(fav(json!([])));
        let (result, sent) = mock_run(
            ANI,
            protected(Some(baseline)),
            Task::Sync(SyncInput::for_library(&lib, Mode::Automatic)),
            calls,
        );
        let Outcome::Synced(pull) = result.unwrap().result else {
            panic!()
        };
        let writes: Vec<_> = sent
            .iter()
            .filter(|s| s.contains("SaveMediaListEntry"))
            .map(|s| serde_json::from_str::<Value>(s).unwrap()["variables"].clone())
            .collect();
        assert_eq!(
            writes,
            expected
                .into_iter()
                .map(|p| json!({"id":id,"progress":p}))
                .collect::<Vec<_>>()
        );
        pull
    }
    #[test]
    fn skipped_filler_only_syncs_with_completed_edited_material() {
        for (id, start, key, through) in [
            (21, 53, "reverse-mountain-01", 61),
            (21, 130, "jaya-01", 144),
            (269, 32, "cb-19", 34),
            (269, 49, "cb-28", 51),
            (269, 63, "cb-0", 109),
            (269, 127, "cb-46", 139),
            (269, 145, "cb-50", 150),
        ] {
            let mut e = entry(id, start, "CURRENT");
            let edit = crate::edits::catalog(id)
                .iter()
                .find(|row| row.id == key)
                .unwrap();
            let d = f64::from(edit.seconds);
            e.record_edit(edit, d - 1., d, false);
            assert_eq!(e.progress, start);
            check_edit_sync(&e, start, start, None);
            e.record_edit(edit, d, d, true);
            assert_eq!(e.progress, through, "{key}");
            check_edit_sync(&e, start, start, Some(through));
            e.record_edit(edit, d, d, true);
            check_edit_sync(&e, through, through, None);
        }
    }
    #[test]
    fn disputed_missing_or_split_tv_episodes_block_later_credit() {
        let mut e = entry(21, 50, "CURRENT");
        finish_edit(&mut e, 52);
        finish_edit(&mut e, 53);
        assert_eq!(e.required_tv_episode(), 51);
        check_edit_sync(&e, 50, 50, None);
        e.complete_episode(51);
        check_edit_sync(&e, 50, 50, Some(53));

        let mut e = entry(21, 1036, "CURRENT");
        finish_edit(&mut e, 1086);
        check_edit_sync(&e, 1036, 1036, None);

        let mut e = entry(21, 626, "CURRENT");
        finish_edit(&mut e, 626);
        assert_eq!(e.required_tv_episode(), 628);
        check_edit_sync(&e, 626, 626, None);
        finish_edit(&mut e, 629);
        check_edit_sync(&e, 626, 626, Some(630));

        let mut e = entry(269, 63, "CURRENT");
        finish_edit(&mut e, 110);
        assert_eq!(e.required_tv_episode(), 109);
        check_edit_sync(&e, 63, 63, None);
        finish_edit(&mut e, 109);
        check_edit_sync(&e, 63, 63, Some(111));
    }
    #[test]
    fn original_tv_and_partially_played_edits_do_not_bypass_filler() {
        let mut e = entry(269, 32, "CURRENT");
        e.record_episode(34, 1400., 1400., true);
        assert_eq!(e.progress, 32);
        assert_eq!(e.required_tv_episode(), 33);
        let edit = edit_for(269, 34);
        e.record_edit(edit, 5., f64::from(edit.seconds), false);
        e.record_episode(35, 1400., 1400., true);
        check_edit_sync(&e, 32, 32, None);
        finish_edit(&mut e, 34);
        check_edit_sync(&e, 32, 32, Some(35));
    }
    #[test]
    fn older_profiles_release_completed_edits_on_load_and_respect_corrections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.json");
        for (start, tv) in [(32, 34), (63, 109)] {
            let mut lib = Library::default();
            let mut e = entry(269, start, "CURRENT");
            finish_edit(&mut e, tv);
            e.progress = start;
            // Old CB 0 records had no pending TV episode.
            if tv == 34 {
                e.watched.insert(tv);
            }
            lib.entries.insert(269, e);
            lib.save(&path).unwrap();
            let mut loaded = Library::read(&path).unwrap();
            let e = loaded.entries.get_mut(&269).unwrap();
            assert_eq!(e.progress, tv);
            check_edit_sync(e, start, start, Some(tv));
            e.edit_progress(start);
            loaded.save(&path).unwrap();
            assert_eq!(Library::read(&path).unwrap().entries[&269].progress, start);
        }
    }
    #[test]
    fn edited_pair_sends_one_tv_total_only_after_completion() {
        for (id, start) in [(21, 67), (269, 1)] {
            let mut e = entry(id, start, "CURRENT");
            let edit = edit_for(id, start + 1);
            let duration = f64::from(edit.seconds);
            e.record_edit(edit, duration * 0.5, duration, false);
            check_edit_sync(&e, start, start, None);
            finish_edit(&mut e, start + 1);
            check_edit_sync(&e, start, start, Some(start + 2));
            finish_edit(&mut e, start + 1);
            check_edit_sync(&e, start + 2, start + 2, None);
        }
    }
    #[test]
    fn edited_split_in_either_order_waits_for_all_parts_across_restarts() {
        for (id, start, first, second, through) in [(21, 3, 4, 7, 5), (269, 11, 12, 14, 12)] {
            let mut e = entry(id, start, "CURRENT");
            finish_edit(&mut e, first);
            check_edit_sync(&e, start, start, Some(through));
            finish_edit(&mut e, second);
            check_edit_sync(&e, through, through, Some(second));
            assert!(!e.is_watched(295));

            let mut reversed = entry(id, start, "CURRENT");
            finish_edit(&mut reversed, second);
            check_edit_sync(&reversed, start, start, None);
            let saved = serde_json::to_vec(&reversed).unwrap();
            let mut restored: Entry = serde_json::from_slice(&saved).unwrap();
            finish_edit(&mut restored, first);
            check_edit_sync(&restored, start, start, Some(second));
        }
    }
    #[test]
    fn edited_bleach_does_not_finish_episode_190_from_a_clip() {
        let mut e = entry(269, 165, "CURRENT");
        finish_edit(&mut e, 167);
        check_edit_sync(&e, 165, 165, Some(167));
        assert!(!(168..=190).any(|n| e.is_watched(n)));
    }
    #[test]
    fn edited_gap_can_close_on_anilist_before_the_next_local_play() {
        let mut e = entry(21, 44, "CURRENT");
        finish_edit(&mut e, 46);
        assert!(e.is_watched(46) && e.is_watched(47) && !e.is_watched(45));
        check_edit_sync(&e, 44, 44, None);
        let pull = check_edit_sync(&e, 44, 45, None);
        let mut lib = Library::default();
        lib.entries.insert(21, e);
        assert!(import(
            &mut lib,
            pull.plan.downloads.into_iter().next().unwrap()
        ));
        check_edit_sync(&lib.entries[&21], 45, 45, Some(47));
    }
    #[test]
    fn edited_counts_never_automatically_replace_a_higher_total() {
        let mut e = entry(21, 67, "CURRENT");
        finish_edit(&mut e, 68);
        assert!(e.edit_progress_protected());
        for base in [67, 120] {
            let pull = check_edit_sync(&e, base, 120, None);
            assert_eq!(pull.plan.downloads[0].progress, 120);
        }
        check_edit_sync(&e, 67, 68, Some(69));
        let pull = check_edit_sync(&e, 69, 65, None);
        assert_eq!(pull.plan.conflicts[0].progress, 65);
        assert!(pull.plan.downloads.is_empty());
        e.edit_progress(5);
        assert!(!e.edit_progress_protected());
        check_edit_sync(&e, 69, 69, Some(5));
    }
    #[test]
    fn edited_catalogs_only_send_contiguous_progress_in_either_order_and_on_replay() {
        for id in [21, 269] {
            let mut cuts: Vec<_> = crate::edits::catalog(id).iter().collect();
            assert!(!cuts.is_empty());
            for _ in 0..2 {
                // Independently calculate the last required viewing step for
                // every episode. Bridge only the independently reviewed gaps.
                let mut ready = BTreeMap::new();
                for (step, edit) in cuts.iter().enumerate() {
                    for &n in &edit.episodes {
                        ready.insert(n, step);
                    }
                }
                if id == 269 {
                    for (from, to) in [(33, 33), (50, 50), (64, 108), (128, 137), (147, 149)] {
                        for n in from..=to {
                            assert!(ready.insert(n, ready[&(to + 1)]).is_none());
                        }
                    }
                }
                let mut lib = Library::default();
                lib.entries.insert(id, entry(id, 0, "CURRENT"));
                let mut online = BTreeMap::new();
                let mut baseline = WatchList::new();
                let mut expected = 0;
                for (step, edit) in cuts.iter().chain(&cuts).enumerate() {
                    let previous = expected;
                    while ready.get(&(expected + 1)).is_some_and(|&last| last <= step) {
                        expected += 1;
                    }
                    let e = lib.entries.get_mut(&id).unwrap();
                    let seconds = f64::from(edit.seconds);
                    e.record_edit(edit, seconds, seconds, true);
                    for &n in &edit.episodes {
                        assert_eq!(e.is_watched(n), ready[&n] <= step, "{} TV {n}", edit.id);
                    }
                    assert_eq!(e.progress, expected, "{}", edit.id);
                    let input = SyncInput::for_library(&lib, Mode::Automatic);
                    let plan = plan_sync(&input, &online, &mut baseline, false);
                    assert!(plan.downloads.is_empty() && plan.conflicts.is_empty());
                    assert_eq!(plan.uploads.len(), usize::from(expected > previous));
                    for change in plan.uploads {
                        let row = change.here.unwrap();
                        assert_eq!((row.anime.id, row.progress), (id, expected));
                        baseline.insert(id, Watch::from_entry(&row));
                        online.insert(id, row);
                    }
                }
                // One Piece 51 is disputed. Bleach 190 has only a short clip.
                assert_eq!(expected, if id == 21 { 50 } else { 167 });
                cuts.reverse();
            }
        }
    }
    #[test]
    fn public_names_and_other_profiles_do_not_schedule_sync() {
        let dir = tempfile::tempdir().unwrap();
        protected(None)
            .save(&account_file(dir.path(), 2, ANI))
            .unwrap();
        let mut lib = Library::default();
        lib.public_user = "public-fixture".into();
        lib.entries.insert(21, entry(21, 2, "CURRENT"));
        let mut accounts = Accounts::default();
        accounts.load(dir.path(), 1);
        accounts.favorite_changed(21, true, false);
        accounts.observe(snapshot(&lib), Instant::now());
        assert!(accounts.users.is_empty() && accounts.favorite_edits.is_empty());
    }

    #[test]
    fn favorite_click_checks_user_and_does_not_send_unrelated_watch_changes() {
        let task = || Task::Favorites(BTreeMap::from([(21, true)]));
        let bad = vec![(
            "POST",
            "Viewer{id name}",
            json!({"Viewer":{"id":77,"name":"other"}}),
        )];
        let (result, sent) = mock_run(ANI, protected(None), task(), bad);
        assert_eq!(sent.len(), 1);
        assert!(matches!(result,Err(e) if e.contains("account changed")));
        let replies = vec![
            (
                "POST",
                "Viewer{id name}",
                json!({"Viewer":{"id":7,"name":"fixture"}}),
            ),
            (
                "POST",
                "isFavourite",
                json!({"Media":{"isFavourite":false}}),
            ),
            (
                "POST",
                "ToggleFavourite",
                json!({"ToggleFavourite":{"anime":{"nodes":[{"id":21}]}}}),
            ),
        ];
        let baseline = WatchList::from([(87, watch(7, "CURRENT"))]);
        let (result, sent) = mock_run(ANI, protected(Some(baseline.clone())), task(), replies);
        let result = result.unwrap();
        assert_eq!(sent.len(), 3);
        assert_eq!(result.auth.baseline, Some(baseline));
        assert!(result.auth.favorites.contains(&21));
    }

    #[test]
    fn restored_entries_are_not_queued_as_new_local_edits() {
        let mut before = WatchList::from([
            (1, watch(1, "CURRENT")),
            (2, watch(1, "CURRENT")),
            (3, watch(1, "CURRENT")),
        ]);
        let local = WatchList::from([
            (1, watch(3, "CURRENT")),
            (2, watch(5, "CURRENT")),
            (3, watch(8, "CURRENT")),
        ]);
        let mut input = SyncInput {
            mode: Mode::Startup,
            local,
            protected_progress: Vec::new(),
            before_import: Some(Arc::new(HashSet::from([1]))),
            favorite_edits: BTreeMap::new(),
        };
        let remote = BTreeMap::from([(3, entry(3, 1, "CURRENT"))]);
        let first = plan_sync(&input, &remote, &mut before, false);
        assert!(first.uploads.is_empty() && first.downloads.is_empty());
        assert_eq!(first.conflicts[0].anime.id, 3);
        input.mode = Mode::Automatic;
        input.before_import = None;
        let next = plan_sync(&input, &remote, &mut before, false);
        // Only the prior local edit is eligible. Restored entries stay local.
        assert_eq!(
            next.uploads.iter().map(Change::id).collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(next.conflicts[0].anime.id, 3);
    }

    #[test]
    fn watch_edits_cancel_queued_writes_while_position_saves_do_not() {
        let mut accounts = Accounts::default();
        let mut lib = Library::default();
        lib.entries.insert(21, entry(21, 3, "CURRENT"));
        let cancel = Cancel::default();
        accounts.active = Some((ANI, cancel.clone()));
        accounts.observed = snapshot(&lib);
        accounts.watch_pending = true;
        lib.entries.get_mut(&21).unwrap().positions.insert(4, 67.);
        accounts.observe(snapshot(&lib), Instant::now());
        assert!(active(&cancel).is_ok());
        lib.entries.get_mut(&21).unwrap().progress = 4;
        accounts.observe(snapshot(&lib), Instant::now());
        assert!(active(&cancel).is_err());
    }
    #[test]
    fn initial_connect_and_startup_are_read_only() {
        let here = WatchList::from([(21, watch(5, "CURRENT")), (28, watch(0, "PLANNING"))]);
        let (result, _) = mock_run(
            ANI,
            protected(None),
            sync(Mode::Refresh, here.clone()),
            ani(2, "PAUSED", 0),
        );
        let AccountsResult {
            auth,
            result: Outcome::Synced(pull),
        } = result.unwrap()
        else {
            panic!()
        };
        assert_eq!(pull.plan.downloads[0].progress, 2);
        assert!(pull.plan.uploads.is_empty());
        let baseline = auth.baseline.as_ref().unwrap();
        assert_eq!(baseline[&21], watch(2, "PAUSED"));
        assert_eq!(baseline[&28], here[&28]);
        let (result, _) = mock_run(ANI, auth, sync(Mode::Startup, here), ani(2, "PAUSED", 0));
        let Outcome::Synced(pull) = result.unwrap().result else {
            panic!()
        };
        assert!(pull.plan.downloads.is_empty() && pull.plan.uploads.is_empty());
    }
    fn handoff(dir: &Path, records: Value) {
        fs::write(
            dir.join("pending-signins.bin"),
            protect(&serde_json::to_vec(&records).unwrap(), true).unwrap(),
        )
        .unwrap();
    }

    fn previous(id: &str, key: &str, user: &str, bytes: &[u8], session: &str) -> Value {
        use sha2::{Digest, Sha256};
        let hash: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        json!({"id":id,"user":user,"key":key,"hash":hash,"session":session})
    }

    #[test]
    fn restored_accounts_must_match_before_fetching_a_list() {
        for (provider, check) in [
            (
                ANI,
                (
                    "POST",
                    "Viewer{id name}",
                    json!({"Viewer":{"id":77,"name":"other"}}),
                ),
            ),
            (MAL, ("GET", "/users/@me", json!({"name":"other"}))),
        ] {
            let task = sync(Mode::Startup, WatchList::from([(21, watch(7, "CURRENT"))]));
            let (result, sent) = mock_run(provider, protected(None), task, vec![check]);
            assert!(matches!(result, Err(e) if e.contains("account changed")));
            assert_eq!(sent.len(), 1);
        }
    }

    #[test]
    fn old_sessions_follow_profile_ids_and_renew_without_a_new_login() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path();
        let old = parent.join("old");
        let root = parent.join("Desktop");
        let one = "a100000000000000";
        let two = "b200000000000000";
        let expired = json!({
            "access_token":"previous-access-token-fixture",
            "refresh_token":"previous-refresh-token-fixture",
            "expires_at":1612345678999u64
        })
        .to_string();
        for id in [one, two] {
            let folder = old.join("profiles").join(id);
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("profile.json"),
                json!({
                    "anilist":{"connected":true,"user":"fixture"},
                    "mal":{"connected":true,"user":"fixture"},
                    "settings":{"privateSession":true}
                })
                .to_string(),
            )
            .unwrap();
            fs::write(folder.join("anilist-token.bin"), id).unwrap();
            fs::write(folder.join("mal-token.bin"), id).unwrap();
        }
        fs::write(
            old.join("state.json"),
            json!({"profiles":{"active":one,"list":[
                {"id":two,"name":"Other"},{"id":one,"name":"Active"}
            ]}})
            .to_string(),
        )
        .unwrap();
        handoff(
            parent,
            json!([
                previous(
                    one,
                    "anilist",
                    "fixture",
                    one.as_bytes(),
                    "fixture-secret-sample"
                ),
                previous(one, "mal", "fixture", one.as_bytes(), &expired),
                previous(
                    two,
                    "anilist",
                    "fixture",
                    two.as_bytes(),
                    "different-session-fixture"
                ),
                previous(two, "mal", "fixture", two.as_bytes(), "invalid")
            ]),
        );
        crate::migration::first_launch(&old, &root).unwrap();
        let index = Profiles::read(&root).unwrap();
        assert_eq!(index.active, 1);
        assert_eq!(index.reconnect.len(), 1);
        assert_eq!(
            index.reconnect[&0],
            BTreeMap::from([(MAL.into(), "fixture".into())])
        );
        assert!(!parent.join("pending-signins.bin").exists());
        let mut accounts = Accounts::default();
        accounts.load(&root, 1);
        assert_eq!(accounts.users.len(), 2);
        let path = account_file(&root, 1, ANI);
        let other = account_file(&root, 0, ANI);
        let mal = account_file(&root, 1, MAL);
        assert!(Credentials::read(&other).unwrap().token == "different-session-fixture");
        let a = Credentials::read(&path).unwrap();
        assert!(a.token == "fixture-secret-sample" && a.baseline.is_none());
        assert_eq!(a.synced, 0);
        assert_eq!(Credentials::read(&mal).unwrap().expires, 1612345678);
        for file in fs::read_dir(&root).unwrap() {
            let data = fs::read(file.unwrap().path()).unwrap();
            for secret in [
                "fixture-secret-sample",
                "previous-access-token-fixture",
                "previous-refresh-token-fixture",
            ] {
                assert!(!data.windows(secret.len()).any(|s| s == secret.as_bytes()));
            }
        }
        // Use the migrated files for the first sync. No real HTTP calls are possible in tests.
        REPLIES.with(|v| *v.borrow_mut() = ani(2, "CURRENT", 0).into());
        let task = sync(Mode::Startup, WatchList::from([(21, watch(7, "CURRENT"))]));
        let result = perform(task, ANI, path.clone(), None, Cancel::default()).unwrap();
        let Outcome::Synced(pull) = result.result else {
            panic!()
        };
        assert!(pull.plan.uploads.is_empty() && pull.plan.downloads.is_empty());
        assert_eq!(pull.plan.conflicts.len(), 1);
        let calls = vec![
            (
                "POST",
                "refresh_token=previous-refresh-token-fixture",
                json!({
                    "access_token":"fixture-secret-sample","refresh_token":"new-refresh-token-fixture","expires_in":3600
                }),
            ),
            ("GET", "/users/@me", json!({"name":"fixture"})),
            ("GET", "/animelist?", json!({"data":[]})),
        ];
        REPLIES.with(|v| *v.borrow_mut() = calls.into());
        perform(
            sync(Mode::Startup, WatchList::new()),
            MAL,
            mal.clone(),
            None,
            Cancel::default(),
        )
        .unwrap();
        REPLIES.with(|v| assert!(v.borrow().is_empty()));
        SENT.with(|v| v.borrow_mut().clear());
        let renewed = Credentials::read(&mal).unwrap();
        assert!(renewed.refresh == "new-refresh-token-fixture" && renewed.expires > now());
        fs::remove_file(&path).unwrap();
        crate::migration::first_launch(&old, &root).unwrap();
        assert!(!path.exists());
        assert!(Credentials::read(&mal).unwrap().refresh == "new-refresh-token-fixture");
    }

    #[test]
    fn old_signins_require_matching_files_names_and_connection_state() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path();
        let root = parent.join("Desktop");
        let old = parent.join("old");
        fs::create_dir(&old).unwrap();
        fs::write(old.join("anilist-token.bin"), b"original").unwrap();
        fs::write(old.join("mal-token.bin"), b"original").unwrap();
        let records = json!([
            previous(
                "",
                "anilist",
                "fixture",
                b"original",
                "fixture-secret-sample"
            ),
            previous(
                "",
                "mal",
                "fixture",
                b"original",
                &json!({"access_token":"fixture-secret-sample",
                "refresh_token":"fixture-refresh","expires_at":(now()+600)*1000})
                .to_string()
            )
        ]);
        handoff(parent, records.clone());
        fs::write(old.join("state.json"), "bad JSON").unwrap();
        assert!(crate::migration::first_launch(&old, &root).is_err());
        assert!(!root.exists() && parent.join("pending-signins.bin").exists());
        fs::write(
            old.join("state.json"),
            json!({
                "anilist":{"user":"fixture","connected":true},
                "mal":{"user":"fixture","connected":false}
            })
            .to_string(),
        )
        .unwrap();
        crate::migration::first_launch(&old, &root).unwrap();
        let index = Profiles::read(&root).unwrap();
        assert_eq!(index.names[&0], "fixture");
        assert!(index.reconnect.is_empty());
        assert!(account_file(&root, 0, ANI).exists() && !account_file(&root, 0, MAL).exists());

        handoff(parent, records);
        fs::write(old.join("anilist-token.bin"), b"new credential").unwrap();
        fs::write(
            old.join("state.json"),
            json!({
                "anilist":{"user":"fixture","connected":true},
                "mal":{"user":"new account","connected":true}
            })
            .to_string(),
        )
        .unwrap();
        for target in ["stale", "damaged"] {
            if target == "damaged" {
                fs::write(parent.join("pending-signins.bin"), b"unreadable").unwrap();
            }
            let alt = parent.join(target);
            crate::migration::first_launch(&old, &alt).unwrap();
            assert_eq!(Profiles::read(&alt).unwrap().reconnect[&0].len(), 2);
            assert!(!account_file(&alt, 0, ANI).exists() && !account_file(&alt, 0, MAL).exists());
        }
    }

    #[test]
    fn old_sign_in_without_baseline_never_starts_with_an_upload() {
        let task = sync(
            Mode::Automatic,
            WatchList::from([(21, watch(9, "CURRENT")), (77, watch(0, "PLANNING"))]),
        );
        let (result, _) = mock_run(ANI, protected(None), task, ani(4, "CURRENT", 0));
        let Outcome::Synced(pull) = result.unwrap().result else {
            panic!()
        };
        assert!(pull.plan.uploads.is_empty() && pull.plan.downloads.is_empty());
        assert_eq!(pull.plan.conflicts.len(), 1);
    }
    #[test]
    fn automatic_sync_transfers_only_uncontested_fields() {
        let before = WatchList::from([(21, watch(3, "CURRENT"))]);
        let mut local = watch(3, "PAUSED");
        local.repeat = 2;
        let mut calls = ani(4, "CURRENT", 1);
        calls.push((
            "POST",
            "SaveMediaListEntry",
            json!({"SaveMediaListEntry":{"id":100}}),
        ));
        calls.push(fav(json!([])));
        let (result, payloads) = mock_run(
            ANI,
            protected(Some(before)),
            sync(Mode::Automatic, WatchList::from([(21, local)])),
            calls,
        );
        let AccountsResult {
            auth,
            result: Outcome::Synced(pull),
        } = result.unwrap()
        else {
            panic!()
        };
        let write: Value = serde_json::from_str(&payloads[2]).unwrap();
        assert_eq!(write["variables"], json!({"id":21,"status":"PAUSED"}));
        assert!(write["query"].as_str().unwrap().contains("status:$status"));
        let downloaded = &pull.plan.downloads[0];
        assert_eq!((downloaded.progress, downloaded.repeat), (4, 2));
        assert_eq!(downloaded.status, "PAUSED");
        assert_eq!(pull.plan.conflicts[0].repeat, 1);
        assert_eq!(auth.baseline.unwrap()[&21], watch(4, "PAUSED"));
    }
    #[test]
    fn automatic_mal_updates_use_correct_id_without_overwriting_remote_status() {
        let before = WatchList::from([(21, watch(2, "CURRENT"))]);
        let local = WatchList::from([(21, watch(4, "CURRENT")), (31, watch(1, "CURRENT"))]);
        let calls = vec![
            ("GET", "/users/@me", json!({"name":"fixture"})),
            (
                "GET",
                "/animelist?",
                json!({"data":[{"node":{"id":121},"list_status":{"status":"on_hold","num_episodes_watched":2}}]}),
            ),
            (
                "POST",
                "idMal_in",
                json!({"Page":{"media":[{"id":21,"idMal":121,"format":"TV"}]}}),
            ),
            (
                "POST",
                "id_in",
                json!({"Page":{"media":[{"id":31,"idMal":null}]}}),
            ),
            (
                "PATCH",
                "/anime/121/my_list_status",
                json!({"status":"on_hold"}),
            ),
        ];
        let (result, sent) = mock_run(
            MAL,
            protected(Some(before)),
            sync(Mode::Automatic, local),
            calls,
        );
        let AccountsResult {
            auth,
            result: Outcome::Synced(pull),
        } = result.unwrap()
        else {
            panic!()
        };
        assert_eq!(sent.last().unwrap(), "num_watched_episodes=4");
        assert_eq!(pull.plan.downloads[0].status, "PAUSED");
        assert_eq!(pull.plan.skipped, 1);
        let baseline = auth.baseline.unwrap();
        assert_eq!(baseline[&21], watch(4, "PAUSED"));
        assert!(!baseline.contains_key(&31));
    }
    #[test]
    fn deleted_remote_titles_stay_local_until_an_edit() {
        let mut before = WatchList::from([(21, watch(2, "CURRENT"))]);
        let mut input = SyncInput {
            before_import: None,
            mode: Mode::Automatic,
            local: before.clone(),
            protected_progress: Vec::new(),
            favorite_edits: BTreeMap::new(),
        };
        let remote = BTreeMap::new();
        let plan = plan_sync(&input, &remote, &mut before, false);
        assert!(plan.uploads.is_empty() && plan.downloads.is_empty());
        input.local.get_mut(&21).unwrap().progress = 3;
        let plan = plan_sync(&input, &remote, &mut before, false);
        assert_eq!(plan.uploads.len(), 1);
        assert_eq!(plan.uploads[0].id(), 21);
    }
    #[test]
    fn favorite_sync_requires_explicit_clicks_and_checks_before_toggle() {
        let mut calls = ani(2, "CURRENT", 0);
        calls.extend([
            (
                "POST",
                "isFavourite",
                json!({"Media":{"isFavourite":false}}),
            ),
            (
                "POST",
                "ToggleFavourite",
                json!({"ToggleFavourite":{"anime":{"nodes":[{"id":21}]}}}),
            ),
            (
                "POST",
                "isFavourite",
                json!({"Media":{"isFavourite":false}}),
            ),
            fav(
                json!([{"id":21,"format":"TV"},{"id":22,"format":"TV"},{"id":23,"format":"MUSIC"}]),
            ),
        ]);
        let local = WatchList::from([(21, watch(2, "CURRENT"))]);
        let task = Task::Sync(SyncInput {
            before_import: None,
            mode: Mode::Automatic,
            local: local.clone(),
            protected_progress: Vec::new(),
            favorite_edits: BTreeMap::from([(21, true), (32, false)]),
        });
        let mut auth = protected(Some(local));
        auth.favorites.insert(32);
        let (result, _) = mock_run(ANI, auth, task, calls);
        let Outcome::Synced(pull) = result.unwrap().result else {
            panic!()
        };
        let mut lib = Library::default();
        for id in [32, 40] {
            let mut e = entry(id, 1, "CURRENT");
            e.favorite = true;
            lib.entries.insert(id, e);
        }
        // A new click while the sync was running wins over its old response.
        apply_favorites(
            &mut lib,
            pull.favorites.unwrap(),
            &BTreeMap::from([(21, false)]),
        );
        assert!(!lib.entries.contains_key(&21));
        assert!(lib.entries[&22].favorite && !lib.entries.contains_key(&23));
        assert!(!lib.entries[&32].favorite && lib.entries[&40].favorite);
    }
    #[test]
    fn provider_timing_ignores_position_only_changes_and_coalesces_edits() {
        let mut lib = Library::default();
        lib.entries.insert(21, entry(21, 3, "CURRENT"));
        lib.entries.insert(22, entry(22, 0, "CURRENT"));
        let initial = snapshot(&lib);
        assert_eq!(initial.len(), 1);
        let mut accounts = Accounts::default();
        let at = Instant::now();
        accounts
            .users
            .insert(ANI, Connected::loaded("fixture".into(), 0, at));
        accounts.observe(initial, at);
        assert_eq!(accounts.users[ANI].due, at + OPEN_WAIT);
        accounts.users.get_mut(ANI).unwrap().completed(at, 1);
        lib.entries.get_mut(&21).unwrap().positions.insert(4, 30.);
        accounts.observe(snapshot(&lib), at);
        accounts.favorite_changed(21, true, true);
        assert_eq!(accounts.users[ANI].due, at + PERIOD);
        assert!(accounts.favorite_edits.is_empty());
        for n in 4..7 {
            lib.entries.get_mut(&21).unwrap().progress = n;
            accounts.observe(snapshot(&lib), at + Duration::from_secs((n - 4).into()));
        }
        assert_eq!(accounts.users[ANI].due, at + EDIT_WAIT);
        accounts
            .users
            .get_mut(ANI)
            .unwrap()
            .failed(at, "offline".into());
        accounts.favorite_changed(21, true, false);
        assert_eq!(accounts.users[ANI].due, at + RETRY_WAIT);
        accounts.library_imported();
        assert!(accounts.users[ANI].startup);
    }
    #[test]
    fn mixed_review_sends_only_the_selected_field_and_rechecks_remote() {
        let mut review = Review {
            provider: ANI,
            source: None,
            choices: BTreeMap::new(),
            changes: vec![Change {
                here: Some(entry(21, 6, "CURRENT")),
                there: Some(entry(21, 4, "PAUSED")),
                choice: Choice::Download,
            }],
        };
        assert!(resolved_values(&review).is_none());
        review
            .choices
            .insert(21, [Choice::Download, Choice::Upload, Choice::Keep]);
        let selected = resolved_values(&review).unwrap();
        assert_eq!(selected[&21], watch(6, "PAUSED"));
        let mut calls = ani(4, "PAUSED", 0);
        calls.push((
            "POST",
            "SaveMediaListEntry",
            json!({"SaveMediaListEntry":{"id":21}}),
        ));
        let (result, sent) = mock_run(
            ANI,
            protected(None),
            Task::Apply(review.changes, Some(selected)),
            calls,
        );
        let AccountsResult {
            auth,
            result:
                Outcome::Applied {
                    downloads,
                    sent: count,
                    ..
                },
        } = result.unwrap()
        else {
            panic!()
        };
        let mutation: Value = serde_json::from_str(&sent[2]).unwrap();
        assert_eq!(mutation["variables"], json!({"id":21,"progress":6}));
        assert_eq!(count, 1);
        assert_eq!(downloads[0].there.as_ref().unwrap().status, "PAUSED");
        assert_eq!(auth.baseline.unwrap()[&21], watch(6, "PAUSED"));
        let task = Task::Apply(downloads, Some(WatchList::new()));
        let (result, _) = mock_run(ANI, protected(None), task, ani(9, "CURRENT", 0));
        assert!(matches!(result,Err(message) if message.contains("online list changed")));
    }
    #[test]
    fn callback_requires_matching_state_host_and_path() {
        let valid = "GET /callback?state=test&code=b%2B HTTP/1.1\r\nHost: 127.0.0.1:43188\r\n\r\n";
        let parse = |s: &str| parse_callback(s.as_bytes(), "test", true);
        assert!(matches!(parse(valid),Some(Reply::Accepted(s)) if s=="b+"));
        for invalid in [
            valid.replace("43188", "43187"),
            valid.replace("/callback", "/callback/other"),
            valid.replace("GET", "POST"),
            valid.replace("state=test", "state=no"),
            valid.replace("state=test", "state=test&state=test"),
            valid.replace("Host:", "HOST: 127.0.0.1:43188\r\nHost:"),
            valid.replace("Host:", "Transfer-Encoding: chunked\r\nHost:"),
            valid.replace("&code=b%2B", "&code=%0a"),
        ] {
            assert!(parse(&invalid).is_none());
        }
        assert!(matches!(
            parse(&valid.replace("code=b%2B", "error=access_denied")),
            Some(Reply::Cancelled)
        ));
    }

    #[test]
    fn fragment_post_is_same_origin_bounded_and_checked() {
        let parse = |s: &str| parse_callback(s.as_bytes(), "test", false);
        let body = "access_token=01234567890123456789&state=test";
        let n = body.len();
        let valid = format!(
            "POST /token HTTP/1.1\r\nHost: 127.0.0.1:43187\r\nOrigin: http://127.0.0.1:43187\r\nContent-Length: {n}\r\n\r\n{body}"
        );
        assert!(matches!(parse(&valid),Some(Reply::Accepted(s)) if s=="01234567890123456789"));
        assert!(matches!(
            parse("GET /callback HTTP/1.1\r\nHost: 127.0.0.1:43187\r\n\r\n"),
            Some(Reply::Fragment)
        ));
        for invalid in [
            valid.replace("Origin: http://127.0.0.1", "Origin: http://other.test"),
            valid.replace(&format!("Length: {n}"), "Length: 8193"),
            valid.replace("test", "fake"),
            valid.replace("01234", "45\"67"),
            valid.replace("/token", "/callback"),
            valid[..valid.len() - 1].to_string(),
        ] {
            assert!(parse(&invalid).is_none());
        }
    }
    #[test]
    fn errors_do_not_echo_service_payloads() {
        for status in [400, 401, 403, 429, 500, 200] {
            let body = format!(
                "{{\"errors\":[{{\"message\":\"fixture-secret\"}}],\"data\":{{}}}}\n{status}"
            );
            let err = parse_response(body.as_bytes(), GRAPH).unwrap_err();
            assert!(!err.contains("fixture-secret"));
        }
        assert_eq!(
            parse_response(b"{\"data\":{\"count\":2}}\n200", GRAPH).unwrap()["count"],
            2
        );
    }
    #[test]
    fn private_session_and_profile_switch_cancel_pending_work() {
        let mut accounts = Accounts::default();
        let cancel = Cancel::default();
        accounts.active = Some((ANI, cancel.clone()));
        accounts.review = Some(Review {
            provider: ANI,
            choices: BTreeMap::new(),
            source: None,
            changes: vec![],
        });
        accounts.cancel_if_private(false);
        assert!(active(&cancel).is_ok());
        accounts.cancel_if_private(true);
        assert!(active(&cancel).is_err() && accounts.review.is_none());
        let other = Cancel::default();
        accounts.active = Some((MAL, other.clone()));
        drop(accounts);
        assert!(active(&other).is_err());
    }
    #[test]
    fn long_account_reviews_keep_actions_visible_without_starting_sync() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::initial(
            dir.path().to_owned(),
            File::create(dir.path().join("test.lock")).unwrap(),
            Library::default(),
            crate::library::Profiles::read(dir.path()).unwrap(),
            0,
        );
        app.dialog = Some(Dialog::Settings);
        app.tab = "Account";
        for (source, button) in [(None, "Apply sync"), (Some(MAL), "Apply changes")] {
            let ctx = Context::default();
            chrome::fonts(&ctx);
            app.accounts.review = Some(Review {
                provider: ANI,
                source,
                changes: (1..=80)
                    .map(|id| Change {
                        here: Some(entry(id, 1, "CURRENT")),
                        there: Some(entry(id, 3, "COMPLETED")),
                        choice: Choice::Keep,
                    })
                    .collect(),
                choices: BTreeMap::new(),
            });
            for height in [900., 620.] {
                let mut out = egui::FullOutput::default();
                for _ in 0..5 {
                    out = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1080., height),
                            )),
                            ..Default::default()
                        },
                        |ctx| app.show_dialog(ctx, Dialog::Settings),
                    );
                }
                for label in [button, "Cancel"] {
                    assert!(out.shapes.iter().any(|s|matches!(&s.shape,
                        egui::Shape::Text(t) if t.galley.text()==label && s.clip_rect.contains(t.pos+t.galley.size()*0.5)
                    )), "Clipped {label} at {height}");
                }
            }
            assert!(app.accounts.review.is_some() && !app.accounts.busy);
            assert!(app.lib.entries.is_empty());
        }
    }

    #[test]
    fn profile_editor_preserves_active_library_and_protects_existing_ids() {
        use crate::library::Profiles;
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let mut app = App::initial(
            root.to_owned(),
            File::create(root.join("test.lock")).unwrap(),
            Library::default(),
            Profiles::read(root).unwrap(),
            0,
        );
        let orphan = account_file(root, 1, ANI);
        fs::write(&orphan, b"unrelated fixture").unwrap();
        app.start_profile_edit(ProfileEdit::Create);
        for bad in ["", "default", "Room\0name", &"x".repeat(41)] {
            app.profile_name = Some(bad.to_owned());
            assert!(app.submit_profile(None).is_err());
        }
        let file = root.join("import.json");
        fs::write(&file,br#"{"version":2,"profile":{"name":"Default"},"entries":[{"mediaId":21,"title":"Example","status":"CURRENT","count":1}]}"#).unwrap();
        app.start_profile_edit(ProfileEdit::FromFile);
        app.submit_profile(Some(&file)).unwrap();
        assert_eq!(app.profiles.names[&2], "Default 2");
        assert_eq!(
            Library::read(&Profiles::path(root, 2)).unwrap().entries[&21].progress,
            1
        );
        app.start_profile_edit(ProfileEdit::Rename(2));
        app.profile_name = Some("  Weekend   movies ".into());
        app.submit_profile(None).unwrap();
        let profiles = Profiles::read(root).unwrap();
        assert_eq!(profiles.names[&2], "Weekend movies");
        assert_eq!(profiles.active, 0);
        assert_eq!(profiles.names[&0], "Default");
        assert!(app.lib.entries.is_empty());
        assert_eq!(fs::read(orphan).unwrap(), b"unrelated fixture");
        assert!(!Profiles::path(root, 1).exists());
        fs::write(&file, b"invalid backup").unwrap();
        app.start_profile_edit(ProfileEdit::FromFile);
        assert!(app.submit_profile(Some(&file)).is_err());
        assert_eq!(app.profiles.names.len(), 2);
        assert!(!Profiles::path(root, 3).exists());
    }

    #[test]
    fn profile_names_use_only_active_credentials() {
        let dir = tempfile::tempdir().unwrap();
        for (id, user) in [(0, "first"), (1, "second")] {
            let c = Credentials {
                user: user.to_string(),
                token: "fixture-secret-sample".into(),
                ..Default::default()
            };
            c.save(&account_file(dir.path(), id, ANI)).unwrap();
        }
        assert_eq!(
            Accounts::default().profile_label(dir.path(), 1),
            "Current profile · AniList: second"
        );
        assert_eq!(
            Accounts::default().profile_label(dir.path(), 2),
            "Current profile"
        );
        assert!(sync_time(now()).is_some());
        assert!(sync_time(u64::MAX).is_none());
    }

    fn entry(id: u64, progress: u32, status: &str) -> Entry {
        Entry {
            anime: Anime {
                id,
                mal: id + 100,
                ..Default::default()
            },
            status: status.into(),
            progress,
            ..Default::default()
        }
    }
    #[test]
    fn stale_local_ids_cannot_redirect_uploads() {
        let mut local = entry(21, 4, "CURRENT");
        local.anime.mal = 9000;
        let target = entry(21, 2, "CURRENT");
        let remote = BTreeMap::from([(21, target.clone())]);
        let mut changes = vec![Change {
            choice: Choice::Upload,
            here: Some(local),
            there: Some(target),
        }];
        let cancel = Cancel::default();
        let known = HashSet::from([121]);
        verify_destinations(&mut changes, &remote, &known, &cancel, false).unwrap();
        assert_eq!(changes[0].here.as_ref().unwrap().anime.mal, 121);
        changes[0].there = None;
        assert!(verify_destinations(&mut changes, &remote, &known, &cancel, false).is_err());
    }
    #[test]
    fn stale_reviews_are_rejected_on_both_sides() {
        let mut lib = Library::default();
        lib.entries.insert(1, entry(1, 7, "CURRENT"));
        let mut remote = BTreeMap::from([(1, entry(1, 8, "CURRENT"))]);
        let mut changes = vec![Change {
            here: lib.entries.get(&1).cloned(),
            there: remote.get(&1).cloned(),
            choice: Choice::Keep,
        }];
        assert!(changes[0].choice == Choice::Keep);
        changes[0].choice = Choice::Download;
        assert!(current(&changes, &lib.entries, true) && current(&changes, &remote, false));
        lib.entries.get_mut(&1).unwrap().progress += 1;
        remote.remove(&1);
        assert!(!current(&changes, &lib.entries, true) && !current(&changes, &remote, false));
    }
    #[test]
    fn remote_rewatch_archives_playback_only_once() {
        let mut lib = Library::default();
        let mut local = entry(7, 9, "COMPLETED");
        local.positions.insert(8, 108.);
        lib.entries.insert(7, local);
        import(&mut lib, entry(7, 1, "REPEATING"));
        import(&mut lib, entry(7, 2, "REPEATING"));
        let e = &lib.entries[&7];
        assert_eq!(e.history.len(), 1);
        assert_eq!(e.history[0].episodes[&8].position, 108.);
        assert!(e.positions.is_empty());
        assert_eq!(e.episode, 3);
    }
    #[test]
    fn provider_repeat_counts_are_compared_and_preserved() {
        let mut local = entry(1, 5, "COMPLETED");
        local.repeat = 2;
        let mut external = entry(1, 5, "COMPLETED");
        external.repeat = 1;
        assert!(merge_changes(vec![external.clone()], vec![local.clone()], MAL).is_empty());
        let changes = merge_changes(vec![local.clone()], vec![external.clone()], MAL);
        assert_eq!(changes[0].here.as_ref().unwrap().repeat, 2);
        let mut lib = Library::default();
        lib.entries.insert(1, external);
        assert_ne!(snapshot(&lib)[&1], Watch::from_entry(&local));
        import(&mut lib, local);
        assert_eq!(lib.entries[&1].repeat, 2);
        assert!(repeat_count(&json!(-1)).is_err());
    }
    #[test]
    fn provider_import_preserves_completed_and_rewatch_progress() {
        let source = vec![
            entry(1, 5, "CURRENT"),
            entry(2, 8, "CURRENT"),
            entry(3, 5, "CURRENT"),
            entry(4, 1, "CURRENT"),
            entry(5, 6, "COMPLETED"),
        ];
        let target = vec![
            entry(1, 5, "COMPLETED"),
            entry(2, 5, "REPEATING"),
            entry(3, 6, "CURRENT"),
            entry(5, 6, "CURRENT"),
        ];
        let changes = merge_changes(source, target, MAL);
        assert_eq!(
            changes.iter().map(Change::id).collect::<Vec<_>>(),
            vec![4, 5]
        );
        assert!(changes.iter().all(|c| c.choice == Choice::Upload));
    }
    #[test]
    fn protected_sign_in_is_separate_from_exports() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("test.bin");
        let c = Credentials {
            token: "fixture-secret-sample".into(),
            ..Default::default()
        };
        c.save(&p).unwrap();
        assert!(
            !fs::read(&p)
                .unwrap()
                .windows(14)
                .any(|b| b == b"fixture-secret")
        );
        assert_eq!(Credentials::read(&p).unwrap().token, c.token);
        assert!(callback("state=no&code=b", "yes", true).is_none());
        assert!(
            matches!(callback("state=yes&code=b%2B","yes",true),Some(Reply::Accepted(s)) if s=="b+")
        );
    }
    #[test]
    fn sync_preserves_favorites_and_playback() {
        let mut lib = Library::default();
        let e = Entry {
            anime: Anime {
                id: 21,
                ..Default::default()
            },
            status: "CURRENT".into(),
            progress: 2,
            favorite: true,
            positions: BTreeMap::from([(3, 9.)]),
            ..Default::default()
        };
        lib.entries.insert(21, e.clone());
        let other = Entry {
            progress: 5,
            favorite: false,
            positions: BTreeMap::new(),
            ..e
        };
        assert_ne!(snapshot(&lib)[&21], Watch::from_entry(&other));
        import(&mut lib, other);
        assert_eq!(lib.entries[&21].progress, 5);
        assert!(lib.entries[&21].favorite && lib.entries[&21].positions[&3] == 9.);
    }
}
