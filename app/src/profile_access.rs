//! Optional in-app PIN. A guest gets a temporary data root and new channels.
//! PIN records are local to this Windows user and stay out of exported profiles.
use super::*;
use crate::library::Profiles;
use std::path::Path;
use tempfile::{NamedTempFile, TempDir};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HMAC_SHA256_ALG_HANDLE, BCryptDeriveKeyPBKDF2,
};

struct Guest {
    previous: Box<App>,
    data: Arc<TempDir>,
}

#[derive(Default)]
pub(super) struct Gate {
    locked: HashSet<u32>,
    target: Option<u32>,
    startup: bool,
    cancel: bool,
    first: String,
    again: String,
    error: &'static str,
    editing: Option<u32>,
    failures: u32,
    retry: Option<Instant>,
    work: Option<(u32, Action, mpsc::Receiver<Result<()>>)>,
    focus: bool,
    swap_guest: bool,
    guest: Option<Guest>,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Create,
    Unlock,
    Remove,
}

fn file(root: &Path, id: u32) -> PathBuf {
    root.join(format!("pin-{id}.bin"))
}
fn pin_valid(value: &str) -> bool {
    (4..=10).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_digit())
}
fn derive(pin: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let mut result = [0u8; 32];
    // Windows CNG, HMAC-SHA256. All slices stay alive for the duration of the call.
    let code = unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            pin.as_ptr(),
            pin.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            600_000,
            result.as_mut_ptr(),
            32,
            0,
        )
    };
    if code < 0 {
        Err("Windows could not process this PIN.".into())
    } else {
        Ok(result)
    }
}
fn apply_pin(path: &Path, pin: &str, action: Action) -> Result<()> {
    const ERROR: &str = "Could not access this PIN.";
    if !pin_valid(pin) {
        return Err("Use 4 to 10 digits.".into());
    }
    if action == Action::Create {
        use std::io::Write;
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).map_err(|_| ERROR)?;
        let hash = derive(pin, &salt)?;
        let bytes = accounts::protect(&[&salt[..], &hash[..]].concat(), true)?;
        let mut tmp = NamedTempFile::new_in(path.parent().ok_or(ERROR)?).map_err(|_| ERROR)?;
        tmp.write_all(&bytes).map_err(|_| ERROR)?;
        tmp.as_file().sync_all().map_err(|_| ERROR)?;
        tmp.persist_noclobber(path).map_err(|_| ERROR)?;
        return Ok(());
    }
    let meta = fs::symlink_metadata(path).map_err(|_| ERROR)?;
    if !meta.is_file() || crate::library::is_link(&meta) || meta.len() > 8192 {
        return Err(ERROR.into());
    }
    let data = accounts::protect(&fs::read(path).map_err(|_| ERROR)?, false)?;
    if data.len() != 48 {
        return Err(ERROR.into());
    }
    let hash = derive(pin, &data[..16])?;
    if !equal(&hash, &data[16..]) {
        return Err("Incorrect PIN.".into());
    }
    if action == Action::Remove {
        fs::remove_file(path).map_err(|_| ERROR)?;
    }
    Ok(())
}

fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (&l, &r)| diff | (l ^ r)) == 0
}

impl Gate {
    pub(super) fn load(root: &Path, profiles: &Profiles) -> Self {
        let locked: HashSet<_> = profiles
            .names
            .keys()
            .copied()
            .filter(|id| match fs::symlink_metadata(file(root, *id)) {
                Ok(_) => true,
                Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            })
            .collect();
        let target = locked.contains(&profiles.active).then_some(profiles.active);
        Self {
            locked,
            target,
            startup: target.is_some(),
            focus: true,
            ..Default::default()
        }
    }
    pub(super) fn protected(&self, id: u32) -> bool {
        self.locked.contains(&id)
    }
    // Workers may finish after guest mode closes. Keep the temporary root
    // alive until their final cache writes have completed.
    pub(super) fn guest_data(&self) -> Option<Arc<TempDir>> {
        self.guest.as_ref().map(|guest| guest.data.clone())
    }
    pub(super) fn is_guest(&self) -> bool {
        self.guest.is_some()
    }
    pub(super) fn locked(&self) -> bool {
        self.target.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.work.is_some() || self.swap_guest
    }
    fn clear(&mut self) {
        self.first.clear();
        self.again.clear();
        self.error = "";
        self.focus = true;
        self.editing = None;
    }
    fn ready(&self) -> bool {
        !self.busy() && self.retry.is_none_or(|t| Instant::now() >= t)
    }
    fn start(&mut self, ctx: &Context, root: &Path, id: u32, action: Action) {
        if !self.ready() {
            return;
        }
        if !pin_valid(&self.first) {
            self.error = "Use 4 to 10 digits.";
            return;
        }
        if action == Action::Create && self.first != self.again {
            self.error = "The PINs don’t match.";
            return;
        }
        let path = file(root, id);
        let pin = std::mem::take(&mut self.first);
        self.again.clear();
        self.error = "";
        let (tx, rx) = mpsc::channel();
        self.work = Some((id, action, rx));
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(apply_pin(&path, &pin, action));
            ctx.request_repaint();
        });
    }
    fn pin_field(&mut self, ui: &mut Ui, id: egui::Id, label: &str, first: bool) -> bool {
        let value = if first {
            &mut self.first
        } else {
            &mut self.again
        };
        let width = if self.target.is_some() {
            260.
        } else {
            ui.available_width()
        };
        let response = ui.add_enabled(
            self.work.is_none(),
            chrome::input(
                egui::TextEdit::singleline(value)
                    .id(id)
                    .hint_text(egui::RichText::new(label).weak())
                    .password(true)
                    .char_limit(10)
                    .desired_width(width)
                    .min_size(egui::vec2(0., 36.))
                    .margin(egui::Margin::symmetric(10, 8)),
            ),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, response.enabled(), label)
        });
        // A previous PIN must never return through the text editor's undo history.
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            state.clear_undoer();
            state.store(ui.ctx(), id);
        }
        if self.focus && first && response.enabled() {
            response.request_focus();
            response.scroll_to_me(None);
            self.focus = false;
        }
        if response.changed() {
            value.retain(|c| c.is_ascii_digit());
            self.error = "";
        }
        response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    }

    fn pin_fields(&mut self, ui: &mut Ui, new: bool) -> bool {
        let id = ui.id().with(("profile PIN", new));
        let enter = if new {
            let (next, enter) = if ui.available_width() >= 345. {
                ui.columns(2, |cols| {
                    (
                        self.pin_field(&mut cols[0], id, "New PIN (4 to 10 digits)", true),
                        self.pin_field(&mut cols[1], id.with(1), "Confirm PIN", false),
                    )
                })
            } else {
                (
                    self.pin_field(ui, id, "New PIN (4 to 10 digits)", true),
                    self.pin_field(ui, id.with(1), "Confirm PIN", false),
                )
            };
            if next {
                ui.memory_mut(|m| m.request_focus(id.with(1)));
            }
            enter
        } else {
            self.pin_field(ui, id, "PIN", true)
        };
        if let Some(left) = self
            .retry
            .and_then(|t| t.checked_duration_since(Instant::now()))
        {
            panels::caption(ui, format!("Try again in {} s", left.as_secs() + 1));
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        } else if !self.error.is_empty() {
            ui.label(self.error);
        }
        enter
    }
}

impl App {
    pub(super) fn lock_profile(&mut self, id: u32, cancel: bool) {
        if self.gate.busy() || self.profile_sync.block_switch() || !self.gate.protected(id) {
            return;
        }
        self.gate.clear();
        self.gate.target = Some(id);
        self.comments = Default::default();
        self.feedback = Default::default();
        self.gate.cancel = cancel;
        self.profile_sync = Default::default();
        self.dialog = None;
        self.phone = Default::default();
        self.group = Default::default();
        self.together = Default::default();
        self.discord = Default::default();
        self.share = Default::default();
        self.notice.clear();
    }
    fn can_pause_profile(&self) -> bool {
        !self.gate.busy()
            && !self.accounts.block_switch()
            && !self.profile_sync.block_switch()
            && !self.together.connecting()
            && !self.downloads.busy()
            && self.waiting.is_none()
            && self.playing.is_none()
            && self.transfer.is_none()
            && !self.updates.installing()
    }
    pub(super) fn pin_actions(&mut self, ui: &mut Ui) {
        let active = self.profiles.active;
        let protected = self.gate.protected(active);
        if protected
            && ui
                .add_enabled(self.can_pause_profile(), egui::Button::new("Lock now"))
                .on_disabled_hover_text("Finish playback, transfers or sync first.")
                .clicked()
        {
            self.lock_profile(active, false);
        }
        let label = if protected { "Remove PIN" } else { "Set PIN" };
        if ui
            .add_enabled(!self.gate.busy(), egui::Button::new(label))
            .on_hover_text("The PIN protects this profile inside Nen only.")
            .clicked()
        {
            self.gate.clear();
            self.profile_name = None;
            self.gate.editing = Some(active);
        }
    }

    pub(super) fn pin_editor(&mut self, ui: &mut Ui) -> bool {
        let active = self.profiles.active;
        if self.gate.editing != Some(active) {
            return false;
        }
        ui.add_space(11.);
        let protected = self.gate.protected(active);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
            let heading = if protected {
                "Remove profile PIN"
            } else {
                "Set profile PIN"
            };
            ui.label(egui::RichText::new(heading).font(chrome::bold(13.)));
            let enter = self.gate.pin_fields(ui, !protected);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 36.),
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    let label = if protected { "Remove PIN" } else { "Save PIN" };
                    if ui
                        .add_enabled(self.gate.ready(), accounts::account_button(ui, label, true))
                        .clicked()
                        || enter
                    {
                        self.gate.start(
                            ui.ctx(),
                            &self.root,
                            active,
                            if protected {
                                Action::Remove
                            } else {
                                Action::Create
                            },
                        );
                    }
                    if ui
                        .add_enabled(!self.gate.busy(), egui::Button::new("Cancel"))
                        .clicked()
                    {
                        self.gate.clear();
                    }
                },
            );
        });
        true
    }

    pub(super) fn guest_action(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(
                self.can_pause_profile(),
                egui::Button::new("Start guest session").frame(false),
            )
            .on_hover_text("Guest activity is removed when the session ends.")
            .on_disabled_hover_text("Finish playback, transfers or sync first.")
            .clicked()
        {
            self.gate.swap_guest = true;
        }
    }

    fn switch_guest(&mut self, ctx: &Context) -> std::io::Result<()> {
        self.gate.swap_guest = false;
        if !self.can_pause_profile() {
            return Err(std::io::Error::other(
                "Finish active transfers or sync first.",
            ));
        }
        if let Some(guest) = self.gate.guest.take() {
            let mut previous = *guest.previous;
            previous.gate.clear();
            if previous.gate.protected(previous.profiles.active) {
                previous.lock_profile(previous.profiles.active, false);
            }
            previous.last_light = None;
            ctx.set_zoom_factor(chrome::scale(previous.profiles.zoom_steps));
            *self = previous;
        } else {
            if self.dirty {
                self.lib
                    .save(&Profiles::path(&self.root, self.profiles.active))?;
                self.dirty = false;
            }
            let temp = tempfile::Builder::new().prefix("nen-guest-").tempdir()?;
            let root = temp.path().to_owned();
            let mut profiles = Profiles::read(&root)?;
            profiles.network = self.profiles.network.clone();
            profiles.zoom_steps = self.profiles.zoom_steps;
            profiles.names.insert(0, "Guest".into());
            profiles.auto_updates = false;
            let lib = Library {
                private: true,
                system_theme: self.lib.system_theme,
                light: self.lib.light,
                discord_presence: false,
                ..Library::default()
            };
            let mut guest =
                Self::initial(root, self._lock.try_clone()?, lib, profiles, self.parent);
            guest.repaint = ctx.clone();
            guest.updates = Default::default();
            // This index contains only public title metadata. Never reuse
            // the previous profile's library, suggestions or work channels.
            guest.offline = self.offline.clone();
            self.gate.clear();
            self.dialog = None;
            self.group = Default::default();
            self.phone = Default::default();
            self.discord = Default::default();
            self.notice.clear();
            self.comments = Default::default();
            self.feedback = Default::default();
            let original = std::mem::replace(self, guest);
            self.gate.guest = Some(Guest {
                previous: Box::new(original),
                data: Arc::new(temp),
            });
            self.refresh_home(ctx);
            self.notice = "Guest session · Leave in Settings".into();
        }
        chrome::clear_profile_data(ctx);
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn guest_settings(&mut self, ui: &mut Ui) {
        settings_search::anchor(ui, "guest");
        panels::heading(ui, "Guest session");
        panels::caption(ui, "Nen removes this session’s data when you leave.");
        let ready = self.can_pause_profile();
        if ui
            .add_enabled(ready, egui::Button::new("End guest session"))
            .clicked()
        {
            self.gate.swap_guest = true;
        }
        if !ready {
            panels::caption(ui, "Finish playback and transfers first.");
        }
        ui.add_space(12.);
    }
    pub(super) fn window_data_root(&self) -> &Path {
        self.gate
            .guest
            .as_ref()
            .map_or(self.root.as_path(), |g| g.previous.root.as_path())
    }

    fn unlock(&mut self, ctx: &Context, id: u32) {
        if self.profiles.active != id {
            if self.change_profile(ctx, id).is_err() {
                self.gate.error = "Could not switch profiles.";
                return;
            }
        } else if self.gate.startup {
            self.start_profile(ctx, true);
        }
        self.gate.target = None;
        self.gate.startup = false;
        self.gate.clear();
        self.dialog = None;
        ctx.request_repaint();
    }

    fn gate_response(&mut self, ctx: &Context) {
        let Some((id, action, rx)) = &self.gate.work else {
            return;
        };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(r) => r,
            Err(_) => Err("PIN check stopped.".into()),
        };
        let (id, action) = (*id, *action);
        self.gate.work = None;
        if let Err(error) = result {
            self.gate.error = if error == "Incorrect PIN." {
                "Incorrect PIN."
            } else {
                "Could not update or verify the PIN."
            };
            self.gate.focus = true;
            self.gate.failures = self.gate.failures.saturating_add(1);
            if self.gate.failures >= 3 {
                self.gate.retry = Some(Instant::now() + Duration::from_secs(10));
            }
            return;
        }
        self.gate.failures = 0;
        self.gate.retry = None;
        self.gate.clear();
        match action {
            Action::Create => {
                self.gate.locked.insert(id);
                self.notice = "Profile PIN set.".into();
            }
            Action::Remove => {
                self.gate.locked.remove(&id);
                self.notice = "Profile PIN removed.".into();
            }
            Action::Unlock => self.unlock(ctx, id),
        }
    }
    pub(super) fn access_screen(&mut self, ctx: &Context) -> bool {
        if let Some(id) = self.gate.editing
            && (id != self.profiles.active
                || self.dialog != Some(Dialog::Settings)
                || self.tab != "Account"
                || self.accounts.page != accounts::AccountPage::Profiles
                || self.profile_name.is_some()
                || !self.find_setting.query.trim().is_empty())
        {
            self.gate.clear();
        }
        self.gate_response(ctx);
        if self.gate.swap_guest {
            if let Err(e) = self.switch_guest(ctx) {
                self.notice = e.to_string();
            }
            ctx.request_repaint();
            return true;
        }
        let Some(id) = self.gate.target else {
            return false;
        };
        let mut next = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            chrome::vertical_scroll().show(ui, |ui| {
                ui.add_space((ui.available_height() * 0.5 - 146.).max(18.));
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 12.;
                    ui.spacing_mut().button_padding = egui::vec2(14., 8.);
                    let label = self.profiles.names.get(&id).map_or("Nen", String::as_str);
                    ui.label(egui::RichText::new(label).font(chrome::bold(23.)));
                    let enter = self.gate.pin_fields(ui, false);
                    if ui
                        .add_enabled(
                            self.gate.ready(),
                            accounts::account_button(ui, "Unlock profile", true)
                                .min_size(egui::vec2(160., 37.)),
                        )
                        .clicked()
                        || enter
                    {
                        self.gate.start(ctx, &self.root, id, Action::Unlock);
                    }
                    if self.gate.busy() {
                        return;
                    }
                    if self.gate.cancel {
                        if ui.button("Cancel").clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            self.gate.clear();
                            self.gate.target = None;
                        }
                    } else {
                        if self.profiles.names.len() > 1 {
                            let key = ui.id().with("switch locked profile");
                            let mut open = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
                            if chrome::disclosure(ui, "Switch profile", "Switch profile", open) {
                                open = !open;
                                ui.data_mut(|d| d.insert_temp(key, open));
                            }
                            if open {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(280., 0.),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.;
                                        for (&k, name) in &self.profiles.names {
                                            if k == id {
                                                continue;
                                            }
                                            let detail = if self.gate.protected(k) {
                                                "PIN required"
                                            } else {
                                                ""
                                            };
                                            if panels::choice(ui, name, detail) {
                                                next = Some(k);
                                                ui.data_mut(|d| d.remove::<bool>(key));
                                            }
                                        }
                                    },
                                );
                            }
                        }
                        if chrome::quiet_button(ui, "Start guest session", false) {
                            self.gate.swap_guest = true;
                        }
                    }
                });
            });
        });
        if let Some(other) = next {
            if self.gate.protected(other) {
                self.gate.clear();
                self.gate.target = Some(other);
            } else {
                self.unlock(ctx, other);
            }
        }
        true
    }
}
