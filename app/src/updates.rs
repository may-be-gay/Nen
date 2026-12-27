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

#[cfg(test)]
mod settings_tests {
    use super::*;
    use crate::{
        app::chrome,
        library::{Library, Profiles},
    };
    use egui::{Event, Key, Modifiers, Pos2, Rect, vec2};

    // Render Settings alone. No update tick, browser, provider or installer.
    fn settings(root: &Path, tab: &'static str) -> (App, Context) {
        let mut app = App::initial(
            root.to_owned(),
            fs::File::create(root.join("test.lock")).unwrap(),
            Library::default(),
            Profiles::read(root).unwrap(),
            0,
        );
        app.updates = Updates::default();
        app.dialog = Some(Dialog::Settings);
        app.tab = tab;
        let ctx = Context::default();
        chrome::fonts(&ctx);
        (app, ctx)
    }

    fn frame(app: &mut App, ctx: &Context, events: Vec<Event>) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 900.))),
                events,
                ..Default::default()
            },
            |ctx| app.show_dialog(ctx, Dialog::Settings),
        )
    }

    fn label(app: &mut App, ctx: &Context, name: &str) -> Pos2 {
        for _ in 0..3 {
            frame(app, ctx, vec![]);
        }
        frame(app, ctx, vec![])
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text() == name
                {
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("Missing Settings label {name}"))
    }

    fn click(app: &mut App, ctx: &Context, pos: Pos2) {
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    }

    fn key(app: &mut App, ctx: &Context, key: Key) {
        frame(
            app,
            ctx,
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
    }

    fn checked(app: &mut App, event: super::Event) {
        let (tx, rx) = mpsc::channel();
        app.updates.task = Some(rx);
        tx.send(Ok(event)).unwrap();
    }

    fn staged(root: &Path) -> Ready {
        let path = root.join("setup-test.txt");
        let _file = fs::File::create(&path).unwrap();
        Ready { path, _file }
    }

    #[test]
    fn settings_display_commit_and_offer_the_update_without_auto_installing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        let short = COMMIT.get(..7).unwrap_or("dev");
        label(&mut app, &ctx, &format!("Nen · Build {short} (local)"));
        app.updates.current = Some(serde_json::json!({"run":1}));
        app.updates.installed = true;
        label(&mut app, &ctx, &format!("Nen · Build {short}"));
        label(&mut app, &ctx, "Check for updates");
        app.updates.automatic = true;
        app.profiles.auto_updates = false;
        app.dialog = None;
        checked(
            &mut app,
            super::Event::Checked(Some(Release {
                commit: "1".repeat(40),
                run: 2,
                previous_run: 1,
                bytes: 2048,
                digest: "2".repeat(64),
            })),
        );
        app.update_tick_with(&ctx, |_| panic!("Started an unrequested update"));
        assert!(app.updates.available.is_some() && app.updates.task.is_none());
        assert!(app.notice.contains("Settings > App"));
        app.dialog = Some(Dialog::Settings);
        label(&mut app, &ctx, "Update now");
    }

    #[test]
    fn update_waits_for_notes_and_downloads_and_saves_before_restart() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        app.profiles.auto_updates = true;
        app.updates.automatic = true;
        let anime = crate::library::Anime {
            id: 21,
            title: "Test".into(),
            episodes: 2,
            ..Default::default()
        };
        app.dialog = None;
        app.open_note(&anime, 1);
        assert_eq!(app.dialog, Some(Dialog::Watch));
        checked(&mut app, super::Event::Ready(staged(dir.path())));
        app.update_tick_with(&ctx, |_| panic!("Interrupted a note"));
        assert!(app.updates.ready.is_some());
        app.dialog = None;
        app.lib.download_folder = Some(downloads.path().to_owned());
        app.lib.manual_source = false;
        assert!(downloads.path().is_absolute() && downloads.path().is_dir());
        app.download_episode(&anime, 1);
        assert!(app.unfinished_downloads());
        app.update_tick_with(&ctx, |_| panic!("Interrupted a queued download"));
        assert!(app.updates.ready.is_some());
        app.downloads = Default::default();
        app.lib.seek_seconds = 31;
        app.dirty = true;
        let mut launched = false;
        app.update_tick_with(&ctx, |cmd| {
            let saved = Library::read(&Profiles::path(dir.path(), 0)).unwrap();
            assert_eq!(saved.seek_seconds, 31);
            assert_eq!(cmd.get_program(), dir.path().join("setup-test.txt"));
            assert!(cmd.get_args().eq(["/S", "--updated", "--force-run"]));
            launched = true;
            Ok(())
        });
        assert!(launched && app.updates.ready.is_none() && !app.dirty);
    }

    #[test]
    fn cancelling_automatic_updates_or_failing_to_save_prevents_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        app.updates.automatic = true;
        app.profiles.auto_updates = false;
        checked(&mut app, super::Event::Ready(staged(dir.path())));
        app.update_tick_with(&ctx, |_| panic!("Auto updates were disabled"));
        assert!(app.updates.ready.is_none() && app.updates.message.contains("cancelled"));
        app.updates.automatic = false;
        app.root = dir.path().join("file");
        fs::write(&app.root, b"not a directory").unwrap();
        app.dirty = true;
        checked(&mut app, super::Event::Ready(staged(dir.path())));
        app.update_tick_with(&ctx, |_| panic!("The save failed"));
        assert!(app.dirty && app.updates.ready.is_none());
        assert!(app.updates.message.contains("Could not save"));
    }

    #[test]
    #[ignore = "Requires bundled mpv and ffmpeg. Creates silent video and uses a hidden window."]
    fn pending_update_does_not_interrupt_real_playback() {
        use crate::app::{
            Item,
            edition::tests::{live_player, wait_for},
        };
        let dir = tempfile::tempdir().unwrap();
        let (_window, ctx, mut app) = live_player(dir.path(), 21);
        let clip = dir.path().join("test.mkv");
        assert!(
            catalog::command("ffmpeg.exe")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=teal:s=320x180:r=12",
                    "-t",
                    "15",
                    "-c:v",
                    "mpeg4"
                ])
                .arg(&clip)
                .status()
                .unwrap()
                .success()
        );
        app.play(Item::Local(clip.clone()), clip.as_os_str());
        wait_for(&mut app, &ctx, "test clip", |a| {
            a.playing
                .as_ref()
                .is_some_and(|p| p.video_ready && p.window_ready && p.position > 0.1)
        });
        assert!(app.dialog.is_none());
        checked(&mut app, super::Event::Ready(staged(dir.path())));
        app.update_tick_with(&ctx, |_| panic!("Interrupted playback"));
        assert!(app.updates.ready.is_some() && app.playing.is_some());
    }

    #[test]
    fn choose_network_and_pin_ip_then_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        app.network.example_device();
        for text in ["Any interface", "Example VPN", "All addresses", "192.0.2.7"] {
            let button = label(&mut app, &ctx, text);
            click(&mut app, &ctx, button);
        }
        label(&mut app, &ctx, "192.0.2.7");
        label(&mut app, &ctx, "Apply");
        assert!(app.profiles.network.is_none());
        let cancel = label(&mut app, &ctx, "Cancel");
        click(&mut app, &ctx, cancel);
        label(&mut app, &ctx, "Any interface");
        assert!(Profiles::read(dir.path()).unwrap().network.is_none());
    }

    #[test]
    #[ignore = "Run alone. Applies a missing test adapter to this process."]
    fn confirm_unavailable_vpn_is_saved_and_stays_selected() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        app.network.example_device();
        for text in [
            "Any interface",
            "Example VPN",
            "All addresses",
            "2001:db8::10",
            "Apply",
        ] {
            let button = label(&mut app, &ctx, text);
            click(&mut app, &ctx, button);
        }
        app.network_tick(&ctx);
        let binding = Profiles::read(dir.path()).unwrap().network.unwrap();
        assert_eq!(binding.address.unwrap().to_string(), "2001:db8::10");
        assert_eq!(binding.name, "Example VPN");
        assert!(crate::network::access().is_err());
        drop(app);
        let (mut app, ctx) = settings(dir.path(), "App");
        app.open_dialog(Dialog::Settings);
        label(&mut app, &ctx, "2001:db8::10 · Unavailable");
        assert!(crate::network::access().is_err());
        crate::network::initialize(&ctx, None);
    }

    #[test]
    fn spoiler_help_only_appears_when_hovering_the_switch_or_label() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        ctx.style_mut(|style| {
            style.interaction.tooltip_delay = 0.;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let row = label(&mut app, &ctx, "Spoiler protection");
        let next = label(&mut app, &ctx, "Private session");
        let toggle = frame(&mut app, &ctx, vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Circle(c) if (c.center.y - row.y).abs() < 1. => Some(c.center),
                _ => None,
            })
            .expect("Spoiler protection switch");
        let mut shows_help = |pos| {
            frame(&mut app, &ctx, vec![Event::PointerMoved(pos)]);
            // egui measures the tooltip before painting it.
            frame(&mut app, &ctx, vec![]);
            frame(&mut app, &ctx, vec![]).shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("Hide unwatched episode titles"))
            })
        };
        assert!(!shows_help(next));
        assert!(shows_help(row));
        assert!(!shows_help(next));
        assert!(shows_help(toggle));
        assert!(!app.lib.spoiler_protection);
    }

    #[test]
    fn resume_and_spoiler_controls_save_in_the_active_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        let button = label(&mut app, &ctx, "Spoiler protection");
        click(&mut app, &ctx, button);
        assert!(app.lib.spoiler_protection);
        let player = label(&mut app, &ctx, "Player");
        click(&mut app, &ctx, player);
        // The dialog scrolls on small windows. Move the second stepper
        // into view before sending a pointer click.
        let seek = label(&mut app, &ctx, "Arrow key seek interval");
        frame(
            &mut app,
            &ctx,
            vec![
                Event::PointerMoved(seek),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -200.),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        for _ in 0..24 {
            frame(&mut app, &ctx, vec![]);
        }
        label(&mut app, &ctx, "Rewind on resume");
        let center = label(&mut app, &ctx, "0 s");
        click(&mut app, &ctx, center + vec2(54., 0.));
        app.save();
        let saved = Library::read(&Profiles::path(dir.path(), 0)).unwrap();
        assert!(saved.spoiler_protection);
        assert_eq!(saved.player.resume(12.), 11.);
    }

    #[test]
    fn change_shortcut_and_escape_without_dismissing_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "Shortcuts");
        let pause = label(&mut app, &ctx, "Space");
        click(&mut app, &ctx, pause);
        key(&mut app, &ctx, Key::J);
        assert_eq!(app.lib.player.binding("pause"), 74);
        let pause = label(&mut app, &ctx, "J");
        click(&mut app, &ctx, pause);
        key(&mut app, &ctx, Key::Escape);
        assert!(app.dialog == Some(Dialog::Settings));
        assert_eq!(app.lib.player.binding("pause"), 74);
        app.save();
        let saved = Library::read(&Profiles::path(dir.path(), 0)).unwrap();
        assert_eq!(saved.player.binding("pause"), 74);
    }

    #[test]
    fn shortcut_groups_show_every_action_and_allow_move_clear_and_restore() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "Shortcuts");
        let play = label(&mut app, &ctx, "Playback");
        let volume = label(&mut app, &ctx, "Volume and speed");
        let menus = label(&mut app, &ctx, "Menus");
        let capture = label(&mut app, &ctx, "Window and capture");
        assert!(play.x < volume.x && play.y < menus.y && menus.x < capture.x);
        assert!((menus.y - capture.y).abs() < 1.);
        let output = frame(&mut app, &ctx, vec![]);
        for &(_, name, _) in crate::options::ACTIONS {
            let shown = output.shapes.iter().filter(|s| {
                matches!(&s.shape, egui::Shape::Text(t) if t.galley.text()==name && s.clip_rect.contains(t.pos))
            }).count();
            assert_eq!(shown, 1, "{name}");
        }
        let pause = label(&mut app, &ctx, "Space");
        click(&mut app, &ctx, pause);
        key(&mut app, &ctx, Key::M);
        assert_eq!(app.lib.player.binding("pause"), 77);
        assert_eq!(app.lib.player.binding("mute"), 0);
        click(&mut app, &ctx, pause + vec2(54., 0.));
        assert_eq!(app.lib.player.binding("pause"), 0);
        let reset = label(&mut app, &ctx, "Restore defaults");
        click(&mut app, &ctx, reset);
        assert!(app.lib.player.shortcuts.is_empty());
        assert_eq!(app.lib.player.binding("pause"), 32);
        assert_eq!(app.lib.player.binding("mute"), 77);
    }

    #[test]
    fn player_speed_slider_defaults_on_and_can_be_hidden_for_this_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "Player");
        assert!(app.lib.speed_slider);
        let pos = label(&mut app, &ctx, "Show playback speed slider");
        click(&mut app, &ctx, pos);
        assert!(app.dirty);
        app.save();
        let saved = Library::read(&Profiles::path(dir.path(), 0)).unwrap();
        assert!(!saved.speed_slider);
    }

    #[test]
    fn player_seek_interval_buttons_save_the_selected_value() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "Player");
        label(&mut app, &ctx, "Arrow key seek interval");
        let center = label(&mut app, &ctx, "5 s");
        click(&mut app, &ctx, center + vec2(54., 0.));
        assert!(app.dirty);
        assert_eq!(app.lib.seek_seconds, 6);
        let center = label(&mut app, &ctx, "6 s");
        click(&mut app, &ctx, center - vec2(54., 0.));
        assert_eq!(app.lib.seek_seconds, 5);
        click(&mut app, &ctx, center - vec2(54., 0.));
        app.save();
        assert_eq!(
            Library::read(&Profiles::path(dir.path(), 0))
                .unwrap()
                .seek_seconds,
            4
        );
    }

    #[test]
    fn tab_skips_the_scroll_area_when_quality_choices_are_expanded() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        app.quality_open = true;
        let player = label(&mut app, &ctx, "Player");
        click(&mut app, &ctx, player);
        label(&mut app, &ctx, "2160p (4K)");
        key(&mut app, &ctx, Key::Tab);
        key(&mut app, &ctx, Key::Space);
        label(&mut app, &ctx, "Use file default");
    }

    #[test]
    fn tab_moves_from_the_active_section_to_its_first_control() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        let player = label(&mut app, &ctx, "Player");
        click(&mut app, &ctx, player);
        label(&mut app, &ctx, "Preferred audio");
        key(&mut app, &ctx, Key::Tab);
        key(&mut app, &ctx, Key::Space);
        assert_eq!(app.tab, "Player");
        label(&mut app, &ctx, "Use file default");
        key(&mut app, &ctx, Key::End);
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.lib.audio, "hin");
        let quality = label(&mut app, &ctx, "Preferred quality");
        click(&mut app, &ctx, quality + vec2(0., 44.));
        assert!(app.quality_open);
        key(&mut app, &ctx, Key::Escape);
        assert!(app.dialog.is_none());
        app.open_dialog(Dialog::Settings);
        assert!(!app.quality_open);
        assert_eq!(app.lib.audio, "hin");
    }

    #[test]
    fn local_file_sources_have_one_separator_between_rows() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "Local files");
        app.lib.folders = vec![dir.path().join("First"), dir.path().join("Second")];
        let first = label(&mut app, &ctx, "First");
        let second = label(&mut app, &ctx, "Second");
        let spacing = second.y - first.y;
        assert!((spacing - 107.).abs() < 3., "source spacing {spacing}");
    }

    #[test]
    fn account_rows_and_profile_editor_follow_settings_navigation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "Account");
        let new = label(&mut app, &ctx, "New profile");
        let panel = ctx
            .memory(|m| m.area_rect(egui::Id::new(("dialog", Dialog::Settings))))
            .unwrap();
        for (text, center_y) in [
            ("Rename", 155.),
            ("Connect AniList", 327.),
            ("Connect MyAnimeList", 440.),
            ("Clear watch history", 553.),
        ] {
            let y = label(&mut app, &ctx, text).y - panel.top();
            assert!((y - center_y).abs() < 3., "{text} row at {y}");
        }
        click(&mut app, &ctx, new);
        label(&mut app, &ctx, "Create");
        frame(&mut app, &ctx, vec![Event::Text("  Weekend  ".into())]);
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.profiles.names[&1], "Weekend");
        assert_eq!(app.profiles.active, 0);
        let rename = label(&mut app, &ctx, "Rename");
        click(&mut app, &ctx, rename);
        label(&mut app, &ctx, "Save");
        frame(&mut app, &ctx, vec![Event::Text("Discard me".into())]);
        assert_eq!(app.profile_name.as_deref(), Some("Discard me"));
        key(&mut app, &ctx, Key::Escape);
        assert!(app.dialog == Some(Dialog::Settings) && app.profile_name.is_none());
        assert_eq!(app.profiles.names[&0], "Default");
        let delete = label(&mut app, &ctx, "Delete");
        click(&mut app, &ctx, delete);
        label(&mut app, &ctx, "Delete the Weekend profile?");
        let cancel = label(&mut app, &ctx, "Cancel");
        click(&mut app, &ctx, cancel);
        assert!(app.delete_profile.is_none() && app.dialog == Some(Dialog::Settings));
        let delete = label(&mut app, &ctx, "Delete");
        click(&mut app, &ctx, delete);
        label(&mut app, &ctx, "Delete the Weekend profile?");
        click(&mut app, &ctx, Pos2::new(1230., 450.));
        assert!(app.delete_profile.is_none() && app.dialog == Some(Dialog::Settings));
        assert_eq!(app.tab, "Account");
        assert_eq!(Profiles::read(dir.path()).unwrap().names.len(), 2);
    }

    #[test]
    fn uninstall_prompt_requires_explicit_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ctx) = settings(dir.path(), "App");
        let uninstall = label(&mut app, &ctx, "Uninstall");
        click(&mut app, &ctx, uninstall);
        assert!(!app.updates.confirm);
        app.updates.installed = true;
        let uninstall = label(&mut app, &ctx, "Uninstall");
        click(&mut app, &ctx, uninstall);
        app.updates.installed = false;
        assert!(app.updates.confirm);
        label(&mut app, &ctx, "Uninstall Nen?");
        click(&mut app, &ctx, Pos2::new(10., 10.));
        assert!(app.dialog == Some(Dialog::Settings) && !app.updates.confirm);
        assert_eq!(app.tab, "App");
        app.updates.confirm = true;
        let cancel = label(&mut app, &ctx, "Cancel");
        click(&mut app, &ctx, cancel);
        assert!(app.dialog == Some(Dialog::Settings) && !app.updates.confirm);
        assert_eq!(app.tab, "App");
        app.updates.confirm = true;
        label(&mut app, &ctx, "Cancel");
        key(&mut app, &ctx, Key::Escape);
        assert!(app.dialog.is_none() && !app.updates.confirm);
    }
}

#[test]
#[ignore = "Reads the public release metadata and a bounded installer range. Never runs setup."]
fn live_public_release_is_readable_without_an_actions_archive() {
    let release = github("releases/tags/latest").unwrap();
    let asset = release["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == SETUP)
        .unwrap();
    assert_eq!(asset["browser_download_url"], RELEASE_URL);
    assert_eq!(asset["state"], "uploaded");
    let header = read_header().unwrap();
    assert_eq!(header.len() as u64, HEADER_BYTES);
    assert!(header.starts_with(b"MZ"));
    // The pre-Rust installer has no build stamp.
    println!(
        "Public installer header: {} bytes, stamp {:?}",
        header.len(),
        build_stamp(&header)
    );
}

#[test]
#[ignore = "Needs a packaged installer. Never starts setup."]
fn verify_packaged_update_while_locked() {
    use sha2::{Digest, Sha256};
    let target = std::env::var_os("NEN_TEST_TARGET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"));
    let exe = target.join("installer").join(SETUP).canonicalize().unwrap();
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let marker: Value = serde_json::from_slice(
        &fs::read(target.join("installer-project/payload/installed.txt")).unwrap(),
    )
    .unwrap();
    assert_eq!(marker["commit"], COMMIT);
    let run = marker["run"].as_u64().unwrap();
    let file = fs::read(&exe).unwrap();
    assert_eq!(
        build_stamp(&file[..HEADER_BYTES as usize]),
        Some((COMMIT.to_owned(), run)),
        "The installer build stamp must be available in a range request"
    );
    let digest = Sha256::digest(&file)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let release = Release {
        commit: COMMIT.to_string(),
        run,
        previous_run: run.saturating_sub(1),
        bytes: exe.metadata().unwrap().len(),
        digest,
    };
    let checked = verify(&release, &exe, &system);
    if run == 0 {
        assert!(checked.is_err(), "A local package is not a public update");
    } else {
        let _lock = checked.unwrap();
        // A second release between probing the file and downloading it cannot pass.
        let wrong_stamp = Release {
            run: run + 1,
            ..release
        };
        assert!(verify(&wrong_stamp, &exe, &system).is_err());
        assert!(fs::OpenOptions::new().write(true).open(exe).is_err());
    }
}

#[cfg(test)]
fn stamped_header(commit: &str, run: &str) -> Vec<u8> {
    let mut data = b"MZ".to_vec();
    data.extend(
        format!("Nen Rust {commit} {run}\0")
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    data.resize(HEADER_BYTES as usize, 0);
    data
}

#[test]
fn update_follows_the_installer_without_moving_the_tag() {
    use serde_json::json;
    let mut current = json!({"run":3,"commit":"1".repeat(40),"built":"2026-12-12T17:00:00Z"});
    let mut release = json!({"tag_name":"latest","draft":false,"prerelease":false,
        "target_commitish":current["commit"],"assets":[
        {"name":SETUP, "state":"uploaded","browser_download_url":RELEASE_URL,
         "size":42000000,"digest":format!("sha256:{}","a".repeat(64)),"updated_at":"2026-12-12T17:00:01Z"}
    ]});
    let next = || Ok(stamped_header(&"2".repeat(40), "4"));
    for run in [0, 3] {
        current["run"] = json!(run);
        let new = check(&current, &release, next).unwrap().unwrap();
        assert_eq!((new.previous_run, new.run, new.bytes), (run, 4, 42000000));
        assert_eq!(new.commit, "2".repeat(40));
        assert_eq!(new.digest, "a".repeat(64));
        let mut earlier = release.clone();
        earlier["assets"][0]["updated_at"] = json!("2026-12-12T16:59:59Z");
        assert!(
            check(&current, &earlier, || panic!("No probe needed"))
                .unwrap()
                .is_none()
        );
    }
    for (commit, run) in [("1", "5"), ("2", "3"), ("2", "2"), ("2", "0")] {
        assert!(
            check(&current, &release, || Ok(stamped_header(
                &commit.repeat(40),
                run
            )))
            .unwrap()
            .is_none()
        );
    }
    assert!(check(&current, &release, || Err("Unavailable".into())).is_err());
    assert!(check(&current, &release, || Ok(next().unwrap()[..250].to_vec())).is_err());
    assert!(check(&current, &release, || Ok(vec![0; HEADER_BYTES as usize])).is_err());
    for (field, value) in [
        ("name", json!("old.exe")),
        ("state", json!("open")),
        (
            "browser_download_url",
            json!("https://example.org/Nen-Setup.exe"),
        ),
        ("updated_at", json!("not a time")),
        ("size", json!(0)),
        ("size", json!(1_073_741_825)),
        ("digest", json!("bad")),
        ("digest", json!(format!("sha256:{}", "G".repeat(64)))),
    ] {
        let mut invalid = release.clone();
        invalid["assets"][0][field] = value;
        assert!(
            check(&current, &invalid, || panic!("Unexpected probe")).is_err(),
            "{field}"
        );
    }
    for field in ["draft", "prerelease"] {
        let mut invalid = release.clone();
        invalid[field] = json!(true);
        assert!(check(&current, &invalid, || panic!("Unexpected probe")).is_err());
    }
    release["tag_name"] = json!("dev");
    assert!(check(&current, &release, || panic!("Unexpected probe")).is_err());
}

#[test]
fn installer_probe_rejects_bad_or_conflicting_stamps() {
    let commit = "a".repeat(40);
    for v in [
        "",
        "03",
        "-1",
        "+3",
        "5x",
        "9223372036854775808",
        "18446744073709551616",
    ] {
        assert_eq!(build_stamp(&stamped_header(&commit, v)), None);
    }
    for c in [
        "a".repeat(39),
        "A".repeat(40),
        "g".repeat(40),
        "❌".repeat(40),
    ] {
        assert_eq!(build_stamp(&stamped_header(&c, "42")), None);
    }
    let mut bytes = stamped_header(&commit, "42");
    assert_eq!(build_stamp(&bytes[..104]), None);
    bytes[0] = 0;
    assert_eq!(build_stamp(&bytes), None);
    bytes[0] = b'M';
    bytes[1024..1152].copy_from_slice(&stamped_header(&commit, "43")[..128]);
    assert_eq!(build_stamp(&bytes), None);
}
