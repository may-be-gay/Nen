use super::{App, Context, Dialog, PathBuf, Ui, catalog, chrome, dialogs, egui, fs, mpsc, thread};
use catalog::Result;
use egui::{Align2, FontId, Rect, Sense, vec2};
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

const REPO: &str = "may-be-gay/Nen";
const COMMIT: &str = env!("NEN_BUILD_COMMIT");
const SETUP: &str = "Nen-Setup.exe";
const RELEASE_URL: &str =
    "https://github.com/may-be-gay/Nen/releases/download/latest/Nen-Setup.exe";
const MIRROR_URL: &str = "https://nen.crygup.com/win-download";
const MIRROR_INFO: &str = "https://nen.crygup.com/win-update.json";
// Only the mirror service has the signing key. Never take a key or download URL from the feed.
const MIRROR_KEY: [u8; 32] = [
    0xe4, 0x25, 0x70, 0x22, 0x6d, 0xbe, 0xd3, 0x09, 0xfa, 0x47, 0x0f, 0x2d, 0xd5, 0xf5, 0x34, 0x52,
    0x91, 0x28, 0xc0, 0xd1, 0x56, 0xb1, 0x87, 0xc6, 0xd7, 0x22, 0x39, 0x6f, 0xf6, 0x18, 0x03, 0x23,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    GitHub,
    Website,
}

struct Release {
    source: Source,
    commit: String,
    run: u64,
    previous_run: u64,
    bytes: u64,
    digest: String,
}
fn github() -> Result<Value> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/tags/latest");
    let body = catalog::fetch(
        &url,
        None,
        &[
            "--proto",
            "=https",
            "--max-time",
            "12",
            "--max-filesize",
            "1048576",
            "-H",
            "User-Agent: Nen",
            "-H",
            "Accept: application/vnd.github+json",
        ],
    )?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

fn website() -> Result<Vec<u8>> {
    catalog::fetch(
        MIRROR_INFO,
        None,
        &[
            "--proto",
            "=https",
            "--max-filesize",
            "4096",
            "--max-time",
            "12",
        ],
    )
}

// Both the build tool and the GitHub asset API use UTC to whole seconds.
// Comparing these strings is safe only when they have the same fixed format.
fn utc_stamp(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        s.len() == 20
            && s.bytes().zip(b"0000-00-00T00:00:00Z").all(|(v, &pattern)| {
                if pattern == b'0' {
                    v.is_ascii_digit()
                } else {
                    v == pattern
                }
            })
    })
}

// The public tag stays fixed. CI checks that the build stamp is inside this
// range. The probe only decides whether to offer a download. Before setup we
// check the complete file against the release digest and its Windows resources.
const HEADER_BYTES: u64 = 128 * 1024;
fn read_header() -> Result<Vec<u8>> {
    let mut data = catalog::fetch(
        RELEASE_URL,
        None,
        &[
            "--location",
            "--max-time",
            "15",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--range",
            &format!("0-{}", HEADER_BYTES - 1),
            "--max-filesize",
            &HEADER_BYTES.to_string(),
            "--write-out",
            "%{http_code}",
        ],
    )?;
    if !data.ends_with(b"206") {
        return Err("The update server did not return the installer header.".into());
    }
    data.truncate(data.len() - 3);
    Ok(data)
}

fn build_stamp(data: &[u8]) -> Option<(String, u64)> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    let prefix: Vec<u8> = "Nen Rust "
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut stamps = data
        .windows(prefix.len())
        .enumerate()
        .filter(|(pos, bytes)| pos % 2 == 0 && *bytes == prefix.as_slice());
    let start = stamps.next()?.0 + prefix.len();
    if stamps.next().is_some() {
        return None;
    }
    // 40 hex digits, a space, up to 19 decimal digits and a UTF-16 terminator.
    let mut value = String::new();
    for &pair in data[start..].as_chunks::<2>().0.iter().take(61) {
        if pair == [0, 0] {
            let (commit, number) = value.split_once(' ')?;
            let run = number.parse::<u64>().ok()?;
            return (catalog::valid_hash(commit)
                && !commit.bytes().any(|c| c.is_ascii_uppercase())
                && run <= i64::MAX as u64
                && number == run.to_string())
            .then(|| (commit.to_owned(), run));
        }
        if pair[1] != 0 || !pair[0].is_ascii() {
            return None;
        }
        value.push(pair[0] as char);
    }
    None
}

struct Asset {
    uploaded: String,
    bytes: u64,
    digest: String,
}

fn github_asset(release: Value) -> Result<Asset> {
    if release["tag_name"] != "latest"
        || release["draft"] != false
        || release["prerelease"] != false
    {
        return Err("No public desktop release is available.".into());
    }
    let mut matches = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["name"] == SETUP);
    let item = matches
        .next()
        .ok_or("The latest build download is unavailable.")?;
    if matches.next().is_some()
        || item["state"] != "uploaded"
        || item["browser_download_url"] != RELEASE_URL
    {
        return Err("Invalid GitHub installer.".into());
    }
    asset(item)
}

fn asset(item: &Value) -> Result<Asset> {
    let uploaded = utc_stamp(&item["updated_at"]).ok_or("Missing release time.")?;
    let digest = item["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("The update has no valid checksum.")?;
    let bytes = item["size"].as_u64().ok_or("Missing update size.")?;
    if !(1024..=1024 * 1024 * 1024).contains(&bytes) {
        return Err("The update size is invalid.".into());
    }
    Ok(Asset {
        uploaded: uploaded.to_owned(),
        bytes,
        digest: digest.to_ascii_lowercase(),
    })
}

fn signed_release(data: &[u8]) -> Result<(Asset, String, u64)> {
    use ed25519_dalek::{Signature, VerifyingKey};
    const INVALID: &str = "Could not verify the update information from Nen.";
    #[derive(serde::Deserialize)]
    struct Envelope {
        payload: String,
        signature: String,
    }
    let envelope: Envelope = serde_json::from_slice(data).map_err(|_| INVALID)?;
    let signature: Signature = envelope.signature.parse().map_err(|_| INVALID)?;
    VerifyingKey::from_bytes(&MIRROR_KEY)
        .and_then(|key| key.verify_strict(envelope.payload.as_bytes(), &signature))
        .map_err(|_| INVALID)?;
    let item: Value = serde_json::from_str(&envelope.payload).map_err(|_| INVALID)?;
    let commit = item["commit"].as_str().ok_or(INVALID)?;
    let run = item["run"].as_u64().ok_or(INVALID)?;
    if item["name"] != SETUP
        || !catalog::valid_hash(commit)
        || commit.bytes().any(|c| c.is_ascii_uppercase())
        || !(1..=i64::MAX as u64).contains(&run)
    {
        return Err(INVALID.into());
    }
    Ok((asset(&item)?, commit.to_owned(), run))
}

fn find_update(
    current: &Value,
    github_release: Result<Value>,
    header: impl FnOnce() -> Result<Vec<u8>>,
    mirror: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Option<Release>> {
    let previous_run = current["run"].as_u64().ok_or("Missing build number.")?;
    let built = utc_stamp(&current["built"]).ok_or("Missing build time.")?;
    let primary = github_release.and_then(github_asset).ok();
    let offer = |source, asset: &Asset, commit: String, run| {
        if current["commit"] == commit || run <= previous_run || asset.uploaded.as_str() <= built {
            return Ok(None);
        }
        Ok(Some(Release {
            source,
            commit,
            run,
            previous_run,
            bytes: asset.bytes,
            digest: asset.digest.clone(),
        }))
    };

    if let Some(asset) = primary.as_ref() {
        if asset.uploaded.as_str() <= built {
            return Ok(None);
        }
        if let Ok(data) = header()
            && data.len() as u64 == asset.bytes.min(HEADER_BYTES)
            && let Some((commit, run)) = build_stamp(&data)
        {
            return offer(Source::GitHub, asset, commit, run);
        }
    }
    // A provider can block the API, GitHub's asset host, or both.
    let data = mirror().map_err(|_| "Could not check for updates. Try again later.")?;
    let (fallback, commit, run) = signed_release(&data)?;
    // A mirror can lag behind GitHub while a release is being replaced.
    if primary.is_some_and(|a| a.bytes != fallback.bytes || a.digest != fallback.digest) {
        return Err("The new installer is still being copied. Try again in a few minutes.".into());
    }
    offer(Source::Website, &fallback, commit, run)
}

// Keep the verified file open without write or delete sharing while an update
// waits for playback or a download. Release the handle after setup has started.
struct Ready {
    path: PathBuf,
    _file: fs::File,
}

fn download(a: Release, root: &Path, percent: &AtomicU8) -> Result<Ready> {
    if a.source == Source::GitHub
        && let Ok(ready) = download_from(&a, root, Source::GitHub, percent)
    {
        return Ok(ready);
    }
    // Reuse the original release identity. A failed request must never change
    // which executable the user agreed to install.
    download_from(&a, root, Source::Website, percent)
}

fn download_from(a: &Release, root: &Path, source: Source, percent: &AtomicU8) -> Result<Ready> {
    percent.store(0, Ordering::Relaxed);
    let dir = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
    let exe = dir.path().join(SETUP);
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing Windows directory.")?)
        .join("System32");
    let mut command = catalog::command(system.join("curl.exe"));
    let url = match source {
        Source::GitHub => RELEASE_URL,
        Source::Website => MIRROR_URL,
    };
    let _access = crate::network::curl(&mut command, url)?;
    let mut child = command
        .args([
            "--fail",
            "--silent",
            "--location",
            "--max-redirs",
            if source == Source::GitHub { "5" } else { "0" },
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "8",
            "--speed-limit",
            "1",
            "--speed-time",
            "20",
            "--max-time",
            "600",
            "--max-filesize",
            &a.bytes.to_string(),
            "--output",
        ])
        .arg(&exe)
        .arg(url)
        .spawn()
        .map_err(|e| e.to_string())?;
    // Read the live file handle, not a cached Windows directory entry. Curl
    // writes directly to disk. Only the latest percentage crosses to the UI.
    let mut monitor = None;
    let result = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if monitor.is_none() {
            monitor = fs::File::open(&exe).ok();
        }
        if let Some(file) = &monitor
            && let Ok(info) = file.metadata()
        {
            let value = (info.len().min(a.bytes) * 100 / a.bytes).min(99);
            percent.store(value as u8, Ordering::Relaxed);
        }
        thread::sleep(Duration::from_millis(80));
    };
    drop(monitor);
    if !result.success() || fs::metadata(&exe).map(|m| m.len()).ok() != Some(a.bytes) {
        return Err("Could not download the update.".into());
    }
    percent.store(100, Ordering::Relaxed);
    let path = root.join(SETUP);
    fs::rename(&exe, &path).map_err(|e| e.to_string())?;
    match verify(a, &path, &system) {
        Ok(file) => Ok(Ready { path, _file: file }),
        Err(e) => {
            let _ = fs::remove_file(path);
            Err(e)
        }
    }
}

fn verify(a: &Release, exe: &Path, system: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(exe)
        .map_err(|e| e.to_string())?;
    let verified = catalog::command(system.join("WindowsPowerShell/v1.0/powershell.exe"))
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("verify-update.ps1"),
        ])
        .env(
            "PSModulePath",
            system.join("WindowsPowerShell/v1.0/Modules"),
        )
        .env("NEN_UPDATE_INSTALLER", exe)
        .env("NEN_UPDATE_DIGEST", &a.digest)
        .env("NEN_UPDATE_SIZE", a.bytes.to_string())
        .env("NEN_UPDATE_COMMIT", &a.commit)
        .env("NEN_UPDATE_RUN", a.run.to_string())
        .env("NEN_UPDATE_PREVIOUS_RUN", a.previous_run.to_string())
        .status()
        .map_err(|e| e.to_string())?;
    if !verified.success() {
        return Err("Could not verify the Rust installer. Nothing was installed.".into());
    }
    Ok(file)
}

// Use the Windows desktop location, including folders redirected to another drive.
fn desktop_shortcut() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::MAX_PATH,
        UI::Shell::{CSIDL_DESKTOPDIRECTORY, SHGetSpecialFolderPathW},
    };
    let mut buf = [0; MAX_PATH as usize];
    let ok = unsafe {
        SHGetSpecialFolderPathW(
            null_mut(),
            buf.as_mut_ptr(),
            CSIDL_DESKTOPDIRECTORY as i32,
            0,
        )
    };
    let end = buf.iter().position(|&c| c == 0)?;
    (ok != 0 && end > 0).then(|| PathBuf::from(OsString::from_wide(&buf[..end])).join("Nen.lnk"))
}

fn retry_desktop_shortcut(pending: PathBuf) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::CopyFileW;

    // Only repair a link staged by setup. A normal launch must not recreate a
    // shortcut the user has since removed.
    if !fs::symlink_metadata(&pending).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return;
    }
    let _ = thread::Builder::new().spawn(move || {
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        let source = wide(&pending);
        for delay in [0, 5, 15, 60] {
            thread::sleep(Duration::from_secs(delay));
            let Some(link) = desktop_shortcut() else {
                continue;
            };
            // CopyFileW's last argument protects a shortcut restored by Windows.
            unsafe { CopyFileW(source.as_ptr(), wide(&link).as_ptr(), 1) };
            if link.is_file() {
                let _ = fs::remove_file(&pending);
                break;
            }
        }
    });
}

enum Event {
    Checked(Option<Release>),
    Ready(Ready),
}
struct Task {
    result: mpsc::Receiver<Result<Event>>,
    percent: Option<Arc<AtomicU8>>,
}
#[derive(Default)]
pub(super) struct Updates {
    installed: bool,
    current: Option<Value>,
    startup: bool,
    automatic: bool,
    task: Option<Task>,
    available: Option<Release>,
    ready: Option<Ready>,
    dismissed: bool,
    confirm: bool,
}
impl Updates {
    pub(super) fn installing(&self) -> bool {
        self.task.is_some() || self.ready.is_some()
    }
    pub(super) fn new() -> Self {
        let marker = std::env::current_exe()
            .ok()
            .map(|p| p.with_file_name("installed.txt"));
        let installed = marker
            .as_ref()
            .is_some_and(|p| p.is_file() && p.with_file_name("Uninstall Nen.exe").is_file())
            && std::env::var_os("NEN_RUST_DATA").is_none();
        if let Some(path) = marker.as_ref().filter(|_| installed) {
            retry_desktop_shortcut(path.with_file_name("Nen-Desktop.lnk"));
        }
        let current = marker
            .filter(|_| installed && catalog::valid_hash(COMMIT))
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| {
                v["runtime"] == "rust"
                    && v["commit"] == COMMIT
                    && v["run"].is_u64()
                    && utc_stamp(&v["built"]).is_some()
            });
        Self {
            installed,
            current,
            startup: true,
            ..Default::default()
        }
    }
    pub(super) fn build_footer(&self, ui: &Ui, origin: egui::Pos2) {
        let local = !self
            .current
            .as_ref()
            .is_some_and(|m| m["run"].as_u64().is_some_and(|v| v > 0));
        let font = FontId::proportional(11.5);
        let muted = ui.visuals().weak_text_color();
        let short = COMMIT.get(..7).unwrap_or("dev");
        let suffix = if local { " (local)" } else { "" };
        let label = ui.painter().layout_no_wrap(
            format!("Nen · Build {short}{suffix}"),
            font.clone(),
            muted,
        );
        let rect = Align2::LEFT_CENTER.anchor_size(origin, label.size());
        if COMMIT.is_empty() {
            ui.painter().galley(rect.min, label, muted);
            return;
        }
        let id = ui.id().with("copy-build");
        let button = ui
            .interact(rect.expand(4.), id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.text())
        });
        let now = ui.input(|i| i.time);
        if button.clicked() {
            let (value, message) = if ui.input(|i| i.modifiers.shift) {
                (COMMIT, "Commit copied")
            } else {
                (short, "Build ID copied")
            };
            ui.ctx().copy_text(value.to_owned());
            ui.data_mut(|d| d.insert_temp(id, (now + 1.5, message)));
        }
        let fg = ui.visuals().text_color();
        if let Some((until, message)) = ui.data(|d| d.get_temp::<(f64, &'static str)>(id))
            && until > now
        {
            ui.painter()
                .text(origin, Align2::LEFT_CENTER, message, font, fg);
            ui.ctx().request_repaint_after_secs((until - now) as f32);
            return;
        }
        let color = if button.hovered() || button.has_focus() {
            fg
        } else {
            muted
        };
        ui.painter()
            .galley_with_override_text_color(rect.min, label, color);
        button.on_hover_text("Copy build ID\nShift+click for full hash");
    }
    fn start(&mut self, root: PathBuf, automatic: bool) {
        if self.task.is_some() || self.ready.is_some() {
            return;
        }
        let Some(current) = self.current.clone() else {
            return;
        };
        self.automatic = automatic;
        let update = self.available.take();
        let (tx, rx) = mpsc::channel();
        let percent = Arc::new(AtomicU8::new(0));
        self.task = Some(Task {
            result: rx,
            percent: update.as_ref().map(|_| percent.clone()),
        });
        thread::spawn(move || {
            let _ = tx.send(match update {
                Some(a) => download(a, &root, &percent).map(Event::Ready),
                None => find_update(&current, github(), read_header, website).map(Event::Checked),
            });
        });
    }
}

fn uninstall_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    let red = egui::Color32::from_rgb(166, 43, 56);
    let hover = egui::Color32::from_rgb(191, 53, 68);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for style in [
            &mut widgets.inactive,
            &mut widgets.active,
            &mut widgets.hovered,
        ] {
            style.weak_bg_fill = red;
            style.bg_stroke = egui::Stroke::new(1_f32, red);
        }
        widgets.hovered.weak_bg_fill = hover;
        widgets.active.weak_bg_fill = hover;
        ui.add_enabled(
            enabled,
            egui::Button::new(
                egui::RichText::new("Uninstall")
                    .color(egui::Color32::WHITE)
                    .size(13.7),
            )
            .min_size(egui::vec2(81., 36.)),
        )
    })
    .inner
}

fn update_progress(ui: &Ui, rect: Rect, percent: u8, ready: bool) {
    let ctx = ui.ctx();
    let visuals = ui.visuals();
    let painter = ui.painter();
    let value = f32::from(percent);
    let shown = if chrome::reduced_motion() || ready {
        value
    } else {
        // A retry from the mirror starts a new transfer. Never animate backwards.
        ctx.animate_value_with_time(ui.id().with("progress"), value, 0.16)
            .min(value)
    };
    let inner = rect.shrink2(vec2(16., 0.));
    let row = inner.left_top() + vec2(0., 18.);
    let text = visuals.text_color();
    let label = if ready {
        "Update ready"
    } else if shown >= 100. {
        "Verifying"
    } else {
        "Updating"
    };
    let mut start = row;
    if !ready {
        painter.text(
            row + vec2(5., 0.),
            Align2::CENTER_CENTER,
            dialogs::loading_marker(ctx),
            FontId::monospace(13.),
            visuals.hyperlink_color,
        );
        start.x += 19.;
    }
    painter.text(
        start,
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        text,
    );
    painter.text(
        egui::pos2(inner.right(), row.y),
        Align2::RIGHT_CENTER,
        format!("{:.0}%", shown),
        chrome::bold(12.),
        text,
    );
    let track = Rect::from_min_size(inner.left_top() + vec2(0., 33.), vec2(inner.width(), 4.));
    painter.rect_filled(track, 2., visuals.window_stroke.color);
    if shown > 0. {
        let width = track.width() * shown / 100.;
        painter.rect_filled(
            Rect::from_min_size(track.min, vec2(width, track.height())),
            2.,
            visuals.hyperlink_color,
        );
    }
}

impl App {
    // Update progress lives outside the timed toast. Keep one area and a
    // fixed text baseline as the marker, percentage and update phase change.
    pub(super) fn update_notification(&mut self, ctx: &Context) -> f32 {
        let u = &mut self.updates;
        let ready = u.ready.is_some();
        let percent = if ready {
            Some(100)
        } else {
            u.task
                .as_ref()
                .and_then(|t| t.percent.as_ref())
                .map(|p| p.load(Ordering::Relaxed))
        };
        if percent.is_none()
            && (u.available.is_none()
                || u.dismissed
                || self.dialog.is_some()
                || self.waiting.is_some())
        {
            return 0.;
        }
        let size = vec2(248., 48.);
        // Settings can take up 80% of the window. Keep the same gap for the
        // offer and progress, even if Settings opens during a download.
        let bottom = (ctx.content_rect().height() * 0.1 - size.y - 8.).clamp(6., 22.);
        egui::Area::new(egui::Id::new("update notification"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0., -bottom))
            .default_size(size)
            .movable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let visuals = ui.visuals();
                let text = visuals.text_color();
                ui.painter().rect(
                    rect,
                    7.,
                    visuals.window_fill,
                    visuals.window_stroke,
                    egui::StrokeKind::Inside,
                );
                if let Some(value) = percent {
                    update_progress(ui, rect, value, ready);
                    return;
                }
                ui.painter().text(
                    rect.left_center() + vec2(16., 0.),
                    Align2::LEFT_CENTER,
                    "Update available",
                    FontId::proportional(12.5),
                    text,
                );
                let dismiss =
                    Rect::from_center_size(rect.right_center() - vec2(20., 0.), vec2(24., 24.));
                let action =
                    Rect::from_center_size(rect.right_center() - vec2(76., 0.), vec2(70., 28.));
                let hover = chrome::transition(
                    ctx,
                    ui.id().with("update-hover"),
                    ui.rect_contains_pointer(action),
                    0.16,
                );
                let fill = visuals.hyperlink_color.lerp_to_gamma(text, 0.18 * hover);
                let ink = if visuals.dark_mode {
                    egui::Color32::from_rgb(36, 32, 46)
                } else {
                    egui::Color32::WHITE
                };
                let button = egui::Button::new(
                    egui::RichText::new("Update")
                        .font(chrome::bold(12.))
                        .color(ink),
                )
                .fill(fill)
                .stroke(egui::Stroke::NONE);
                if ui.put(action, button).clicked() {
                    u.start(self.root.clone(), false);
                    ctx.request_repaint();
                }
                chrome::icon(ui, "Close", dismiss.center(), text);
                if ui
                    .interact(dismiss, ui.id().with("close"), Sense::click())
                    .on_hover_text("Dismiss notification")
                    .clicked()
                {
                    u.dismissed = true;
                    ctx.request_repaint();
                }
            });
        size.y + 8.
    }

    // Cancel and outside clicks return to the same tab. Escape and X close Settings.
    pub(super) fn settings_prompt(
        &mut self,
        ctx: &Context,
        title: &str,
        body: impl FnOnce(&mut Ui) -> Option<bool>,
    ) -> Option<bool> {
        use super::chrome;
        use egui::{Align2, Color32, RichText, vec2};
        let id = egui::Id::new(("settings-confirm", title));
        let size = ctx.content_rect().size();
        let mut answer = None;
        let mut close = false;
        let frame = egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(27, 23))
            .corner_radius(7)
            .fill(ctx.style().visuals.window_fill)
            .stroke(ctx.style().visuals.window_stroke)
            .shadow(egui::epaint::Shadow {
                offset: [0, 18],
                blur: 82,
                spread: 0,
                color: Color32::from_black_alpha(if self.lib.light { 51 } else { 153 }),
            });
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, vec2(-5., 0.)))
            .frame(frame)
            .backdrop_color(Color32::from_rgba_unmultiplied(8, 11, 8, 166))
            .show(ctx, |ui| {
                ui.set_width((658_f32.min(size.x * 0.9) - 56.).max(1.));
                ui.set_max_height((size.y * 0.85 - 48.).max(1.));
                ui.spacing_mut().item_spacing.y = 11.;
                let (head, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 24.), egui::Sense::hover());
                ui.painter().text(
                    head.left_center(),
                    Align2::LEFT_CENTER,
                    "N e n",
                    chrome::bold(10.),
                    ui.visuals().weak_text_color(),
                );
                let x = egui::Rect::from_center_size(
                    head.right_center() - vec2(12., 0.),
                    vec2(34., 34.),
                );
                chrome::icon(ui, "Close", x.center(), ui.visuals().text_color());
                close = ui
                    .interact(x, id.with("close"), egui::Sense::click())
                    .on_hover_text("Close")
                    .clicked();
                chrome::vertical_scroll()
                    .max_height((size.y * 0.85 - 83.).max(1.))
                    .show(ui, |ui| {
                        ui.label(RichText::new(title).font(chrome::bold(24.)));
                        ui.spacing_mut().button_padding = vec2(14., 9.);
                        answer = body(ui);
                    });
            });
        if close || dialogs::dismiss_modal(&modal) {
            if !modal.backdrop_response.clicked() {
                self.dialog = None;
            }
            return Some(false);
        }
        answer
    }

    pub(super) fn confirm_settings_action(
        &mut self,
        ctx: &Context,
        title: &str,
        paragraphs: &[&str],
        action: &str,
    ) -> Option<bool> {
        self.settings_prompt(ctx, title, |ui| {
            for p in paragraphs {
                ui.label(egui::RichText::new(*p).size(12.));
            }
            ui.spacing_mut().interact_size.y = 36.;
            ui.horizontal_wrapped(|ui| {
                let confirm = if action == "Uninstall" {
                    uninstall_button(ui, true)
                } else {
                    ui.button(action)
                };
                if confirm.clicked() {
                    Some(true)
                } else if ui.button("Cancel").clicked() {
                    Some(false)
                } else {
                    None
                }
            })
            .inner
        })
    }

    pub(super) fn settings_confirmation(&mut self, ctx: &Context) -> bool {
        if self.tab == "Account" || (self.tab == "Storage" && self.data_action.is_some()) {
            return self.account_confirmation(ctx);
        }
        self.profile_name = None;
        if self.tab != "App" || !self.updates.confirm {
            return false;
        }
        if let Some(yes) = self.confirm_settings_action(
            ctx,
            "Uninstall Nen?",
            &["Nen will close and open the Windows uninstaller."],
            "Uninstall",
        ) {
            self.updates.confirm = false;
            if yes && self.updates.installed && !self.unfinished_downloads() {
                if self.dirty {
                    self.save();
                }
                if !self.dirty {
                    match std::env::current_exe().and_then(|p| {
                        catalog::command(p.with_file_name("Uninstall Nen.exe")).spawn()
                    }) {
                        Ok(_) => self.exit_nen(ctx),
                        Err(_) => {
                            self.notice = "Uninstall is available after installing Nen.".into()
                        }
                    }
                }
            }
        }
        true
    }

    pub(super) fn update_tick(&mut self, ctx: &Context) {
        self.update_tick_with(ctx, |cmd| cmd.spawn().map(drop));
    }

    fn update_tick_with(
        &mut self,
        ctx: &Context,
        launch: impl FnOnce(&mut std::process::Command) -> std::io::Result<()>,
    ) {
        let u = &mut self.updates;
        if self.dialog != Some(Dialog::Settings) || self.tab != "App" {
            u.confirm = false;
        }
        if u.startup && crate::network::status().is_ok() {
            u.startup = false;
            // Match the old app. A check can offer an update, but only the
            // user's auto-update preference can start a background download.
            if u.current.is_some() && u.task.is_none() && u.ready.is_none() && u.available.is_none()
            {
                u.start(self.root.clone(), true);
            }
        }
        if let Some(task) = &u.task {
            ctx.request_repaint_after(Duration::from_millis(100));
            let result = match task.result.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("The update stopped.".into()),
            };
            let downloading = task.percent.is_some();
            u.task = None;
            match result {
                Err(e) => {
                    if !u.automatic || downloading || self.profiles.auto_updates {
                        self.notice = e;
                    }
                }
                Ok(Event::Checked(None)) => {}
                Ok(Event::Checked(Some(a))) => {
                    u.dismissed = false;
                    u.available = Some(a);
                    if u.automatic && self.profiles.auto_updates {
                        u.start(self.root.clone(), true);
                    }
                }
                Ok(Event::Ready(path)) => u.ready = Some(path),
            }
        }
        if u.automatic && !self.profiles.auto_updates && u.ready.take().is_some() {
            self.notice = "Automatic update cancelled.".into();
        }
        // Leave open editors, room sessions and playback transitions alone.
        let can_restart = self.dialog.is_none()
            || (!u.automatic && self.dialog == Some(Dialog::Settings) && self.tab == "App");
        if u.ready.is_some()
            && can_restart
            && self.playing.is_none()
            && self.source_switch.is_none()
            && !self.unfinished_downloads()
            && !self.together.connecting()
            && !self.together.connected()
            && self.waiting.is_none()
            && !self.switching_episode()
        {
            if self.dirty {
                self.save();
                if self.dirty {
                    self.updates.ready = None;
                    self.notice = "Could not save changes. Update stopped.".into();
                    return;
                }
            }
            if let Some(ready) = self.updates.ready.take() {
                let mut cmd = catalog::command(&ready.path);
                cmd.args(["/S", "--updated", "--force-run"]);
                match launch(&mut cmd) {
                    Ok(()) => self.exit_nen(ctx),
                    Err(e) => self.notice = e.to_string(),
                }
            }
        }
    }

    pub(super) fn auto_updates_switch(&mut self, ui: &mut Ui) {
        let mut enabled = self.profiles.auto_updates;
        if self.updates.current.is_none() {
            ui.add_enabled_ui(false, |ui| {
                dialogs::switch(ui, "Automatic updates", &mut enabled)
            })
            .response
            .on_hover_text("Available after installing Nen.");
            return;
        }
        if dialogs::switch(ui, "Automatic updates", &mut enabled) {
            let mut next = self.profiles.clone();
            next.auto_updates = enabled;
            self.dirty = true;
            self.save();
            if !self.dirty {
                match next.save(&self.root) {
                    Ok(()) => self.profiles = next,
                    Err(e) => self.notice = e.to_string(),
                }
            }
        }
    }

    pub(super) fn update_actions(&mut self, ui: &mut Ui) {
        let downloading = self.unfinished_downloads();
        let u = &mut self.updates;
        let active = u.installed && u.task.is_none() && u.ready.is_none();
        let disabled_reason = if u.installed {
            "Wait for the current update to finish."
        } else {
            "Available after installing Nen."
        };
        ui.spacing_mut().interact_size.y = 36.;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 15.;
            if uninstall_button(ui, active && !downloading)
                .on_disabled_hover_text(if downloading {
                    "Finish or cancel downloads first."
                } else {
                    disabled_reason
                })
                .clicked()
            {
                u.confirm = true;
            }
            let label = if u.task.as_ref().is_some_and(|t| t.percent.is_none()) {
                "Checking…"
            } else if u.task.is_some() || u.ready.is_some() {
                "Updating…"
            } else if u.available.is_some() {
                "Update now"
            } else {
                "Check for updates"
            };
            if ui
                .add_enabled(
                    active && u.current.is_some(),
                    egui::Button::new(label).min_size(egui::vec2(137., 36.)),
                )
                .on_disabled_hover_text(if u.current.is_some() {
                    disabled_reason
                } else {
                    "Available after installing Nen."
                })
                .clicked()
            {
                u.start(self.root.clone(), false);
                ui.ctx().request_repaint();
            }
        });
    }
}
