use super::*;
use egui::{RichText, vec2};
use serde_json::{Value, json};
#[path = "room_tools.rs"]
pub(super) mod room_tools;
#[path = "session.rs"]
pub(super) mod session;
pub(super) fn server_url() -> String {
    std::env::var("NEN_TOGETHER_URL").unwrap_or_else(|_| "wss://together.crygup.com/session".into())
}
pub(crate) use session::WatchPoint;
pub(super) use session::valid_code;
use session::{Chat, Connection, Event, Room, Selection, millis};

const CHAT_INPUT: &str = "session chat input";

#[derive(Default)]
pub(super) struct Together {
    art: room_tools::RoomArt,
    connection: Option<Connection>,
    pub(super) room: Option<Room>,
    chat: Vec<Chat>,
    error: String,
    input: String,
    code: String,
    join: bool,
    reveal: bool,
    copied: Option<Instant>,
    collapsed: bool,
    focus_video: bool,
    offset: i64,
    key: Option<(u64, u32)>,
    revision: u64,
    ready: Option<(bool, &'static str)>,
    buffering: bool,
    sent_source: bool,
    cut_sent: Option<(Instant, u64)>,
    saved_player: Option<Instant>,
    edit: Option<String>,
    awaiting_hash: bool,
    finished: bool,
    last_sync: Option<Instant>,
    last_seek: Option<Instant>,
    permissions: Option<(Instant, bool, bool, bool)>,
    title: String,
}

impl Together {
    pub(super) fn invite(&self) -> Option<(&str, usize)> {
        self.room
            .as_ref()
            .map(|r| (r.code.as_str(), r.members.len()))
    }
    pub(super) fn connecting(&self) -> bool {
        self.connection.is_some()
    }
    pub(super) fn connected(&self) -> bool {
        self.room.is_some()
    }
    pub(super) fn can_advance(&self) -> bool {
        self.room.as_ref().is_none_or(|r| r.host)
    }
    pub(super) fn finished(&mut self) {
        if self.can_queue() && self.can_advance() {
            self.send(json!({"type":"completed","revision":self.revision}));
        }
        // A guest reaching EOF slightly before the host must not pause everyone.
        // A host seek or a new selection will reload the guest player.
        if !self.can_advance() {
            self.finished = true;
            self.set_ready(true, "");
        }
    }
    fn needs_load(&self, selection: &Selection, revised: bool, stopped: bool) -> bool {
        self.key != Some((selection.media_id, selection.episode))
            || self.edit!=selection.edit
            // A new selection and a seek both change the revision. Edits
            // have no source hash. Reopen a stopped edit, but seek a live one.
            || revised && (self.finished || selection.hash.is_none() && (selection.edit.is_none() || stopped))
            || self.awaiting_hash && selection.hash.is_some()
    }
    fn disconnected(&mut self, error: String) {
        // Keep a dropped guest's masked invite for one manual rejoin. The host
        // owns the room, so its code expires as soon as its socket closes.
        let retry = matches!(error.as_str(), session::CLOSED | session::TIMEOUT);
        let code = match &self.room {
            Some(r) if retry && !r.host => r.code.clone(),
            None if self.join => std::mem::take(&mut self.code),
            _ => String::new(),
        };
        *self = Self {
            error,
            join: !code.is_empty(),
            code,
            ..Default::default()
        };
    }
    pub(super) fn rate(&self) -> Option<f64> {
        self.room.as_ref().map(|r| r.playback_rate)
    }
    pub(super) fn waiting_for_episode(&self) -> bool {
        self.awaiting_hash || self.finished
    }
    pub(super) fn position(&self) -> Option<f64> {
        self.room
            .as_ref()
            .map(|r| r.target(millis() + self.offset).1)
    }
    pub(super) fn connect(&mut self, ctx: &Context, code: Option<String>) {
        if self.connection.is_some() {
            return;
        }
        if code.as_deref().is_some_and(|c| !session::valid_code(c)) {
            self.error = "Check the session code. It must have 24 characters.".into();
            return;
        }
        self.error.clear();
        let url = server_url();
        self.connection = Some(Connection::open(ctx.clone(), url, code));
    }
    pub(super) fn send(&mut self, msg: Value) -> bool {
        let result = self
            .connection
            .as_ref()
            .ok_or_else(|| session::CLOSED.to_owned())
            .and_then(|connection| connection.send(msg));
        if let Err(error) = result {
            self.error = error;
            return false;
        }
        true
    }
    fn submit_chat(&mut self) {
        let text = self.input.trim();
        if text.is_empty() {
            return;
        }
        if text.encode_utf16().count() > 500 {
            self.error = "Messages must have 1 to 500 characters.".into();
            return;
        }
        if self.send(json!({"type":"chat","text":text})) {
            self.input.clear();
            self.error.clear();
        }
    }
    fn receive(&mut self) -> Result<()> {
        while let Some(c) = self.connection.as_ref() {
            let event = match c.rx.try_recv() {
                Ok(e) => e,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Err(session::CLOSED.into()),
            };
            match event {
                Event::State(room) => {
                    if self.room.as_ref().is_none_or(|r| r.code != room.code) {
                        self.reveal = false;
                        self.copied = None;
                    }
                    self.code.clear();
                    self.join = false;
                    self.room = Some(*room);
                    if self.needs_confirmation() {
                        self.collapsed = false;
                    }
                }
                Event::Companion { .. } => return Err(session::CLOSED.into()),
                Event::History { messages } => self.chat = messages,
                Event::Chat { message } => self.chat.push(message),
                Event::Pong { sent, now } => {
                    let local = millis();
                    if (local - 20_000..=local).contains(&sent)
                        && (1..=9_007_199_254_740_991).contains(&now)
                    {
                        self.offset = now - (sent + local) / 2;
                    }
                }
                Event::Error { message } if self.connected() => self.error = message,
                Event::Error { message } | Event::Ended { message } => return Err(message),
            }
            if self.chat.len() > 100 {
                self.chat.drain(..self.chat.len() - 100);
            }
        }
        Ok(())
    }
    fn set_ready(&mut self, ready: bool, error: &'static str) {
        self.report_ready(ready, false, error);
    }
    fn report_ready(&mut self, ready: bool, buffering: bool, error: &'static str) {
        if (self.ready != Some((ready, error)) || self.buffering != buffering)
            && self
                .send(json!({"type":"ready","revision":self.revision,"ready":ready,"buffering":buffering,"error":error}))
        {
            self.ready = Some((ready, error));
            self.buffering = buffering;
        }
    }
}

impl App {
    pub(super) fn together_select(&mut self) -> bool {
        let Some(r) = &self.together.room else {
            return false;
        };
        if !r.host {
            self.notice = if self.together.can_queue() {
                "Right-click the episode to suggest it to the host."
            } else {
                "Only the host can choose an episode."
            }
            .into();
        } else if let Some(a) = &self.selected {
            let sent = self
                .together
                .send(json!({"type":"select","mediaId":a.id,"episode":self.ep,"title":room_tools::title(a)}));
            if sent && self.fullscreen {
                self.dialog = Some(Dialog::Finding);
            }
        }
        true
    }
    pub(super) fn room_can_edit(&self) -> bool {
        self.together
            .room
            .as_ref()
            .is_none_or(|r| r.host && r.room_plus && r.all_updated)
    }
    pub(super) fn room_matches_edit(&self, id: u64, edit: &Edit) -> bool {
        self.together.room.as_ref().is_none_or(|r| {
            r.selection
                .as_ref()
                .is_some_and(|s| s.matches_edit(id, edit))
        })
    }
    pub(super) fn select_room_edit(&mut self, edit: &Edit) -> bool {
        if !self.together.connected() {
            return false;
        }
        // The host may get another frame before the server sends the new
        // selection. Do not repeat the completion and autoplay requests.
        let finished = self.playing.as_ref().is_some_and(|p| p.end);
        if finished {
            self.stop();
            self.cancel_source();
        }
        if !self.room_can_edit() {
            self.notice = "The host can start an edit when everyone has updated Nen.".into();
        } else if let Some(a) = &self.selected
            && let Some(index) = edit.index(a.id)
        {
            let sent = self.together.send(json!({"type":"select","mediaId":a.id,"episode":index+1,"title":room_tools::title(a),"edit":edit.id}));
            if sent && finished {
                self.dialog = Some(Dialog::Finding);
            }
        }
        true
    }
    pub(super) fn session_action(&mut self, action: &str) -> bool {
        if action == "focus-video" {
            self.together.focus_video = true;
            return true;
        }
        if action == "next" && self.play_from_room_queue() {
            return true;
        }
        let Some(room) = &self.together.room else {
            return false;
        };
        if action == "back" && !room.host {
            // Show Retry loading video and Leave session immediately. Otherwise
            // a guest can accidentally leave the whole room waiting in Details.
            self.selected = None;
            self.expanded = None;
            self.page = "Watch together".into();
            return false;
        }
        match room.action(action) {
            Ok(Some(msg)) => {
                self.together.send(msg);
            }
            Ok(None) => return false,
            Err(e) => {
                if let Some(p) = &self.playing {
                    let _ = p.player.control(json!(["show-text", e, 1800]));
                }
            }
        }
        true
    }
    pub(super) fn session_allows(&self, item: &Item) -> bool {
        let Some(r) = &self.together.room else {
            return self.together.connection.is_none();
        };
        match (item, r.selection.as_ref()) {
            (Item::Series(a, n), Some(s)) => {
                s.edit.is_none()
                    && a.id == s.media_id
                    && *n == s.episode
                    && self.torrent.as_ref().is_some_and(|t| {
                        s.hash
                            .as_ref()
                            .is_none_or(|hash| hash.eq_ignore_ascii_case(&t.hash))
                    })
            }
            (Item::Edit(a, e, _), Some(s)) => s.matches_edit(a.id, e),
            _ => false,
        }
    }
    fn session_leave(&mut self, error: String) {
        if self.together.connected() {
            // stop() saves both histories while the room is still active.
            self.stop();
            self.cancel_source();
            self.dismiss_search();
            self.selected = None;
            self.expanded = None;
            self.dialog = None;
            self.page = "Watch together".into();
            self.notice.clear();
        }
        self.together.disconnected(error);
    }
    fn session_load(&mut self, ctx: &Context, s: &Selection) {
        self.recovery = Default::default();
        self.stop();
        self.cancel_source();
        self.together.title.clear();
        self.together.error.clear();
        self.together.key = Some((s.media_id, s.episode));
        self.together.sent_source = false;
        self.together.cut_sent = None;
        self.together.edit = s.edit.clone();
        self.together.finished = false;
        self.together.awaiting_hash =
            s.edit.is_none() && s.hash.is_none() && !self.together.can_advance();
        self.together.last_seek = None;
        self.together.ready = None;
        if self.together.awaiting_hash {
            // Independently ranked sources can have different cuts. Keep chat
            // and Leave session available until the host publishes a source.
            self.together.title = format!("Episode {}", s.episode);
            self.dismiss_search();
            self.selected = None;
            self.expanded = None;
            self.dialog = None;
            self.page = "Watch together".into();
            self.notice.clear();
            return;
        }
        self.dialog = Some(Dialog::Finding);
        self.notice = "Loading episode…".into();
        self.ep = s.episode;
        if let Some(a) = self.selected.as_deref().filter(|a| a.id == s.media_id) {
            self.session_media(ctx, Ok(a.clone()));
        } else {
            self.selected = None;
            let id = s.media_id;
            let adult = self.lib.show_adult;
            let g = self.generation;
            let offline = self.offline.clone();
            let known = self
                .lib
                .entries
                .get(&id)
                .map(|e| e.anime.clone())
                .filter(|a| adult || !a.adult && !a.genres.iter().any(|g| g == "Ecchi"));
            self.work(ctx, move || {
                Msg::SessionMedia(
                    g,
                    catalog::by_id(id, adult)
                        .or_else(|err| known.or_else(|| offline.title(id, adult)).ok_or(err)),
                )
            });
        }
    }
    pub(super) fn session_media(&mut self, ctx: &Context, anime: Result<Anime>) {
        let Some(s) = self
            .together
            .room
            .as_ref()
            .and_then(|r| r.selection.clone())
        else {
            return;
        };
        let a = match anime {
            Ok(a)
                if a.id == s.media_id
                    && (s.edit.is_some() || a.episodes == 0 || s.episode <= a.episodes) =>
            {
                a
            }
            _ => {
                self.source_error("This episode is unavailable.".into());
                return;
            }
        };
        if let Some(key) = s.edit.as_deref() {
            let Some(edit) = edits::lookup(a.id, key).filter(|edit| s.matches_edit(a.id, edit))
            else {
                self.source_error(
                    "This version is missing from the local catalog. Update Nen.".into(),
                );
                return;
            };
            self.together.title = format!(
                "{} · {}",
                edits::name(a.id).unwrap_or("Edit"),
                edit.label(false)
            );
            self.select(a);
            self.ep = s.episode;
            self.open_edit(ctx, edit);
            return;
        }
        self.together.title = format!("{} · Episode {}", a.title, s.episode);
        self.select(a);
        self.ep = s.episode;
        if self.check_advisory(ctx, None) {
            return;
        }
        self.request_playing_title(ctx);
        self.show_all_episodes = self.ep > 50;
        self.episode_data.scroll_to = Some(self.ep);
        self.set_query();
        if let Some(hash) = s.hash {
            self.dialog = Some(Dialog::Finding);
            self.prepare(&hash, None, None);
        } else if self.lib.manual_source {
            self.sources(ctx);
        } else {
            self.search_sources(ctx, Dialog::Finding);
        }
    }
    pub(super) fn session_tick(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.together.focus_video)
            && self.playing.is_some()
            && (self.group.panel || self.together.connected())
        {
            // mpv receives video clicks directly. Release any sidebar field,
            // including solo group notes, without discarding its draft.
            ctx.memory_mut(|m| m.stop_text_input());
        }
        if self.together.connection.is_none() {
            return;
        }
        if let Err(error) = self.together.receive() {
            self.session_leave(error);
            return;
        }
        let Some(r) = &self.together.room else { return };
        let Some(s) = &r.selection else { return };
        let revision = r.revision;
        let revised = self.together.revision != revision;
        let loading = matches!(
            self.dialog,
            Some(
                Dialog::Finding
                    | Dialog::Resuming
                    | Dialog::Sources
                    | Dialog::Panel(Panel::Advisory)
            )
        );
        let stopped = self.playing.is_none() && !loading;
        let source_changed = s
            .hash
            .as_ref()
            .zip(self.torrent.as_ref())
            .is_some_and(|(hash, t)| !hash.eq_ignore_ascii_case(&t.hash));
        if self.together.needs_load(s, revised, stopped) || source_changed {
            self.together.revision = revision;
            self.session_load(ctx, &s.clone());
            return;
        }
        if self.together.finished {
            self.together.set_ready(true, "");
            if self.together.ready != Some((true, "")) {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        }
        if self.together.awaiting_hash {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        if !revised
            && self
                .together
                .last_sync
                .is_some_and(|t| t.elapsed() < Duration::from_millis(140))
        {
            return;
        }
        self.together.last_sync = Some(Instant::now());
        if revised {
            self.together.revision = revision;
            self.together.ready = None;
        }
        let Some(p) = &self.playing else {
            // Never send local paths, curl messages or player diagnostics to other members.
            let error = match self.dialog {
                _ if loading => "",
                Some(Dialog::SourceError) => "Could not load video. Retry loading.",
                _ => "Playback stopped.",
            };
            self.together.set_ready(false, error);
            return;
        };
        let ready = p.video_ready && p.window_ready && p.duration > 0. && !p.buffering;
        let host = r.host;
        let next = self.room_queue_available() || p.item.has_next();
        let permissions = (p.started, host, r.allow_pause, next);
        if p.video_ready
            && self.together.permissions != Some(permissions)
            && p.player
                .control(json!([
                    "script-message",
                    "nen-permissions",
                    host.to_string(),
                    r.allow_pause.to_string(),
                    next.to_string()
                ]))
                .is_ok()
        {
            self.together.permissions = Some(permissions);
        }
        let need_source =
            host && s.edit.is_none() && s.hash.is_none() && !self.together.sent_source;
        let (paused, position) = r.target(millis() + self.together.offset);
        let rate = r.playback_rate;
        let check_cut = r.room_plus
            && ready
            && (s.edit.is_some() || self.file_choice.is_some())
            && self.together.cut_sent != Some((p.started, revision));
        let target = position.min((p.duration - 0.1).max(0.));
        let resync = ready && r.needs_resync(p.position - target, p.paused);
        if ready
            && need_source
            && let Some(t) = &self.torrent
        {
            self.together.sent_source = self
                .together
                .send(json!({"type":"source","revision":revision,"hash":t.hash}));
        }
        if check_cut {
            let (id, ep, edit) = match &p.item {
                Item::Series(a, n) => (a.id, *n, ""),
                Item::Edit(a, e, _) => (a.id, e.index(a.id).unwrap_or(0) as u32 + 1, e.id.as_str()),
                Item::Local(_) => return,
            };
            if self.together.send(json!({"type":"cut","revision":revision,"mediaId":id,"episode":ep,"edit":edit,"duration":p.duration,"file":self.file_choice.unwrap_or_default()})){
                self.together.cut_sent=Some((p.started,revision));
            }
        }
        if p.video_ready
            && p.duration > 0.
            && (revised
                || (resync
                    && self
                        .together
                        .last_seek
                        .is_none_or(|t| t.elapsed() > Duration::from_secs(2))))
        {
            let _ = p.player.control(json!(["set_property", "pause", true]));
            let _ = p.player.control(json!(["seek", target, "absolute+exact"]));
            self.together.last_seek = Some(Instant::now());
            // A local catch-up seek after buffering must not pause the
            // entire room if the host has disabled buffering protection.
            self.together.report_ready(false, !revised, "");
            return;
        }
        self.together
            .report_ready(ready, p.video_ready && p.duration > 0. && p.buffering, "");
        if ready && (p.speed - rate).abs() > 0.001 {
            let _ = p.player.control(json!(["set_property", "speed", rate]));
        }
        if p.paused != paused && (ready || paused) {
            let _ = p.player.control(json!(["set_property", "pause", paused]));
        }
    }
}

fn heading(ui: &mut Ui, label: &str, size: f32) {
    ui.label(
        RichText::new(label)
            .font(chrome::bold(size))
            .extra_letter_spacing(-size * 0.025),
    );
}

fn side_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(28, 32, 42)
    } else {
        Color32::from_rgb(233, 229, 238)
    }
}

fn accent_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(36, 32, 46)
    } else {
        Color32::WHITE
    }
}

// The session uses full-size labels. Wrap them beside the switch in the
// compact player and the single-column lobby.
fn permission(ui: &mut Ui, caption: &str, enabled: bool) -> bool {
    let fg = ui.visuals().text_color();
    let text = ui.painter().layout(
        caption.into(),
        egui::FontId::proportional(12.8),
        fg,
        (ui.available_width() - 35.).max(1.),
    );
    let (r, response) = ui.allocate_exact_size(
        vec2(text.size().x + 35., text.size().y.max(20.)),
        egui::Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            enabled,
            caption,
        )
    });
    let active = chrome::transition(ui.ctx(), response.id, enabled, 0.16);
    let hover = chrome::transition(
        ui.ctx(),
        response.id.with("hover"),
        response.hovered(),
        0.16,
    );
    let theme = ui.visuals();
    let off = side_color(theme.dark_mode).lerp_to_gamma(theme.widgets.hovered.weak_bg_fill, hover);
    let on = theme.hyperlink_color.lerp_to_gamma(fg, 0.22 * hover);
    let border = theme
        .window_stroke
        .color
        .lerp_to_gamma(theme.hyperlink_color, active);
    let thumb = theme
        .weak_text_color()
        .lerp_to_gamma(accent_text(theme.dark_mode), active);
    let track = egui::Rect::from_center_size(r.left_center() + vec2(15.5, 0.), vec2(31., 18.));
    ui.painter().rect(
        track,
        9,
        off.lerp_to_gamma(on, active),
        egui::Stroke::new(1_f32, border),
        egui::StrokeKind::Inside,
    );
    ui.painter().circle_filled(
        track.left_center() + vec2(9. + 13. * active, 0.),
        6.4,
        thumb,
    );
    ui.painter()
        .galley(r.left_center() + vec2(34.5, -text.size().y / 2.), text, fg);
    response.clicked()
}

fn members(ui: &mut Ui, r: &Room) {
    panels::heading(ui, "Members");
    ui.spacing_mut().interact_size.y = 27.;
    ui.add_space(5.);
    for m in &r.members {
        let status = if !m.error.is_empty() {
            m.error.as_str()
        } else if m.buffering {
            "Buffering"
        } else if m.ready && r.ready_check && m.room_tools && !m.confirmed {
            "Awaiting confirmation"
        } else if m.ready && r.ready_check && !m.room_tools {
            "Ready (automatic)"
        } else if m.ready {
            "Ready"
        } else if r.selection.is_some() {
            "Loading"
        } else {
            "In lobby"
        };
        let name = format!("{}{}", m.name, if m.id == r.me { " (you)" } else { "" });
        let status = egui::Label::new(RichText::new(status).weak()).wrap();
        if ui.available_width() < 138. {
            ui.label(name);
            ui.add(status);
        } else {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(status);
                });
            });
        }
        ui.separator();
    }
}

impl Together {
    fn show_error(&self, ui: &mut Ui) {
        if !self.error.is_empty() {
            ui.colored_label(Color32::from_rgb(220, 105, 105), &self.error);
        }
    }
    fn entry(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let busy = self.connection.is_some();
        let height = ctx.content_rect().height();
        ui.add_space((height / 2. - 152.).max(0.));
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 18.;
            let mut actions = |ui: &mut Ui| {
                let mut button = |text: &str| {
                    let action = egui::Button::new(text.to_owned())
                        .min_size(vec2(ui.available_width().min(113.25), 42.))
                        .corner_radius(6);
                    ui.add_enabled(!busy, action)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                };
                if button("Create session") {
                    self.connect(&ctx, None);
                }
                if button("Join session") {
                    self.join = true;
                    self.error.clear();
                }
            };
            if ui.available_width() >= 244. {
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() / 2. - 121.5).max(0.));
                    ui.spacing_mut().item_spacing.x = 16.5;
                    actions(ui);
                });
            } else {
                actions(ui);
            }
            if busy {
                ui.label(
                    RichText::new(dialogs::loading_marker(&ctx))
                        .monospace()
                        .size(22.),
                );
            }
            if !self.join {
                self.show_error(ui);
            }
        });
        if self.join {
            let mut cancel = false;
            let id = egui::Id::new("Join session");
            let modal = egui::Modal::new(id)
                .area(
                    egui::Modal::default_area(id)
                        .anchor(egui::Align2::CENTER_CENTER, vec2(-4.5, 0.)),
                )
                .frame(
                    egui::Frame::window(&ctx.style())
                        .inner_margin(egui::Margin::symmetric(27, 23))
                        .corner_radius(8)
                        .shadow(egui::epaint::Shadow {
                            offset: [0, 18],
                            blur: 82,
                            spread: 0,
                            color: Color32::from_black_alpha(if ui.visuals().dark_mode {
                                153
                            } else {
                                51
                            }),
                        }),
                )
                .backdrop_color(Color32::from_rgba_unmultiplied(8, 11, 8, 166))
                .show(&ctx, |ui| {
                    ui.set_width(345.5_f32.min(ctx.content_rect().width() - 72.).max(1.));
                    ui.add_space(9.);
                    ui.spacing_mut().item_spacing = vec2(7., 15.);
                    heading(ui, "Join session", 20.);
                    ui.spacing_mut().item_spacing.y = 14.;
                    heading(ui, "Session code", 11.5);
                    ui.spacing_mut().item_spacing.y = 13.;
                    let field = ui.add(chrome::input(
                        egui::TextEdit::singleline(&mut self.code)
                            .password(true)
                            .char_limit(24)
                            .margin(egui::Margin {
                                left: 10,
                                right: 10,
                                top: 10,
                                bottom: 9,
                            })
                            .desired_width(f32::INFINITY),
                    ));
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if !busy && !enter && ui.memory(|m| m.focused().is_none()) {
                        field.request_focus();
                    }
                    ui.add_space(5.);
                    ui.spacing_mut().button_padding = vec2(14., 9.5);
                    ui.horizontal_wrapped(|ui| {
                        cancel = ui
                            .add_sized(vec2(67., 36.5), egui::Button::new("Cancel"))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked();
                        let fg = accent_text(ui.visuals().dark_mode);
                        let bg = ui.visuals().hyperlink_color;
                        let widgets = &mut ui.visuals_mut().widgets;
                        widgets.inactive.weak_bg_fill = bg;
                        widgets.hovered.weak_bg_fill = bg.gamma_multiply(1.08);
                        widgets.active.weak_bg_fill = widgets.hovered.weak_bg_fill;
                        let submit = ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(RichText::new("Join session").color(fg))
                                    .min_size(vec2(96., 36.5))
                                    .stroke(egui::Stroke::NONE),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked();
                        if enter || submit {
                            self.connect(&ctx, Some(self.code.trim().into()));
                        }
                    });
                    self.show_error(ui);
                });
            if cancel || dialogs::dismiss_modal(&modal) {
                *self = Self::default();
            }
        }
    }
    fn chat(&mut self, ui: &mut Ui, lobby: bool) {
        let was_collapsed = self.collapsed;
        ui.spacing_mut().interact_size.y = 31.;
        ui.horizontal(|ui| {
            if !self.collapsed {
                heading(ui, "Chat", 15.);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (key, label) = if self.collapsed {
                    ("Previous", "Expand chat")
                } else {
                    ("Next", "Collapse chat")
                };
                let button = ui
                    .add_sized(vec2(31., 31.), egui::Button::new(""))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(label);
                chrome::icon(ui, key, button.rect.center(), ui.visuals().text_color());
                if button.clicked() {
                    self.collapsed = !self.collapsed;
                    ui.ctx().request_repaint();
                }
            });
        });
        if self.collapsed || was_collapsed {
            return;
        }
        // Only the collapse button extends into the lobby's outer padding.
        let mut body = ui.available_rect_before_wrap();
        if lobby {
            body.max.x -= 11.;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            self.chat_body(ui)
        });
    }

    fn chat_body(&mut self, ui: &mut Ui) {
        ui.add_space(16.);
        let stacked = ui.available_width() < 140.;
        let height = (ui.available_height() - if stacked { 92. } else { 49. }).max(40.);
        chrome::vertical_scroll()
            .id_salt("session log")
            .max_height(height)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for m in &self.chat {
                    let mut line = egui::text::LayoutJob::default();
                    let (size, color) = if m.system {
                        (11., ui.visuals().weak_text_color())
                    } else {
                        (13., ui.visuals().text_color())
                    };
                    line.append(
                        &format!("{}: ", m.name),
                        0.,
                        egui::TextFormat::simple(chrome::bold(size), color),
                    );
                    line.append(
                        &m.text,
                        0.,
                        egui::TextFormat::simple(egui::FontId::proportional(size), color),
                    );
                    ui.add(egui::Label::new(line).wrap());
                    ui.add_space(11.);
                }
            });
        ui.add_space(6.);
        let mut input = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            let width = ui.available_width() - if stacked { 22. } else { 87. };
            let field = ui.add(chrome::input(
                egui::TextEdit::singleline(&mut self.input)
                    .id(egui::Id::new(CHAT_INPUT))
                    .margin(11)
                    .desired_width(width.max(1.))
                    .char_limit(500)
                    .hint_text(
                        RichText::new("Message")
                            .color(ui.visuals().weak_text_color().gamma_multiply(0.65)),
                    ),
            ));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui
                .add_sized(vec2(58., 40.), egui::Button::new("Send"))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                || enter
            {
                self.submit_chat();
                field.request_focus();
            }
        };
        if stacked {
            input(ui);
        } else {
            ui.horizontal(input);
        }
    }
    fn controls(&mut self, ui: &mut Ui, player: bool) -> bool {
        let Some(r) = &self.room else { return false };
        let mut leave = false;
        let mut command = None;
        ui.spacing_mut().item_spacing.y = 10.;
        ui.spacing_mut().item_spacing.x = 9.;
        ui.spacing_mut().button_padding = vec2(12., 9.);
        if !player {
            panels::heading(ui, "Room settings");
        }
        self.show_error(ui);
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(36.5);
            ui.spacing_mut().item_spacing.y = 9.;
            ui.label(RichText::new("Session code").size(12.8));
            let display = if self
                .copied
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                "Copied"
            } else if self.reveal {
                &r.code
            } else {
                "••••••••••••"
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(display).monospace())
                        .wrap()
                        .min_size(vec2(ui.max_rect().width().min(125.), 36.5)),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Copy session code")
                .clicked()
            {
                ui.ctx().copy_text(r.code.clone());
                self.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
            let label = if self.reveal {
                "Hide session code"
            } else {
                "Reveal session code"
            };
            let eye = ui
                .add_sized(vec2(34.5, 34.5), egui::Button::new(""))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(label);
            let c = eye.rect.center();
            let stroke = egui::Stroke::new(1.3_f32, ui.visuals().text_color());
            for d in [-1., 1.] {
                ui.painter()
                    .add(egui::epaint::CubicBezierShape::from_points_stroke(
                        [
                            c - vec2(8., 0.),
                            c + vec2(-4., d * 7.),
                            c + vec2(4., d * 7.),
                            c + vec2(8., 0.),
                        ],
                        false,
                        Color32::TRANSPARENT,
                        stroke,
                    ));
            }
            ui.painter().circle_stroke(c, 2.3, stroke);
            if self.reveal {
                ui.painter()
                    .line_segment([c - vec2(7., 7.), c + vec2(7., 7.)], stroke);
            }
            if eye.clicked() {
                self.copied = None;
                self.reveal = !self.reveal;
            }
            eye.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        });
        let me = r.members.iter().find(|m| m.id == r.me);
        if self.waiting_on_me() {
            let loaded = me.is_some_and(|m| m.ready);
            if ui
                .add_enabled(loaded, egui::Button::new("I'm ready"))
                .clicked()
            {
                command = Some(json!({"type":"confirmReady","revision":r.revision}));
            }
        } else if r.ready_check && r.waiting {
            let confirmed = r.members.iter().filter(|m| m.confirmed && m.ready).count();
            ui.weak(format!("{confirmed} of {} ready", r.members.len()));
        }
        if !player {
            if !self.title.is_empty() {
                heading(ui, &self.title, 13.);
            }
            let loading = r.selection.is_some()
                && !self.awaiting_hash
                && !self.finished
                && me.is_some_and(|m| !m.ready && m.error.is_empty());
            let status = if r.selection.is_none() {
                if r.host {
                    ""
                } else {
                    "Waiting for the host to choose an episode."
                }
            } else if self.awaiting_hash {
                "Waiting for the host to find a source"
            } else if self.finished {
                "Waiting for the host to choose an episode."
            } else if loading {
                "Loading episode"
            } else if r.waiting && r.ready_check {
                "Waiting for everyone to confirm."
            } else if r.waiting {
                "Waiting for everyone to load."
            } else if r.paused {
                "Paused"
            } else {
                "Watching together"
            };
            if !status.is_empty() {
                panels::caption(ui, status);
            }
        }
        if r.host {
            ui.spacing_mut().item_spacing.y = 10.;
            if permission(ui, "Anyone can pause or resume", r.allow_pause) {
                command = Some(json!({"type":"allowPause","value":!r.allow_pause}));
            }
            if permission(ui, "Enable chat", r.chat_enabled) {
                command = Some(json!({"type":"chatEnabled","value":!r.chat_enabled}));
            }
            if r.queue.is_some() {
                if permission(ui, "Check everyone is ready", r.ready_check) {
                    command = Some(json!({"type":"readyCheck","value":!r.ready_check}));
                }
                if permission(ui, "Pause when someone buffers", r.buffering_protection) {
                    command =
                        Some(json!({"type":"bufferingProtection","value":!r.buffering_protection}));
                }
            }
            ui.add_space(3.);
        }
        ui.horizontal_wrapped(|ui| {
            if r.selection.is_some()
                && me.is_some_and(|m| !m.error.is_empty())
                && ui
                    .button("Retry loading video")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                self.key = None;
                command = Some(json!({"type":"ready","revision":r.revision,"ready":false}));
            }
            leave = ui
                .add(egui::Button::new("Leave session").min_size(vec2(106., 35.)))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
        });
        if let Some(msg) = command {
            self.send(msg);
        }
        leave
    }
}

// At high zoom a 260px dock can leave less than one input field between
// the two sidebars. Keep the entire chat in the lobby scroll in that case.
fn inline_chat(ctx: &Context) -> bool {
    ctx.content_rect().width() * chrome::scale(0) < 680.
}

impl App {
    pub(super) fn session_lobby(&mut self, ui: &mut Ui) {
        let mut leave = false;
        let t = &mut self.together;
        if !t.connected() {
            t.entry(ui);
            if !t.join && !t.connecting() {
                if !self.lib.private {
                    ui.add_space(14.);
                    let group = "Saved group";
                    let remote = if self.phone.paired() {
                        "Remote connected"
                    } else {
                        "Phone remote"
                    };
                    let gap = 13.;
                    // Match the two quiet links, including their chevrons.
                    let width = [group, remote]
                        .into_iter()
                        .map(|label| {
                            ui.painter()
                                .layout_no_wrap(
                                    label.into(),
                                    egui::FontId::proportional(13.),
                                    ui.visuals().text_color(),
                                )
                                .size()
                                .x
                                + 20.
                        })
                        .sum::<f32>()
                        + gap;
                    let mut links = |ui: &mut Ui| {
                        if chrome::quiet_button(ui, group, true) {
                            self.open_dialog(Dialog::Panel(Panel::Group));
                        }
                        if chrome::quiet_button(ui, remote, true) {
                            self.pair_remote(ui.ctx());
                            self.open_dialog(Dialog::Panel(Panel::Phone));
                        }
                    };
                    if ui.available_width() >= width {
                        ui.horizontal(|ui| {
                            ui.add_space((ui.available_width() - width) * 0.5);
                            ui.spacing_mut().item_spacing.x = gap;
                            links(ui);
                        });
                    } else {
                        ui.vertical_centered(links);
                    }
                    ui.add_space(14.);
                }
                self.session_tools(ui, false);
            }
            return;
        }
        let chat = t.room.as_ref().is_some_and(|r| r.chat_enabled);
        let inline = inline_chat(ui.ctx());
        if chat && !inline {
            // The original lobby releases its scrollbar gutter when chat docks.
            ui.set_width(ui.available_width() + 9.);
        }
        ui.add_space(if ui.available_width() < 332. { 18. } else { 1. });
        if ui.ctx().content_rect().width() * chrome::scale(0) > 1000. && ui.available_width() > 455.
        {
            ui.spacing_mut().item_spacing.x = 22.;
            ui.columns(2, |col| {
                col[0].set_max_width(col[0].available_width().min(696.));
                leave = t.controls(&mut col[0], false);
                if let Some(r) = &t.room {
                    members(&mut col[1], r);
                }
            });
        } else {
            leave = ui.scope(|ui| t.controls(ui, false)).inner;
            ui.add_space(20.);
            if let Some(r) = &t.room {
                ui.scope(|ui| members(ui, r));
            }
        }
        self.session_tools(ui, false);
        if chat && inline {
            ui.add_space(20.);
            egui::Frame::NONE
                .fill(side_color(ui.visuals().dark_mode))
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().max(1.));
                    ui.set_height(if self.together.collapsed { 31. } else { 275. });
                    self.together.chat(ui, false);
                });
        }
        self.group_preferences(ui);
        if leave {
            self.session_leave(String::new());
        }
    }
    pub(super) fn session_panel(&mut self, ctx: &Context, player: bool) {
        let t = &mut self.together;
        let Some(r) = &t.room else { return };
        let chat = r.chat_enabled;
        if !player && (!chat || inline_chat(ctx)) {
            return;
        }
        let collapsed = chat && t.collapsed && !t.needs_confirmation();
        let scale = chrome::scale(0);
        let narrow = ctx.content_rect().width() * scale <= if player { 800. } else { 1000. };
        let width = if collapsed {
            52. / scale
        } else if narrow {
            260. / scale
        } else {
            320. / scale
        };
        let margin = if collapsed {
            7
        } else if narrow {
            11
        } else {
            18
        };
        let padding = if player {
            egui::Margin::same(margin)
        } else {
            egui::Margin {
                left: if collapsed { 7 } else { 19 },
                right: 7,
                top: 18,
                bottom: 18,
            }
        };
        let mut leave = false;
        egui::SidePanel::right("session sidebar")
            .exact_width(width)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(side_color(!self.lib.light))
                    .inner_margin(padding),
            )
            .show(ctx, |ui| {
                let scroll = &mut ui.spacing_mut().scroll;
                scroll.floating = true;
                scroll.floating_width = 5.;
                scroll.bar_width = 5.;
                scroll.floating_allocated_width = 9.;
                scroll.dormant_handle_opacity = 0.82;
                if player && !collapsed {
                    chrome::vertical_scroll()
                        .id_salt("session controls")
                        .show(ui, |ui| {
                            heading(ui, "Watch together", 20.);
                            ui.add_space(15.);
                            leave = ui.scope(|ui| self.together.controls(ui, true)).inner;
                            ui.add_space(14.);
                            if let Some(r) = &self.together.room {
                                members(ui, r);
                            }
                            self.session_tools(ui, true);
                            if chat {
                                ui.add_space(12.);
                                ui.separator();
                                ui.add_space(12.);
                                // The full panel scrolls on short player windows.
                                // Reserve the chat's minimum as in the desktop app.
                                ui.scope(|ui| {
                                    ui.set_height(ui.available_height().max(200.));
                                    self.together.chat(ui, false);
                                });
                            }
                        });
                } else if chat {
                    self.together.chat(ui, !player);
                }
            });
        if leave {
            self.session_leave(String::new());
            ctx.request_repaint();
        }
    }
}
