use super::{App, Context, Dialog, PathBuf, Ui, catalog, dialogs, egui, fs, mpsc, thread};
use catalog::Result;
use serde_json::Value;
use std::{path::Path, time::Duration};

const REPO: &str = "may-be-gay/Nen";
const COMMIT: &str = env!("NEN_BUILD_COMMIT");
const SETUP: &str = "Nen-Setup.exe";
const RELEASE_URL: &str =
    "https://github.com/may-be-gay/Nen/releases/download/latest/Nen-Setup.exe";

struct Release {
    commit: String,
    run: u64,
    previous_run: u64,
    bytes: u64,
    digest: String,
}
fn github(path: &str) -> Result<Value> {
    let url = format!("https://api.github.com/repos/{REPO}/{path}");
    let body = catalog::fetch(
        &url,
        None,
        &[
            "-H",
            "User-Agent: Nen",
            "-H",
            "Accept: application/vnd.github+json",
        ],
    )?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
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
// check the complete file against GitHub's digest and its Windows resources.
const HEADER_BYTES: u64 = 128 * 1024;
fn read_header() -> Result<Vec<u8>> {
    let mut data = catalog::fetch(
        RELEASE_URL,
        None,
        &[
            "--location",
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
    for pair in data[start..].chunks_exact(2).take(61) {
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

fn check(
    current: &Value,
    release: &Value,
    header: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Option<Release>> {
    let previous_run = current["run"].as_u64().ok_or("Missing build number.")?;
    if release["tag_name"] != "latest"
        || release["draft"] != false
        || release["prerelease"] != false
    {
        return Err("No public desktop release is available.".into());
    }
    let item = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|v| {
            v["name"] == SETUP
                && v["state"] == "uploaded"
                && v["browser_download_url"] == RELEASE_URL
        })
        .ok_or("The latest build download is unavailable.")?;
    let uploaded = utc_stamp(&item["updated_at"]).ok_or("Missing release time.")?;
    let built = utc_stamp(&current["built"]).ok_or("Missing build time.")?;
    if uploaded <= built {
        return Ok(None);
    }
    let digest = item["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("The update has no valid checksum.")?;
    let bytes = item["size"].as_u64().ok_or("Missing update size.")?;
    if !(1024..=1024 * 1024 * 1024).contains(&bytes) {
        return Err("The update size is invalid.".into());
    }
    let data = header()?;
    if data.len() as u64 != bytes.min(HEADER_BYTES) {
        return Err("Incomplete installer header.".into());
    }
    let (commit, run) = build_stamp(&data).ok_or("The installer has no valid Nen build stamp.")?;
    if current["commit"] == commit || run <= previous_run {
        return Ok(None);
    }
    Ok(Some(Release {
        commit,
        run,
        previous_run,
        bytes,
        digest: digest.to_owned(),
    }))
}

// Keep the verified file open without write or delete sharing while an update
// waits for playback or a download. Release the handle after setup has started.
struct Ready {
    path: PathBuf,
    _file: fs::File,
}

fn download(a: Release, root: &Path) -> Result<Ready> {
    let dir = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
    let exe = dir.path().join(SETUP);
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing Windows directory.")?)
        .join("System32");
    let mut command = catalog::command(system.join("curl.exe"));
    let _access = crate::network::curl(&mut command, RELEASE_URL)?;
    let result = command
        .args([
            "--fail",
            "--silent",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "15",
            "--max-time",
            "600",
            "--max-filesize",
            &a.bytes.to_string(),
            "--output",
        ])
        .arg(&exe)
        .arg(RELEASE_URL)
        .status()
        .map_err(|e| e.to_string())?;
    if !result.success() {
        return Err("Could not download the update.".into());
    }
    let path = root.join(SETUP);
    fs::rename(&exe, &path).map_err(|e| e.to_string())?;
    match verify(&a, &path, &system) {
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

enum Event {
    Checked(Option<Release>),
    Ready(Ready),
}
#[derive(Default)]
pub(super) struct Updates {
    installed: bool,
    current: Option<Value>,
    startup: bool,
    automatic: bool,
    task: Option<mpsc::Receiver<Result<Event>>>,
    available: Option<Release>,
    ready: Option<Ready>,
    message: String,
    confirm: bool,
}
impl Updates {
    pub(super) fn new() -> Self {
        let marker = std::env::current_exe()
            .ok()
            .map(|p| p.with_file_name("installed.txt"));
        let installed = marker
            .as_ref()
            .is_some_and(|p| p.is_file() && p.with_file_name("Uninstall Nen.exe").is_file())
            && std::env::var_os("NEN_RUST_DATA").is_none();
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
    pub(super) fn build_label(&self) -> String {
        let local = !self
            .current
            .as_ref()
            .is_some_and(|m| m["run"].as_u64().is_some_and(|v| v > 0));
        let short = COMMIT.get(..7).unwrap_or("dev");
        format!("Nen · Build {short}{}", if local { " (local)" } else { "" })
    }
    fn start(&mut self, root: PathBuf) {
        let Some(current) = self.current.clone() else {
            self.message = "This local build uses manual updates.".into();
            return;
        };
        let update = self.available.take();
        self.message = if update.is_some() {
            "Downloading update…"
        } else {
            "Checking for updates…"
        }
        .into();
        let (tx, rx) = mpsc::channel();
        self.task = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(match update {
                Some(a) => download(a, &root).map(Event::Ready),
                None => github("releases/tags/latest")
                    .and_then(|release| check(&current, &release, read_header))
                    .map(Event::Checked),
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

impl App {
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
                            self.updates.message =
                                "Uninstall is available after installing Nen.".into()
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
                u.automatic = true;
                u.start(self.root.clone());
            }
        }
        if let Some(task) = &u.task {
            ctx.request_repaint_after(Duration::from_millis(120));
            let result = match task.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("The update check stopped.".into()),
            };
            u.task = None;
            match result {
                Err(e) => u.message = e,
                Ok(Event::Checked(None)) => u.message = "You are on the latest build".into(),
                Ok(Event::Checked(Some(a))) => {
                    u.message = "New update available".into();
                    u.available = Some(a);
                    if u.automatic && self.profiles.auto_updates {
                        u.start(self.root.clone());
                    }
                }
                Ok(Event::Ready(path)) => {
                    u.message = "Update ready".into();
                    u.ready = Some(path);
                }
            }
            if u.automatic
                && (self.profiles.auto_updates || u.available.is_some())
                && self.playing.is_none()
                && self.waiting.is_none()
                && self.dialog.is_none()
                && !u.message.is_empty()
                && self.notice.is_empty()
            {
                if u.available.is_some() {
                    self.notice = "Update available in Settings > App.".into();
                } else {
                    self.notice.clone_from(&u.message);
                }
            }
        }
        if u.automatic && !self.profiles.auto_updates && u.ready.take().is_some() {
            u.message = "Automatic update cancelled.".into();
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
                    self.updates.message = "Could not save changes. Update stopped.".into();
                    return;
                }
            }
            if let Some(ready) = self.updates.ready.take() {
                let mut cmd = catalog::command(&ready.path);
                cmd.args(["/S", "--updated", "--force-run"]);
                match launch(&mut cmd) {
                    Ok(()) => self.exit_nen(ctx),
                    Err(e) => self.updates.message = e.to_string(),
                }
            }
        }
    }

    pub(super) fn auto_updates_switch(&mut self, ui: &mut Ui) {
        let mut enabled = self.profiles.auto_updates;
        if self.updates.current.is_none() {
            ui.add_enabled_ui(false, |ui| {
                dialogs::switch(ui, "Enable auto updates", &mut enabled)
            })
            .response
            .on_hover_text("Available after installing Nen.");
            return;
        }
        if dialogs::switch(ui, "Enable auto updates", &mut enabled) {
            let mut next = self.profiles.clone();
            next.auto_updates = enabled;
            self.dirty = true;
            self.save();
            if !self.dirty {
                match next.save(&self.root) {
                    Ok(()) => self.profiles = next,
                    Err(e) => self.updates.message = e.to_string(),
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
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 15.;
            ui.spacing_mut().interact_size.y = 36.;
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
            let label = if u.available.is_some() {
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
                u.automatic = false;
                u.start(self.root.clone());
            }
        });
        if !u.message.is_empty() {
            ui.weak(&u.message);
        }
    }
}
