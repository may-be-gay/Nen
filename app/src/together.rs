use super::*;
use egui::{RichText, vec2};
use serde_json::{Value, json};
#[path = "room_tools.rs"]
mod room_tools;
#[path = "session.rs"]
mod session;
pub(crate) use session::WatchPoint;
pub(super) use session::valid_code;
use session::{Chat, Connection, Event, Room, Selection, millis};

const CHAT_INPUT: &str = "session chat input";

#[derive(Default)]
pub(super) struct Together {
    connection: Option<Connection>,
    room: Option<Room>,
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
    fn needs_load(&self, selection: &Selection, revised: bool) -> bool {
        self.key != Some((selection.media_id, selection.episode))
            || revised && (self.finished || selection.hash.is_none())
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
        let url = std::env::var("NEN_TOGETHER_URL")
            .unwrap_or_else(|_| "wss://together.crygup.com/session".into());
        self.connection = Some(Connection::open(ctx.clone(), url, code));
    }
    fn send(&mut self, msg: Value) -> bool {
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
                    self.room = Some(room);
                    if self.needs_confirmation() {
                        self.collapsed = false;
                    }
                }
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
    pub(super) fn session_action(&mut self, action: &str) -> bool {
        if action == "next" && self.play_from_room_queue() {
            return true;
        }
        let Some(room) = &self.together.room else {
            return false;
        };
        if action == "focus-video" {
            self.together.focus_video = true;
            return true;
        }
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
        matches!((item,r.selection.as_ref()),(Item::Series(a,n),Some(s)) if a.id==s.media_id && *n==s.episode && self.torrent.is_some())
    }
    fn session_leave(&mut self, error: String) {
        let connected = self.together.connected();
        self.record_together_history();
        self.together.disconnected(error);
        if connected {
            self.stop();
            self.cancel_source();
            self.dismiss_search();
            self.selected = None;
            self.expanded = None;
            self.dialog = None;
            self.page = "Watch together".into();
            self.notice.clear();
        }
    }
    fn session_load(&mut self, ctx: &Context, s: &Selection) {
        self.recovery = Default::default();
        self.stop();
        self.cancel_source();
        self.together.title.clear();
        self.together.error.clear();
        self.together.key = Some((s.media_id, s.episode));
        self.together.sent_source = false;
        self.together.finished = false;
        self.together.awaiting_hash = s.hash.is_none() && !self.together.can_advance();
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
            self.work(ctx, move || Msg::SessionMedia(g, catalog::by_id(id, adult)));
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
            Ok(a) if a.id == s.media_id && (a.episodes == 0 || s.episode <= a.episodes) => a,
            _ => {
                self.source_error("This episode is unavailable.".into());
                return;
            }
        };
        self.together.title = format!("{} · Episode {}", a.title, s.episode);
        self.select(a);
        self.ep = s.episode;
        self.request_playing_title(ctx);
        self.show_all_episodes = self.ep > 50;
        self.episode_data.scroll_to = Some(self.ep);
        self.set_query();
        if let Some(hash) = s.hash {
            self.dialog = Some(Dialog::Finding);
            self.prepare(&hash, None, None);
        } else {
            self.search_sources(ctx, Dialog::Finding);
        }
    }
    pub(super) fn session_tick(&mut self, ctx: &Context) {
        if self.together.connection.is_none() {
            return;
        }
        if std::mem::take(&mut self.together.focus_video) {
            // Win32 sends video clicks directly to mpv. Let keyboard shortcuts
            // work again without clearing the user's unfinished chat message.
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(CHAT_INPUT)));
        }
        if let Err(error) = self.together.receive() {
            self.session_leave(error);
            return;
        }
        let Some(r) = &self.together.room else { return };
        let Some(s) = &r.selection else { return };
        let revision = r.revision;
        let revised = self.together.revision != revision;
        if self.together.needs_load(s, revised) {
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
                Some(Dialog::Finding | Dialog::Resuming | Dialog::Sources) => "",
                Some(Dialog::SourceError) => "Could not load video. Retry loading.",
                _ => "Playback stopped.",
            };
            self.together.set_ready(false, error);
            return;
        };
        let ready = p.video_ready && p.window_ready && p.duration > 0. && !p.buffering;
        let host = r.host;
        let next = self.room_queue_available() || next_item(&p.item).is_some();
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
        let need_source = host && s.hash.is_none() && !self.together.sent_source;
        let (paused, position) = r.target(millis() + self.together.offset);
        let rate = r.playback_rate;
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
    heading(ui, "Members", 14.9);
    ui.spacing_mut().interact_size.y = 27.;
    ui.add_space(17.);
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
        ui.add_space((height / 2. - 146.).max(0.));
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 18.;
            heading(ui, "Watch together", 25.5);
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
        ui.spacing_mut().item_spacing.y = 14.;
        ui.spacing_mut().item_spacing.x = 9.;
        ui.spacing_mut().button_padding = vec2(12., 9.);
        if !player {
            heading(ui, "Controls and settings", 14.8);
            ui.add_space(16.);
        }
        self.show_error(ui);
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(36.5);
            ui.spacing_mut().item_spacing.y = 9.;
            ui.label(RichText::new("Session code").size(12.8));
            let display = if self.reveal {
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
                self.reveal = !self.reveal;
            }
            if self
                .copied
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                ui.label("Copied");
            }
        });
        let me = r.members.iter().find(|m| m.id == r.me);
        if self.needs_confirmation() {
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
            ui.add_space(if r.host { 20. } else { 3. });
            if !self.title.is_empty() {
                ui.label(&self.title);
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
                "Waiting for the host to find a source…"
            } else if self.finished {
                "Waiting for the host to choose an episode."
            } else if loading {
                "Loading episode…"
            } else if r.waiting && r.ready_check {
                "Waiting for everyone to confirm."
            } else if r.waiting {
                "Waiting for everyone to load."
            } else if r.paused {
                "Paused"
            } else {
                "Watching together"
            };
            if loading {
                ui.add_space(22.);
                ui.weak(status);
                ui.add_space(22.);
            } else if !status.is_empty() {
                ui.label(status);
            }
        }
        if r.host {
            ui.spacing_mut().item_spacing.y = 12.;
            if permission(ui, "Allow anyone to pause or resume", r.allow_pause) {
                command = Some(json!({"type":"allowPause","value":!r.allow_pause}));
            }
            ui.spacing_mut().item_spacing.y = 11.;
            if permission(ui, "Enable chat", r.chat_enabled) {
                command = Some(json!({"type":"chatEnabled","value":!r.chat_enabled}));
            }
            if r.queue.is_some() {
                if permission(ui, "Ask everyone to confirm before playing", r.ready_check) {
                    command = Some(json!({"type":"readyCheck","value":!r.ready_check}));
                }
                if permission(ui, "Pause for buffering", r.buffering_protection) {
                    command =
                        Some(json!({"type":"bufferingProtection","value":!r.buffering_protection}));
                }
            }
            ui.add_space(15.5);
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
                room_tools::recent(ui, &mut self.lib, &mut self.dirty, None);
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
        t.room_tools(ui, &mut self.lib, &mut self.dirty, None);
        if chat && inline {
            ui.add_space(20.);
            egui::Frame::NONE
                .fill(side_color(ui.visuals().dark_mode))
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().max(1.));
                    ui.set_height(if t.collapsed { 31. } else { 275. });
                    t.chat(ui, false);
                });
        }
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
                            leave = ui.scope(|ui| t.controls(ui, true)).inner;
                            ui.add_space(14.);
                            if let Some(r) = &t.room {
                                members(ui, r);
                            }
                            let current = self.playing.as_ref().and_then(|p| match &p.item {
                                Item::Series(a, _) => Some(a),
                                Item::Local(_) | Item::Edit(..) => None,
                            });
                            t.room_tools(ui, &mut self.lib, &mut self.dirty, current);
                            if chat {
                                ui.add_space(12.);
                                ui.separator();
                                ui.add_space(12.);
                                // The full panel scrolls on short player windows.
                                // Reserve the chat's minimum as in the desktop app.
                                ui.scope(|ui| {
                                    ui.set_height(ui.available_height().max(200.));
                                    t.chat(ui, false);
                                });
                            }
                        });
                } else if chat {
                    t.chat(ui, !player);
                }
            });
        if leave {
            self.session_leave(String::new());
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    impl Together {
        pub(in crate::app) fn queue_test_guest() -> Self {
            let mut t = guest();
            t.room.as_mut().unwrap().queue = Some(Vec::new());
            t
        }
    }

    fn guest() -> Together {
        Together {
            room: Some(
                serde_json::from_value(json!({
                    "code":"abcdefghijklmnopqrstuv-_","self":"g","members":[],
                    "host":false,"paused":true,"waiting":true,"position":0.,"at":10000,
                    "revision":2,"allowPause":false,"chatEnabled":true,"playbackRate":1.
                }))
                .unwrap(),
            ),
            key: Some((21, 1)),
            ..Default::default()
        }
    }

    #[test]
    fn correct_buffer_drift_while_the_clock_is_frozen() {
        let mut room = guest().room.unwrap();
        room.buffering_protection = true;
        room.members.push(session::Member {
            id: "g".into(),
            name: "Guest".into(),
            error: String::new(),
            ready: false,
            buffering: true,
            confirmed: true,
            room_tools: true,
        });
        assert!(room.needs_resync(0.25, true));
        assert!(room.needs_resync(-0.25, true));
        assert!(!room.needs_resync(0.08, true));
        assert!(!room.needs_resync(0.4, false));
        room.buffering_protection = false;
        assert!(!room.needs_resync(0.4, true));
        room.buffering_protection = true;
        room.members[0].buffering = false;
        assert!(!room.needs_resync(0.4, true));
        room.members[0].buffering = true;
        room.waiting = false;
        assert!(!room.needs_resync(0.4, true));
        room.paused = false;
        assert!(!room.needs_resync(0.4, false));
        assert!(room.needs_resync(-2.0, false));
    }

    #[test]
    fn chat_preserves_drafts_and_remasks_the_code_on_room_change() {
        let (socket, events, commands) = Connection::test_pair();
        let mut t = guest();
        t.connection = Some(socket);
        t.input = "  message  ".into();
        t.submit_chat();
        assert!(t.input.is_empty());
        t.input = "retry this".into();
        t.submit_chat();
        assert_eq!(t.input, "retry this");
        assert!(!t.error.is_empty());
        assert_eq!(
            commands.try_recv().unwrap(),
            json!({"type":"chat","text":"message"})
        );
        t.submit_chat();
        assert_eq!(commands.try_recv().unwrap()["text"], "retry this");
        assert!(t.error.is_empty() && t.input.is_empty());
        t.input = "🌙".repeat(251);
        t.submit_chat();
        assert!(commands.try_recv().is_err());
        assert!(!t.input.is_empty());

        t.reveal = true;
        t.copied = Some(Instant::now());
        let mut replacement = guest().room.unwrap();
        replacement.code = "b".repeat(24);
        events.send(Event::State(replacement)).unwrap();
        t.receive().unwrap();
        assert!(!t.reveal && t.copied.is_none());
    }

    #[test]
    fn join_masks_the_invite_and_rejects_invalid_codes_offline() {
        let ctx = Context::default();
        chrome::fonts(&ctx);
        let mut t = Together {
            join: true,
            ..Default::default()
        };
        let frame = |t: &mut Together, events: Vec<egui::Event>| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(900., 600.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| t.entry(ui));
                },
            )
        };
        for _ in 0..3 {
            frame(&mut t, vec![]);
        }
        let output = frame(&mut t, vec![egui::Event::Text("testcode".into())]);
        assert_eq!(t.code, "testcode");
        assert!(output.shapes.iter().all(|shape| {
            !matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("testcode"))
        }));
        let key = |key| {
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key,
                    pressed,
                    physical_key: None,
                    repeat: false,
                    modifiers: Default::default(),
                })
                .collect()
        };
        frame(&mut t, key(egui::Key::Enter));
        assert!(t.join && t.error.contains("24 characters") && !t.connecting());
        frame(&mut t, key(egui::Key::Escape));
        assert!(!t.join && t.code.is_empty());

        t.join = true;
        t.code = "testcode".into();
        for _ in 0..3 {
            frame(&mut t, vec![]);
        }
        let pos = egui::pos2(830., 300.);
        for pressed in [true, false] {
            frame(
                &mut t,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert!(!t.join && t.code.is_empty() && !t.connecting());
    }

    #[test]
    fn lobby_layout_and_host_permissions_at_desktop_and_compact_sizes() {
        use egui::{Event, Pos2, Rect};
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::initial(
            temp.path().to_owned(),
            File::create(temp.path().join("test.lock")).unwrap(),
            Library::default(),
            crate::library::Profiles::read(temp.path()).unwrap(),
            0,
        );
        let (socket, _events, commands) = Connection::test_pair();
        app.page = "Watch together".into();
        app.together = guest();
        app.together.connection = Some(socket);
        let ctx = Context::default();
        chrome::fonts(&ctx);
        let frame = |app: &mut App, width: f32, events: Vec<Event>| {
            let mut right = width;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    app.sidebar(ctx);
                    app.session_panel(ctx, false);
                    right = ctx.available_rect().right();
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            // Leave the same gutters as the main page.
                            ui.set_width(
                                ui.available_width() - if width <= 959. { 57. } else { 87. },
                            );
                            app.session_lobby(ui);
                        });
                },
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(label) = &shape.shape {
                        Some((
                            label.galley.text().to_owned(),
                            Rect::from_min_size(label.pos, label.galley.size()),
                        ))
                    } else {
                        None
                    }
                })
                .collect::<std::collections::HashMap<_, _>>();
            (width - right, labels)
        };
        let allow = "Allow anyone to pause or resume";
        let scale = chrome::scale(0);
        let (dock, labels) = frame(&mut app, 1280. / scale, vec![]);
        assert!((dock * scale - 320.).abs() <= 1.);
        assert!(!labels.contains_key(allow));
        assert!(labels.contains_key("Waiting for the host to choose an episode."));
        app.together.room.as_mut().unwrap().host = true;
        let width = 720. / scale;
        let (dock, labels) = frame(&mut app, width, vec![]);
        assert!((dock * scale - 260.).abs() <= 1.);
        assert!(labels[allow].right() < width - dock);
        for (label, command) in [(allow, "allowPause"), ("Enable chat", "chatEnabled")] {
            let pos = labels[label].center();
            for pressed in [true, false] {
                frame(
                    &mut app,
                    width,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            assert_eq!(
                commands.try_recv().unwrap(),
                json!({"type":command,"value":label == allow})
            );
        }
        app.together.collapsed = true;
        let (dock, labels) = frame(&mut app, width, vec![]);
        assert!((dock * scale - 52.).abs() <= 1.);
        assert!(!labels.contains_key("Send"));
        app.together.collapsed = false;
        let (dock, labels) = frame(&mut app, 500., vec![]);
        assert!(dock.abs() < 0.1);
        assert!(labels["Chat"].top() > labels["Members"].bottom());
        assert!(labels.contains_key("Send"));
        app.together.room.as_mut().unwrap().chat_enabled = false;
        let (dock, labels) = frame(&mut app, 1280. / scale, vec![]);
        assert!(dock.abs() < 0.1);
        assert!(!labels.contains_key("Send"));
    }

    #[test]
    fn guest_waits_for_hash_and_finished_guest_can_follow_a_seek() {
        let mut t = guest();
        t.awaiting_hash = true;
        let mut s = Selection {
            media_id: 21,
            episode: 1,
            hash: None,
        };
        assert!(!t.needs_load(&s, false));
        s.hash = Some("a".repeat(40));
        assert!(t.needs_load(&s, false));
        t.awaiting_hash = false;
        assert!(!t.needs_load(&s, true)); // live player seeks in place
        let (socket, _events, commands) = Connection::test_pair();
        t.connection = Some(socket);
        t.finished();
        assert_eq!(t.ready, Some((true, "")));
        assert_eq!(commands.try_recv().unwrap()["ready"], true);
        assert!(!t.needs_load(&s, false));
        assert!(t.needs_load(&s, true));
        s.episode = 2;
        assert!(t.needs_load(&s, false));
    }

    #[test]
    fn only_a_transient_guest_disconnect_preserves_the_masked_invite() {
        let mut t = guest();
        t.input = "draft".into();
        t.reveal = true;
        t.disconnected(session::CLOSED.into());
        assert!(t.join && !t.reveal && t.input.is_empty());
        assert_eq!(t.code, "abcdefghijklmnopqrstuv-_");
        for error in ["The host left the session.", ""] {
            let mut t = guest();
            t.disconnected(error.into());
            assert!(!t.join && t.code.is_empty());
        }
        let mut host = guest();
        host.room.as_mut().unwrap().host = true;
        host.disconnected(session::TIMEOUT.into());
        assert!(!host.join && host.code.is_empty());
    }
}
