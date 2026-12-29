//! An invited group can share one bookmark and timed notes across sessions.
//! Only the invitation is stored on this PC. It is outside the profile export.
use super::together::{
    WatchPoint,
    session::{Connection, Event},
};
use super::*;
use egui::{RichText, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Default, Serialize, Deserialize)]
struct Access {
    code: String,
    owner: Option<String>,
}
fn valid_code(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

impl Access {
    fn load(path: &Path) -> Option<Self> {
        if !fs::metadata(path).ok().is_some_and(|p| p.len() <= 8192) {
            return None;
        }
        let bytes = accounts::protect(&fs::read(path).ok()?, false).ok()?;
        let access: Self = serde_json::from_slice(&bytes).ok()?;
        (valid_code(&access.code) && access.owner.as_deref().is_none_or(valid_code))
            .then_some(access)
    }
    fn save(&self, path: &Path) -> bool {
        let Ok(bytes) = serde_json::to_vec(self) else {
            return false;
        };
        let Ok(wrapped) = accounts::protect(&bytes, true) else {
            return false;
        };
        let Some(dir) = path.parent() else {
            return false;
        };
        let Ok(mut f) = tempfile::NamedTempFile::new_in(dir) else {
            return false;
        };
        use std::io::Write;
        f.write_all(&wrapped).is_ok() && f.persist(path).is_ok()
    }
}

#[derive(Deserialize, Clone)]
struct Bookmark {
    #[serde(flatten)]
    point: WatchPoint,
    cut: String,
    duration: f64,
}
impl Bookmark {
    fn parse(value: Value) -> Option<Self> {
        let mut mark: Self = serde_json::from_value(value).ok()?;
        mark.point.episode = mark.point.episode_number()?;
        (mark.point.valid()
            && mark.cut.len() == 64
            && mark.cut.bytes().all(|b| b.is_ascii_hexdigit())
            && mark.duration > 0.
            && mark.duration <= 86400.
            && mark.point.position <= mark.duration)
            .then_some(mark)
    }
}

#[derive(Deserialize)]
struct Note {
    position: f64,
    text: String,
}

fn valid_note(text: &str) -> bool {
    !text.trim().is_empty()
        && text.encode_utf16().count() <= 240
        && !text.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[derive(Default)]
pub(super) struct Group {
    pub(super) panel: bool,
    remote: bool,
    copied: Option<Instant>,
    link: Option<Connection>,
    access: Access,
    connected: bool,
    join: String,
    status: &'static str,
    removing: bool,
    mark: Option<Bookmark>,
    pending: Option<(Bookmark, u64, Instant)>,
    cut: String,
    video: Option<Instant>,
    notes: Vec<Note>,
    draft: String,
    posting: bool,
    last_read: Option<(Instant, f64)>,
}

fn cut_key(code: &str, item: &Item, source: Option<(&str, usize)>) -> Option<String> {
    // Never send filenames, torrent identifiers, or the user's choice of tracks.
    let identity = match item {
        Item::Series(a, n) => {
            let (hash, file) = source?;
            if !catalog::valid_hash(hash) {
                return None;
            }
            format!("tv:{}:{n}:{}:{file}", a.id, hash.to_ascii_lowercase())
        }
        Item::Edit(a, e, _) => format!("edit:{}:{}", a.id, e.id),
        Item::Local(_) => return None,
    };
    Some(
        Sha256::digest(format!("{code}:{identity}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

impl Group {
    pub(super) fn end_video(&mut self) {
        self.panel = false;
        self.remote = false;
        self.video = None;
        self.cut.clear();
        self.notes.clear();
        self.last_read = None;
        self.draft.clear();
        self.posting = false;
    }
    fn leave(&mut self, status: &'static str) {
        *self = Self {
            panel: self.panel,
            remote: self.remote,
            status,
            ..Default::default()
        };
    }
    fn start(&mut self, ctx: &Context, access: Access) {
        let hello = if access.code.is_empty() {
            json!({"type":"createGroup"})
        } else {
            json!({"type":"joinGroup","code":access.code})
        };
        self.link = Some(Connection::companion(ctx, hello));
        self.access = access;
        self.join.clear();
        self.status = "Connecting";
    }
    fn send(&mut self, request: Value) -> bool {
        if self
            .link
            .as_ref()
            .is_some_and(|link| link.send(request).is_ok())
        {
            return true;
        }
        self.status = "Could not reach the group.";
        false
    }
    fn receive(&mut self, data: Value, path: &Path) {
        match data["event"].as_str() {
            Some("created" | "joined") if !self.connected => {
                if data["event"] == "created" {
                    let code = data["code"].as_str().unwrap_or_default();
                    let owner = data["owner"].as_str().unwrap_or_default();
                    if !valid_code(code) || !valid_code(owner) {
                        return self.leave("Invalid group response.");
                    }
                    self.access = Access {
                        code: code.into(),
                        owner: Some(owner.into()),
                    };
                }
                self.mark = Bookmark::parse(data["mark"].clone());
                self.connected = true;
                self.status = if self.access.save(path) {
                    ""
                } else {
                    "Could not save the invitation on this device."
                };
            }
            Some("removed") => {
                if Access::load(path).is_some_and(|saved| saved.code == self.access.code) {
                    let _ = fs::remove_file(path);
                }
                self.leave("The group was deleted.");
            }
            Some("bookmark") => {
                self.mark = Bookmark::parse(data["mark"].clone());
                self.status = "Group bookmark updated.";
            }
            Some("notes") if data["cut"] == self.cut => {
                if let Ok(rows) = serde_json::from_value::<Vec<Note>>(data["notes"].clone()) {
                    self.notes = rows
                        .into_iter()
                        .filter(|n| (0.0..=86400.).contains(&n.position) && valid_note(&n.text))
                        .take(40)
                        .collect();
                }
            }
            Some("saved") if self.posting && data["cut"] == self.cut => {
                self.posting = false;
                self.draft.clear();
                self.last_read = None;
                self.status = "Note shared.";
            }
            Some("saved" | "notes") => {}
            _ => self.leave("Could not open this group. Check the invite or try again."),
        }
    }
    fn read_notes(&mut self, pos: f64) {
        if self.cut.is_empty() || !self.panel || self.remote {
            return;
        }
        if let Some((at, t)) = self.last_read
            && at.elapsed() < Duration::from_secs(4)
            && ((t - pos).abs() < 6. || at.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        if self.send(json!({"type":"readNotes","cut":self.cut,"position":pos})) {
            self.last_read = Some((Instant::now(), pos));
        }
    }
}

impl App {
    fn group_file(&self) -> PathBuf {
        self.root
            .join(format!("group-{}.bin", self.profiles.active))
    }
    pub(super) fn companion_tick(&mut self, ctx: &Context) {
        if self.lib.private || self.playing.as_ref().is_some_and(|p| p.private) {
            self.group = Default::default();
            return;
        }
        let group = &mut self.group;
        if group.link.is_none() {
            return;
        }
        while let Some(c) = &group.link {
            match c.rx.try_recv() {
                Ok(Event::Companion { data }) => group.receive(
                    data,
                    &self
                        .root
                        .join(format!("group-{}.bin", self.profiles.active)),
                ),
                Ok(Event::Pong { .. }) => {}
                Err(mpsc::TryRecvError::Empty) => break,
                _ => {
                    group.leave("Group disconnected. Reconnect to try again.");
                    return;
                }
            }
        }
        if !group.connected {
            return;
        }
        // A retry or a manual choice can be the same episode. Apply the
        // bookmark only to the selection requested by Resume together.
        if group.pending.as_ref().is_some_and(|(_, revision, at)| {
            at.elapsed() > Duration::from_secs(180)
                || self
                    .together
                    .room
                    .as_ref()
                    .is_none_or(|r| !r.host || r.revision > *revision)
        }) {
            group.pending = None;
        }
        let Some(p) = self
            .playing
            .as_ref()
            .filter(|p| p.video_ready && p.duration > 0.)
        else {
            return;
        };
        if group.video != Some(p.started) {
            let source = self
                .torrent
                .as_ref()
                .zip(self.file_choice)
                .map(|(t, file)| (t.hash.as_str(), file));
            group.cut = cut_key(&group.access.code, &p.item, source).unwrap_or_default();
            group.video = Some(p.started);
        }
        // A seek creates another revision. Wait until the room has received
        // the source, or it could discard the host's source as out of date.
        if let Some((mark, revision, _)) = &group.pending
            && let Some(r) = &self.together.room
            && r.revision == *revision
            && r.host
            && p.window_ready
            && !p.buffering
            && let Some(s) = &r.selection
            && (s.edit.is_some() || s.hash.is_some())
        {
            let same = s.media_id == mark.point.media_id
                && s.episode == mark.point.episode
                && s.edit == mark.point.edit;
            if same && group.cut == mark.cut && (p.duration - mark.duration).abs() <= 2. {
                self.together
                    .send(json!({"type":"seek","position":mark.point.position}));
            } else if same {
                let _ = p.player.control(json!([
                    "script-message",
                    "nen-notice",
                    "Different version · Starting at the beginning"
                ]));
            }
            group.pending = None;
        }
        group.read_notes(p.position.clamp(0., 86400.));
        if group.panel {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
    fn save_group_position(&mut self) {
        let Some(p) = &self.playing else { return };
        if self.lib.private
            || p.private
            || !p.shared
            || !p.video_ready
            || self.group.cut.is_empty()
            || !self.together.room.as_ref().is_some_and(|r| r.host)
        {
            return;
        }
        let (a, episode, edit) = match &p.item {
            Item::Series(a, n) => (a, *n, None),
            Item::Edit(a, e, _) => (a, e.index(a.id).unwrap_or(0) as u32 + 1, Some(e.id.clone())),
            _ => return,
        };
        let mut msg = json!({"type":"bookmark","mediaId":a.id,"episode":episode,"duration":p.duration,
            "title":together::room_tools::title(a),"position":p.position.clamp(0.,p.duration),"cut":self.group.cut});
        if let Some(e) = edit {
            msg["edit"] = json!(e)
        }
        self.group.send(msg);
    }
    fn resume_group(&mut self, mark: Bookmark) {
        let Some(r) = self
            .together
            .room
            .as_ref()
            .filter(|r| r.host && r.room_plus)
        else {
            return;
        };
        let revision = r.revision;
        let p = &mark.point;
        let mut request =
            json!({"type":"select","mediaId":p.media_id,"episode":p.episode,"title":p.title});
        if let Some(e) = &p.edit {
            if !r.all_updated {
                return;
            }
            request["edit"] = json!(e);
        }
        // Verify the actual file before applying the room bookmark.
        if self.together.send(request) {
            self.group.pending = Some((mark, revision.saturating_add(1), Instant::now()));
        }
    }

    pub(super) fn group_preferences(&mut self, ui: &mut Ui) {
        if self.lib.private {
            return;
        }
        let popup = self.dialog == Some(Dialog::Panel(Panel::Group));
        let lobby = !popup && !self.group.panel;
        ui.push_id("saved group", |ui| {
            ui.spacing_mut().item_spacing = vec2(10., 9.);
            if lobby {
                ui.add_space(6.);
                if !self.group.connected && self.group.link.is_none() {
                    if chrome::quiet_button(ui, "Saved group", true) {
                        self.open_dialog(Dialog::Panel(Panel::Group));
                    }
                    return;
                }
                ui.separator();
            }
            if !popup {
                panels::heading(ui, "Saved group");
            }
            if self.group.connected {
                self.group_controls(ui);
            } else {
                self.join_group(ui);
            }
            if !self.group.status.is_empty() {
                panels::caption(ui, self.group.status);
            }
        });
    }
    fn join_group(&mut self, ui: &mut Ui) {
        let file = self.group_file();
        let g = &mut self.group;
        if g.link.is_some() {
            if chrome::quiet_button(ui, "Cancel", false) {
                g.leave("");
            }
            return;
        }
        panels::caption(
            ui,
            "Anyone with the invite can share scene notes and update the bookmark. Groups expire after 30 days without changes.",
        );
        if file.is_file() {
            ui.horizontal_wrapped(|ui| {
                if panels::action(ui, "Watch together", "Reconnect", true).clicked() {
                    if let Some(access) = Access::load(&file) {
                        g.start(ui.ctx(), access);
                    } else {
                        g.status = "Could not read this group on this device.";
                    }
                }
                if chrome::quiet_button(ui, "Forget invite", false) {
                    if fs::remove_file(&file).is_ok() {
                        g.status = "";
                    } else {
                        g.status = "Could not remove the saved invite."
                    }
                }
            });
            return;
        }
        let wide = ui.available_width() >= 383.;
        ui.horizontal_wrapped(|ui| {
            let width = ui.available_width() - if wide { 230. } else { 93. };
            let field = ui.add(chrome::input(
                egui::TextEdit::singleline(&mut g.join)
                    .password(true)
                    .char_limit(36)
                    .desired_width(width.max(70.))
                    .hint_text(RichText::new("Group invite").weak())
                    .margin(egui::Margin::symmetric(10, 7)),
            ));
            field.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Group invite")
            });
            let valid = valid_code(g.join.trim());
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let join = ui.add_enabled(valid, egui::Button::new("Join").min_size(vec2(60., 32.)));
            if valid && (join.clicked() || enter) {
                g.start(
                    ui.ctx(),
                    Access {
                        code: g.join.trim().into(),
                        owner: None,
                    },
                );
            }
            if !wide {
                ui.end_row();
            }
            if panels::action(ui, "Watch together", "Create group", true).clicked() {
                g.start(ui.ctx(), Access::default());
            }
        });
    }
    fn group_controls(&mut self, ui: &mut Ui) {
        if let Some(mark) = self.group.mark.clone() {
            let p = &mark.point;
            let episode = p
                .edit
                .as_deref()
                .and_then(|e| edits::lookup(p.media_id, e))
                .map_or_else(|| format!("Episode {}", p.episode), |e| e.label(false));
            let mut resume = false;
            let host = self
                .together
                .room
                .as_ref()
                .filter(|r| r.host && r.room_plus)
                .map(|r| p.edit.is_none() || r.all_updated);
            let can_resume = self.playing.is_none() && host == Some(true);
            let inline = can_resume && ui.available_width() >= 386.;
            ui.horizontal(|ui| {
                if ui.available_width() >= 174. {
                    let (rect, _) = ui.allocate_exact_size(vec2(40., 60.), egui::Sense::hover());
                    self.room_poster(ui, p.media_id, rect);
                }
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - if inline { 159. } else { 0. });
                    ui.spacing_mut().item_spacing.y = 4.;
                    ui.add_space(4.);
                    ui.label(RichText::new(&p.title).font(chrome::bold(13.)));
                    panels::caption(
                        ui,
                        format!(
                            "{episode} · {} / {}",
                            stamp(p.position),
                            stamp(mark.duration)
                        ),
                    );
                    let (rail, _) = ui.allocate_exact_size(
                        vec2(ui.available_width().min(182.), 3.),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(rail, 2., ui.visuals().window_stroke.color);
                    let fill = rail.left() + rail.width() * (p.position / mark.duration) as f32;
                    ui.painter().rect_filled(
                        rail.with_max_x(fill),
                        2.,
                        ui.visuals().hyperlink_color,
                    );
                });
                if inline {
                    resume = panels::action(ui, "Player", "Resume together", true).clicked();
                }
            });
            if can_resume && !inline {
                resume = panels::action(ui, "Player", "Resume together", true).clicked();
            } else if !can_resume && self.playing.is_none() {
                panels::caption(
                    ui,
                    if host.is_some() {
                        "Everyone needs an updated player for this edit."
                    } else {
                        "Host a room to resume together."
                    },
                );
            }
            if resume {
                self.resume_group(mark);
            }
            ui.separator();
        }
        if let Some(p) = &self.playing
            && !self.group.cut.is_empty()
            && self.group.video == Some(p.started)
            && p.shared
            && self.together.room.as_ref().is_some_and(|r| r.host)
            && panels::action(
                ui,
                "Bookmark",
                &format!("Save position · {}", stamp(p.position)),
                false,
            )
            .clicked()
        {
            self.save_group_position();
        }
        let g = &mut self.group;
        ui.horizontal_wrapped(|ui| {
            let copied = g
                .copied
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
            if panels::action(
                ui,
                if copied { "Complete" } else { "Copy" },
                "Copy invite",
                g.mark.is_none(),
            )
            .clicked()
            {
                ui.ctx().copy_text(g.access.code.clone());
                g.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
            if chrome::quiet_button(ui, "Disconnect", false) {
                g.leave("");
            }
            if g.connected
                && g.access.owner.is_some()
                && !g.removing
                && chrome::quiet_button(ui, "Delete group", false)
            {
                g.removing = true;
            }
        });
        if g.connected && g.access.owner.is_some() && g.removing {
            ui.separator();
            ui.label("Delete all scene notes and the bookmark for everyone?");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Cancel").clicked() {
                    g.removing = false;
                }
                let label = RichText::new("Delete group").color(ui.visuals().error_fg_color);
                if ui.button(label).clicked() {
                    g.send(json!({"type":"deleteGroup","owner":g.access.owner}));
                }
            });
        }
    }
    fn notes(&mut self, ui: &mut Ui) {
        let Some(p) = &self.playing else { return };
        let g = &mut self.group;
        if !g.connected {
            return;
        }
        if g.cut.is_empty() || g.video != Some(p.started) {
            panels::caption(ui, "Open a catalog episode to see scene notes.");
            return;
        }
        ui.add_space(3.);
        ui.separator();
        panels::heading(ui, "Scene notes");
        let pos = p.position.clamp(0., 86400.);
        let text = ui.add_enabled(
            !g.posting,
            chrome::input(
                egui::TextEdit::singleline(&mut g.draft)
                    .hint_text(egui::RichText::new("Note for your group").weak())
                    .margin(egui::Margin::symmetric(10, 7))
                    .desired_width(f32::INFINITY)
                    .char_limit(240),
            ),
        );
        text.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::TextEdit,
                !g.posting,
                "Note for your group",
            )
        });
        let valid = valid_note(g.draft.trim());
        if !valid && !g.draft.trim().is_empty() {
            panels::caption(ui, "Use one line of plain text, up to 240 characters.");
        }
        let enter = valid
            && !g.posting
            && text.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if enter {
            text.request_focus();
        }
        let share = ui
            .add_enabled_ui(valid && !g.posting, |ui| {
                panels::action(ui, "Share", &format!("Share at {}", stamp(pos)), true).clicked()
            })
            .inner;
        if share || enter {
            g.posting =
                g.send(json!({"type":"note","cut":g.cut,"position":pos,"text":g.draft.trim()}));
        }
        for note in g.notes.iter().filter(|n| n.position <= pos).rev() {
            let mut line = egui::text::LayoutJob::default();
            line.append(
                &stamp(note.position),
                0.,
                egui::TextFormat::simple(chrome::bold(12.), ui.visuals().weak_text_color()),
            );
            line.append(
                &note.text,
                8.,
                egui::TextFormat::simple(
                    egui::FontId::proportional(13.),
                    ui.visuals().text_color(),
                ),
            );
            ui.add(egui::Label::new(line).wrap());
        }
    }
    pub(super) fn group_side(&mut self, ctx: &Context) {
        let width = ctx.content_rect().width().min(940.) * 0.35;
        egui::SidePanel::right("video group")
            .resizable(false)
            .exact_width(width.max(225.))
            .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.spacing_mut().button_padding = egui::vec2(10., 7.);
                ui.spacing_mut().item_spacing.y = 8.;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if chrome::tab(ui, "Group", !self.group.remote) {
                        self.group.remote = false;
                    }
                    if chrome::tab(ui, "Remote", self.group.remote) {
                        self.group.remote = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if chrome::square_sized(ui, "Close", "Close panel", true, 29.).clicked()
                            || ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            })
                        {
                            self.group.panel = false;
                        }
                    });
                });
                ui.separator();
                chrome::vertical_scroll()
                    .id_salt(("video group contents", self.group.remote))
                    .show(ui, |ui| {
                        if self.group.remote {
                            self.phone_preferences(ui);
                        } else {
                            self.group_preferences(ui);
                            self.notes(ui);
                        }
                    });
            });
    }
}
