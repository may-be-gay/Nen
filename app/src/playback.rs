use crate::{
    catalog::{Result, command, fetch, fetch_bytes, valid_hash},
    edits,
    library::is_video,
};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

// Keep the latest mouse position during a burst. Do not move it past a
// button, key, or playback command. This keeps the pipe responsive while seeking.
fn next_command(requests: &mpsc::Receiver<Value>, pending: &mut Option<Value>) -> Option<Value> {
    let mut command = pending.take().or_else(|| requests.recv().ok())?;
    let motion = |v: &Value| v[1] == "nen-pointer" && v[2] == "move";
    if motion(&command) {
        for next in requests.try_iter().take(128) {
            if !motion(&next) {
                *pending = Some(next);
                break;
            }
            command = next;
        }
    }
    Some(command)
}

#[test]
fn pointer_bursts_preserve_drag_boundaries() {
    let (tx, rx) = mpsc::channel();
    let mut pending = None;
    for (i, phase) in ["move", "move", "down", "move", "move", "up", "move"]
        .iter()
        .enumerate()
    {
        tx.send(json!(["script-message", "nen-pointer", phase, i]))
            .unwrap();
    }
    drop(tx);
    let events: Vec<_> = std::iter::from_fn(|| next_command(&rx, &mut pending))
        .map(|v| v[3].as_u64().unwrap())
        .collect();
    assert_eq!(events, [1, 2, 4, 5, 6]);
}

pub struct Process(pub Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[cfg(not(test))]
fn tool(name: &str) -> Result<std::path::PathBuf> {
    let path = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "Missing {name} beside Nen. Run the desktop build script."
        ))
    }
}
fn token() -> Result<String> {
    let mut buf = [0u8; 24];
    getrandom::fill(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}
pub(super) fn magnet(hash: &str) -> String {
    // A bare hash has no peer discovery path when DHT is off.
    format!("magnet:?xt=urn:btih:{hash}&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce")
}

// Drop in this order. Stop and reap the writer before removing its directory.
// A user-requested export holds the same worker until its copy finishes.
pub struct TorrentWorker {
    process: Process,
    _job: std::os::windows::io::OwnedHandle,
    _cache: tempfile::TempDir,
    reservation: std::sync::Arc<std::sync::Mutex<crate::stream_cache::Reservation>>,
    _network: crate::network::Access,
}

fn stream_job(child: &Child) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // Only Nen owns this handle. If Windows terminates Nen without running
    // destructors, the helper exits too and closes its delete-on-close files.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }
}

pub struct Torrent {
    pub worker: std::sync::Arc<TorrentWorker>,
    pub(crate) edit_index: Option<usize>,
    lengths: std::sync::Arc<std::sync::OnceLock<Vec<u64>>>,
    port: u16,
    password: String,
    pub hash: String,
    source: TorrentSource,
    pub download_id: Option<u64>,
}

#[derive(Clone)]
enum TorrentSource {
    Standard(String),
    Reviewed {
        mirror: Option<u64>,
        one_pace: bool,
        verified: std::sync::Arc<std::sync::OnceLock<Vec<u8>>>,
    },
}

fn checked_details(data: &[u8], hash: &str) -> Result<Value> {
    let mut result: Value = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    let details = result
        .get_mut("details")
        .ok_or("Missing torrent details.")?
        .take();
    if !details["info_hash"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(hash))
    {
        return Err("Unexpected torrent response".into());
    }
    Ok(details)
}

impl TorrentSource {
    fn request(&self, addr: &str, auth: &str, hash: &str) -> Result<Value> {
        let (mirror, one_pace, verified) = match self {
            Self::Standard(uri) => {
                let data = fetch(
                    addr,
                    None,
                    &[
                        "--noproxy",
                        "*",
                        "--user",
                        auth,
                        "--data-raw",
                        uri,
                        "--max-time",
                        "60",
                    ],
                )?;
                return checked_details(&data, hash);
            }
            Self::Reviewed {
                mirror,
                one_pace,
                verified,
            } => (mirror, *one_pace, verified),
        };

        // Reuse the metadata that passed the hash check for file selection.
        // Only the local service may need a moment to start.
        let send = |bytes: &[u8]| {
            let data = fetch_bytes(
                addr,
                Some(bytes),
                &[
                    "--noproxy",
                    "*",
                    "--user",
                    auth,
                    "--max-time",
                    "4",
                    "--retry-connrefused",
                    "--retry",
                    "1",
                    "--retry-max-time",
                    "2",
                ],
            )?;
            checked_details(&data, hash)
        };
        if let Some(bytes) = verified.get() {
            return send(bytes);
        }
        if !addr.ends_with("?list_only=true") {
            return Err("Check the release before selecting a file.".into());
        }
        let check = |url: &str| {
            let bytes = fetch(url, None, &["--max-time", "6", "--max-filesize", "2097152"])?;
            // rqbit also accepts URLs. Reject redirects, magnets and HTML.
            if !bytes.starts_with(b"d") || !bytes.ends_with(b"e") {
                return Err("Invalid torrent metadata.".to_string());
            }
            let details = send(&bytes)?;
            let _ = verified.set(bytes);
            Ok(details)
        };
        if let Some(n) = mirror {
            let result = check(&format!("https://nyaa.si/download/{n}.torrent"));
            if result.is_ok() || !one_pace {
                return result;
            }
        }
        if !one_pace {
            return Err("Missing torrent metadata for this edit.".into());
        }
        check(&format!("https://onepace.net/torrents/{hash}.torrent"))
    }
}

#[test]
fn release_metadata_must_match_the_pinned_hash() {
    let h = "bcdff039cd7c01f2ffb78799b4082d91de25b2fb";
    for bad in [
        json!(false),
        json!([]),
        json!({}),
        json!({"details":{"info_hash":"wrong"}}),
    ] {
        assert!(checked_details(&serde_json::to_vec(&bad).unwrap(), h).is_err());
    }
    let valid = json!({"details":{"info_hash":h.to_uppercase()}});
    assert!(checked_details(&serde_json::to_vec(&valid).unwrap(), h).is_ok());
}

// rqbit reports paths relative to the release. Sometimes only its root
// identifies the season or marks all of the videos as OVAs or specials.
// These names are for matching and display only. Keep the original indices.
pub(crate) fn video_files(details: &Value) -> Result<Vec<(usize, String)>> {
    let root = details["name"].as_str().unwrap_or_default().trim();
    Ok(details["files"]
        .as_array()
        .ok_or("Waiting for metadata")?
        .iter()
        .enumerate()
        .filter_map(|(i, file)| {
            let name = file["name"].as_str()?;
            if !is_video(Path::new(name)) {
                return None;
            }
            let path = if root.is_empty() || root.eq_ignore_ascii_case(name) {
                name.to_owned()
            } else {
                format!("{root}/{name}")
            };
            Some((i, path))
        })
        .collect())
}
impl Torrent {
    pub fn start(root: &Path, hash: &str, download_id: Option<u64>) -> Result<Self> {
        Self::start_at(root, hash, download_id, 0)
    }
    pub(crate) fn start_at(
        root: &Path,
        hash: &str,
        download_id: Option<u64>,
        peer_port: u16,
    ) -> Result<Self> {
        let uri = download_id
            .map(|n| format!("https://nyaa.si/download/{n}.torrent"))
            .unwrap_or_else(|| magnet(hash));
        Self::launch(
            root,
            hash,
            download_id,
            peer_port,
            TorrentSource::Standard(uri),
        )
    }
    pub fn edited(root: &Path, id: u64, hash: &str, mirror: Option<u64>) -> Result<Self> {
        let one_pace = match (id, mirror) {
            (edits::ONE_PIECE, _) => true,
            (edits::BLEACH, Some(1..)) => false,
            _ => return Err("No reviewed torrent for this edit.".into()),
        };
        Self::launch(
            root,
            hash,
            mirror,
            0,
            TorrentSource::Reviewed {
                mirror,
                one_pace,
                verified: Default::default(),
            },
        )
    }
    fn launch(
        root: &Path,
        hash: &str,
        download_id: Option<u64>,
        peer_port: u16,
        source: TorrentSource,
    ) -> Result<Self> {
        if !valid_hash(hash) {
            return Err("Invalid release hash".into());
        }
        let network = crate::network::access()?;
        let port = TcpListener::bind(("127.0.0.1", 0))
            .and_then(|s| s.local_addr())
            .map_err(|e| e.to_string())?
            .port();
        let password = token()?;
        let addr = format!("127.0.0.1:{port}");
        let dir = crate::stream_cache::session(root).map_err(|e| e.to_string())?;
        #[cfg(not(test))]
        let mut engine = command(tool("rqbit.exe")?);
        #[cfg(test)]
        let mut engine = command(Path::new(env!("CARGO_MANIFEST_DIR")).join("target/rqbit.exe"));
        network.engine(&mut engine);
        // Only the isolated seed fixture accepts a peer, on loopback.
        #[cfg(test)]
        {
            // Only the opt-in live edition tests stream from public peers.
            if matches!(source, TorrentSource::Standard(_)) {
                engine.arg("--disable-trackers");
            }
            engine.stdout(Stdio::null()).stderr(Stdio::null());
        }
        if peer_port == 0 {
            engine
                .env("NEN_EPHEMERAL_STREAM", "1")
                .arg("--disable-tcp-listen");
        } else {
            engine
                .env_remove("NEN_EPHEMERAL_STREAM")
                .args(["--listen-port", &peer_port.to_string()]);
        }
        // Do not inherit server/discovery switches from a standalone rqbit.
        let child = engine
            .env_remove("RQBIT_EXPERIMENTAL_UTP_LISTEN_ENABLE")
            .env_remove("RQBIT_MDNS_ENABLE")
            .env_remove("RQBIT_UPNP_SERVER_ENABLE")
            .env("RQBIT_HTTP_BASIC_AUTH_USERPASS", format!("nen:{password}"))
            .args([
                // Bound each engine's runtime, including the next-episode worker.
                "--worker-threads",
                "2",
                "--listen-ip",
                "127.0.0.1",
                "--disable-dht",
                "--disable-upnp-port-forward",
                "--disable-lsd",
                "--disable-dht-persistence",
                "--http-api-listen-addr",
                &addr,
                "server",
                "start",
                "--disable-persistence",
            ])
            .arg(dir.path())
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let process = Process(child);
        let job =
            stream_job(&process.0).map_err(|e| format!("Could not monitor the stream. {e}"))?;
        Ok(Self {
            edit_index: None,
            worker: std::sync::Arc::new(TorrentWorker {
                process,
                _job: job,
                _cache: dir,
                reservation: Default::default(),
                _network: network,
            }),
            lengths: Default::default(),
            port,
            password,
            hash: hash.into(),
            download_id,
            source,
        })
    }
    #[cfg(test)]
    pub(crate) fn cache_path(&self) -> &Path {
        self.worker._cache.path()
    }
    pub fn exited(&mut self) -> bool {
        std::sync::Arc::get_mut(&mut self.worker)
            .is_some_and(|w| matches!(w.process.0.try_wait(), Ok(Some(_))))
    }
    pub fn files_request(&self) -> impl Fn() -> Result<Vec<(usize, String)>> + Send + 'static {
        let hash = self.hash.clone();
        let addr = format!("http://127.0.0.1:{}/torrents?list_only=true", self.port);
        let source = self.source.clone();
        let auth = format!("nen:{}", self.password);
        let lengths = self.lengths.clone();
        move || {
            let v = source.request(&addr, &auth, &hash)?;
            if let Some(files) = v["files"].as_array() {
                lengths.get_or_init(|| {
                    files
                        .iter()
                        .map(|f| f["length"].as_u64().unwrap_or(0))
                        .collect()
                });
            }
            video_files(&v)
        }
    }
    pub(crate) fn file_length(&self, index: usize) -> Option<u64> {
        self.lengths.get()?.get(index).copied()
    }
    pub fn select_file(
        &self,
        index: usize,
        limit_gb: u32,
    ) -> impl FnOnce() -> Result<String> + Send + 'static {
        let lengths = self.lengths.clone();
        let list = self.files_request();
        let reservation = self.worker.reservation.clone();
        let addr = format!(
            "http://127.0.0.1:{}/torrents?overwrite=true&only_files={index}",
            self.port
        );
        let hash = self.hash.clone();
        let auth = format!("nen:{}", self.password);
        let source = self.source.clone();
        let url = self.url(index);
        move || {
            // During prefetch or when resuming a download the new worker
            // may not have read its file list yet.
            if limit_gb != 0 {
                if lengths.get().is_none() {
                    list()?;
                }
                let bytes = lengths
                    .get()
                    .and_then(|v| v.get(index))
                    .copied()
                    .unwrap_or(0);
                reservation
                    .lock()
                    .map_err(|_| "Cannot check stream storage.")?
                    .reserve(bytes, limit_gb)?;
            }
            source.request(&addr, &auth, &hash)?;
            Ok(url)
        }
    }
    pub fn stats_request(&self) -> impl FnOnce() -> Result<Value> + Send + 'static {
        let addr = format!(
            "http://127.0.0.1:{}/torrents/{}/stats/v1",
            self.port, self.hash
        );
        let auth = format!("nen:{}", self.password);
        move || {
            let bytes = fetch(
                &addr,
                None,
                &["--noproxy", "*", "--user", &auth, "--max-time", "2"],
            )?;
            serde_json::from_slice(&bytes).map_err(|err| err.to_string())
        }
    }
    pub(crate) fn endpoint(&self) -> String {
        format!(
            "http://nen:{}@127.0.0.1:{}/torrents/{}",
            self.password, self.port, self.hash
        )
    }
    pub(crate) fn playing_edit(&self) -> Option<(usize, u64)> {
        let index = self.edit_index?;
        let &length = self.lengths.get()?.get(index)?;
        (length > 0).then_some((index, length))
    }
    fn url(&self, index: usize) -> String {
        format!("{}/stream/{index}", self.endpoint())
    }
}
// Temporary choices are kept in memory during a private session.
// The Lua controls match subtitle metadata anew for each file, never a track ID.
pub struct Session {
    pub speed: f64,
    pub subtitle: Option<String>,
    pub audio: Option<String>,
    pub adjustments: crate::options::Choices,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            speed: 1.,
            subtitle: None,
            audio: None,
            adjustments: Default::default(),
        }
    }
}

impl Session {
    pub fn restore(&mut self, settings: &crate::library::Library, series: Option<u64>) {
        let global = &settings.player.global;
        let local = series.and_then(|id| settings.anime_choices(id));
        self.speed = local
            .and_then(|c| c.speed)
            .or(global.speed)
            .filter(|n| (0.25..=100.).contains(n))
            .unwrap_or(1.);
        // A remembered track takes priority over mpv's language flags. Never
        // restore a global track over a language selected for this anime.
        let use_audio = series.and_then(|id| settings.anime_audio(id)).is_none();
        let use_subs = local.is_none_or(|c| c.subtitle_language.is_none());
        self.audio = local
            .and_then(|c| c.audio.as_ref())
            .or(global.audio.as_ref().filter(|_| use_audio))
            .cloned();
        self.subtitle = local
            .and_then(|c| c.subtitle.as_ref())
            .or(global.subtitle.as_ref().filter(|_| use_subs))
            .cloned();
    }
}

pub enum Update {
    SourceBackdrop(eframe::egui::ColorImage),
    WindowReady,
    VideoReady,
    Pause(bool),
    Speed(f64),
    Subtitle(String),
    Buffering(bool),
    Position(f64),
    Action(String),
    Volume(u8),
    Duration(f64),
    End,
    Error(String),
}
// Copy the decoded frame, including subtitles, without the player controls.
// The PNG is private to this request and removed even on an IPC error.
fn copy_frame(path: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let frame = image::open(path)?.into_rgba8();
    arboard::Clipboard::new()?.set_image(arboard::ImageData {
        width: frame.width() as usize,
        height: frame.height() as usize,
        bytes: frame.into_raw().into(),
    })?;
    Ok(())
}

// One still per source change. The TempPath is deleted even if decoding fails.
fn source_backdrop(path: tempfile::TempPath) -> Option<eframe::egui::ColorImage> {
    let frame = image::open(&path).ok()?;
    drop(path);
    let frame = if frame.width() > 1280 || frame.height() > 720 {
        frame.thumbnail(1280, 720)
    } else {
        frame
    }
    .into_rgb8();
    Some(eframe::egui::ColorImage::from_rgb(
        [frame.width() as usize, frame.height() as usize],
        &frame,
    ))
}

pub struct PlaybackOptions<'a> {
    pub start: f64,
    pub speed: f64,
    pub subtitle: Option<&'a str>,
    pub audio: Option<&'a str>,
    pub adjustments: Option<&'a crate::options::Choices>,
    pub episodes: bool,
    pub series_id: Option<u64>,
    pub edited: bool,
    pub next: bool,
    pub together: bool,
    pub paused: bool,
}

pub struct Player {
    #[cfg(test)]
    pub(crate) test_pipe: String,
    pub process: Process,
    pub host: crate::video_host::VideoHost,
    commands: mpsc::Sender<Value>,
    _scripts: tempfile::TempDir,
    _network: Option<crate::network::Access>,
    pub events: mpsc::Receiver<Update>,
}
impl Player {
    pub fn sender(&self) -> mpsc::Sender<Value> {
        self.commands.clone()
    }
    pub fn control(&self, command: serde_json::Value) -> Result<()> {
        self.commands
            .send(command)
            .map_err(|_| "Player controls disconnected.".to_owned())
    }
    pub fn start(
        source: &std::ffi::OsStr,
        title: &str,
        settings: &crate::library::Library,
        options: PlaybackOptions<'_>,
        parent: isize,
        repaint: eframe::egui::Context,
    ) -> Result<Self> {
        let PlaybackOptions {
            start,
            speed,
            subtitle,
            audio,
            adjustments,
            episodes,
            series_id,
            edited,
            next,
            together,
            paused,
        } = options;
        let series = series_id.is_some();
        let pipe = format!(r"\\.\pipe\nen-rust-{}", token()?);
        #[cfg(not(test))]
        let mpv = tool("mpv.exe")?;
        #[cfg(test)]
        let mpv =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/installer-project/payload/mpv.exe");
        let mut c = command(&mpv);
        let network = crate::network::media(&mut c, source)?;
        let scripts = tempfile::tempdir().map_err(|e| e.to_string())?;
        let controls = scripts.path().join("nen.lua");
        fs::write(&controls, include_bytes!("player_controls.lua")).map_err(|e| e.to_string())?;
        c.env(
            "NEN_REDUCED_MOTION",
            if crate::app::reduced_motion() {
                "1"
            } else {
                "0"
            },
        );
        c.env("NEN_PLAYER_PATH", mpv)
            .env("NEN_SUBTITLE_CHOICE", subtitle.unwrap_or_default())
            .env("NEN_AUDIO_CHOICE", audio.unwrap_or_default())
            .env("NEN_HAS_EPISODES", if episodes { "1" } else { "0" })
            .env("NEN_PREVIEWS", scripts.path());
        let choice = settings.choices(series_id);
        c.args([
            "--no-config",
            "--idle=no",
            "--keep-open=no",
            "--cache-on-disk=no",
            "--no-terminal",
            "--osc=no",
            "--osd-bar=no",
            "--audio-client-name=Nen",
            "--cache-pause-wait=1",
            // Use the same embedded Direct3D output as the Electron player.
            // mpv falls back to software for unsupported devices and formats.
            "--vo=gpu",
            "--gpu-api=d3d11",
            "--d3d11-flip=no",
            "--hwdec=auto-safe",
            "--ytdl=no",
            "--input-default-bindings=yes",
            "--force-window=immediate",
            "--background-color=#000000",
            "--network-timeout=30",
            "--load-scripts=no",
        ])
        .arg(format!("--pause={}", if paused { "yes" } else { "no" }))
        .arg(format!("--title={title}"))
        .arg(format!("--speed={speed}"))
        .arg(format!("--start={}", start.max(0.)))
        .arg(format!("--script={}", controls.display()))
        .arg(format!(
            "--script-opts=nen-series={},nen-skip_themes={},nen-skip_recaps={},nen-together={},nen-private={},nen-next={},nen-seek_seconds={},nen-speed_slider={}",
            series, choice.skip_themes.unwrap_or(settings.skip_themes), choice.skip_recaps.unwrap_or(settings.skip_recaps), together, settings.private, next, settings.seek_seconds, settings.speed_slider
        ))
        .arg(format!("--volume={}", settings.volume))
        .arg(format!("--input-ipc-server={pipe}"));
        if edited {
            c.env("NEN_EDIT", "1")
                .args(["--tls-verify=yes", "--sub-auto=no"]);
            if source
                .to_str()
                .is_some_and(|s| s.starts_with("https://drive.usercontent.google.com/"))
            {
                // Keep range reads bounded, including when paused or seeking.
                c.args([
                    "--curl-max-request-size=4MiB",
                    "--curl-buffer-size=1MiB",
                    "--curl-max-retries=1",
                    "--curl-max-redirects=0",
                    "--cache-secs=15",
                    "--demuxer-max-bytes=8MiB",
                    "--demuxer-max-back-bytes=4MiB",
                ]);
                #[cfg(test)]
                c.arg("--ao=null");
            } else {
                #[cfg(test)]
                c.args([
                    "--no-audio",
                    "--demuxer-max-bytes=2MiB",
                    "--demuxer-readahead-secs=1",
                ]);
            }
        } else if !series {
            c.arg("--sub-auto=no");
            for path in crate::library::local_subtitles(std::path::Path::new(source)) {
                let mut arg = std::ffi::OsString::from("--sub-file=");
                arg.push(path);
                c.arg(arg);
            }
        }
        let audio = series_id.map_or(settings.audio.as_str(), |id| settings.audio_for(id));
        if !audio.is_empty() {
            c.arg(format!("--alang={audio}"));
        }
        let language = choice
            .subtitle_language
            .as_ref()
            .unwrap_or(&settings.subtitle_language);
        if subtitle == Some("off") || (subtitle.is_none() && language == "off") {
            c.arg("--sid=no");
        } else if !language.is_empty() && language != "off" {
            c.arg(format!("--slang={language}"));
        }
        let rgb = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        c.arg("--sub-font-size=55")
            .arg(format!(
                "--sub-delay={}",
                adjustments
                    .and_then(|a| a.delay)
                    .or(choice.delay)
                    .unwrap_or(settings.subtitle_delay)
                    .clamp(-3600., 3600.)
            ))
            .arg(format!(
                "--sub-scale={}",
                adjustments
                    .and_then(|a| a.size)
                    .or(choice.size)
                    .unwrap_or_else(|| settings.subtitle_percent())
                    .clamp(50, 250) as f32
                    / 100.
            ))
            .arg(format!(
                "--sub-pos={}",
                100 - adjustments
                    .and_then(|a| a.position)
                    .or(choice.position)
                    .unwrap_or(settings.subtitle_position)
                    .min(100)
            ))
            .arg(format!(
                "--sub-color={}",
                rgb(choice.colour.unwrap_or(settings.subtitle_colour))
            ))
            .arg(format!(
                "--sub-border-color={}",
                rgb(choice.outline.unwrap_or(settings.subtitle_outline))
            ))
            .arg(format!(
                "--sub-shadow-offset={}",
                if choice.shadow.unwrap_or(settings.subtitle_shadow) {
                    2
                } else {
                    0
                }
            ));
        let (commands, requests) = mpsc::channel::<Value>();
        let host = crate::video_host::VideoHost::new(parent, commands.clone(), &settings.player)?;
        c.arg(format!("--wid={}", host.id()));
        let child = Process(c.arg("--").arg(source).spawn().map_err(|e| e.to_string())?);
        #[cfg(test)]
        let test_pipe = pipe.clone();
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            let mut io = None;
            for _ in 0..100 {
                if let Ok(f) = OpenOptions::new().read(true).write(true).open(&pipe) {
                    io = Some(f);
                    break;
                }
                thread::sleep(Duration::from_millis(50))
            }
            let Some(mut f) = io else {
                let _ = tx.send(Update::Error("Could not read playback progress.".into()));
                return;
            };
            // A paused player can have a property read pending indefinitely. Use a
            // separate pipe for commands. mpv creates its next pipe instance after
            // accepting the previous one, so retry a busy pipe during startup.
            let control_pipe = pipe.clone();
            let errors = tx.clone();
            let controls_ctx = repaint.clone();
            thread::spawn(move || {
                let mut channel = None;
                for _ in 0..100 {
                    if let Ok(f) = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&control_pipe)
                    {
                        channel = Some(BufReader::new(f));
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                let Some(mut channel) = channel else {
                    let _ = errors.send(Update::Error("Could not connect player controls.".into()));
                    return;
                };
                let backdrop = (errors.clone(), controls_ctx.clone());
                let notify = move |msg: &str| {
                    let _ = errors.send(Update::Action(msg.to_owned()));
                    controls_ctx.request_repaint();
                };
                let mut pending = None;
                while let Some(mut command) = next_command(&requests, &mut pending) {
                    let picker = command[0] == "source-backdrop";
                    let temporary = if picker || command[0] == "copy-screenshot" {
                        let suffix = if picker { ".jpg" } else { ".png" };
                        let Ok(file) = tempfile::Builder::new().suffix(suffix).tempfile() else {
                            if !picker {
                                notify("copy-failed");
                            }
                            continue;
                        };
                        let path = file.into_temp_path();
                        let mode = if picker { "video" } else { "subtitles" };
                        command = json!(["screenshot-to-file", path.to_path_buf(), mode]);
                        Some(path)
                    } else {
                        None
                    };
                    let screenshot = command[0] == "screenshot-to-file";
                    let request = json!({"command":command, "request_id":1});
                    if writeln!(channel.get_mut(), "{request}").is_err() {
                        break;
                    }
                    loop {
                        let mut reply = String::new();
                        if !matches!(channel.read_line(&mut reply), Ok(n) if n>0) {
                            return;
                        }
                        if let Ok(result) = serde_json::from_str::<Value>(&reply)
                            && result["request_id"] == 1
                        {
                            if let Some(path) = temporary {
                                if picker {
                                    if result["error"] == "success" {
                                        let (events, ctx) = backdrop.clone();
                                        thread::spawn(move || {
                                            if let Some(frame) = source_backdrop(path) {
                                                let _ = events.send(Update::SourceBackdrop(frame));
                                                ctx.request_repaint();
                                            }
                                        });
                                    }
                                } else if result["error"] == "success" {
                                    // Image conversion and the system clipboard may block.
                                    // Keep both the UI and the control pipe responsive.
                                    let done = notify.clone();
                                    thread::spawn(move || {
                                        done(if copy_frame(&path).is_ok() {
                                            "screenshot-copied"
                                        } else {
                                            "copy-failed"
                                        });
                                    });
                                } else {
                                    notify("copy-failed");
                                }
                            } else if screenshot {
                                notify(if result["error"] == "success" {
                                    "screenshot-saved"
                                } else {
                                    "screenshot-failed"
                                });
                            }
                            break;
                        }
                    }
                }
            });
            for (id, prop) in [
                (1, "time-pos"),
                (2, "duration"),
                (3, "volume"),
                (4, "video-out-params"),
                (9, "video-params"),
                (5, "pause"),
                (6, "speed"),
                (7, "paused-for-cache"),
                (8, "seeking"),
            ] {
                if writeln!(f, "{}", json!({"command":["observe_property",id,prop]})).is_err() {
                    return;
                }
            }
            let (mut seeking, mut buffering) = (false, false);
            for line in BufReader::new(f).lines().map_while(std::result::Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let e = match (v["event"].as_str(), v["name"].as_str(), v["data"].as_f64()) {
                    (Some("property-change"), Some("video-out-params"), _)
                        if v["data"].is_object() =>
                    {
                        Update::WindowReady
                    }
                    (Some("property-change"), Some("video-params"), _) if v["data"].is_object() => {
                        Update::VideoReady
                    }
                    (Some("property-change"), Some("pause"), _) => Update::Pause(v["data"] == true),
                    (Some("property-change"), Some("speed"), Some(n)) => Update::Speed(n),
                    (Some("property-change"), Some("paused-for-cache"), _) => {
                        buffering = v["data"] == true;
                        Update::Buffering(buffering || seeking)
                    }
                    (Some("property-change"), Some("seeking"), _) => {
                        seeking = v["data"] == true;
                        Update::Buffering(buffering || seeking)
                    }
                    (Some("property-change"), Some("time-pos"), Some(n)) => Update::Position(n),
                    (Some("property-change"), Some("duration"), Some(n)) => Update::Duration(n),
                    (Some("property-change"), Some("volume"), Some(n)) => {
                        Update::Volume(n.round().clamp(0., 100.) as u8)
                    }
                    (Some("client-message"), _, _) if v["args"][0] == "nen-control" => {
                        let action = v["args"][1].as_str().unwrap_or_default();
                        match action.strip_prefix("sub-choice:") {
                            Some(choice) if choice.len() <= 4096 && !choice.contains('\0') => {
                                Update::Subtitle(choice.to_owned())
                            }
                            Some(_) => continue,
                            None => Update::Action(action.to_owned()),
                        }
                    }
                    (Some("end-file"), _, _) if v["reason"] == "eof" => Update::End,
                    (Some("end-file"), _, _) if v["reason"] == "error" => {
                        Update::Error(v["file_error"].as_str().unwrap_or("Playback failed").into())
                    }
                    _ => continue,
                };
                // Wake on controls and startup, not on every decoded frame.
                let wake = !matches!(e, Update::Position(_) | Update::Volume(_));
                if tx.send(e).is_err() {
                    break;
                }
                if wake {
                    repaint.request_repaint();
                }
            }
        });
        Ok(Self {
            #[cfg(test)]
            test_pipe,
            process: child,
            _scripts: scripts,
            _network: network,
            host,
            commands,
            events,
        })
    }
}
