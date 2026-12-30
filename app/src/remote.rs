//! An outgoing, temporary connection. Never forward an arbitrary player command.
use super::*;
use serde_json::{Value, json};
use together::session::{Connection, Event};

#[derive(Default)]
enum Pairing {
    #[default]
    Off,
    Waiting,
    Code(String),
    Confirm(String),
    Approved,
    Paired,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Controls {
    state: &'static str,
    next: bool,
    seek: bool,
    skip: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Phone {
    link: Option<Connection>,
    pairing: Pairing,
    last: Option<Controls>,
    offer: u32,
    error: bool,
    qr: Option<egui::TextureHandle>,
}

fn digits(value: &Value, n: usize) -> Option<String> {
    let s = value.as_str()?;
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.to_owned())
}

impl Phone {
    pub(super) fn paired(&self) -> bool {
        matches!(self.pairing, Pairing::Paired)
    }
    fn start(&mut self, ctx: &Context) {
        if self.link.is_none() {
            self.error = false;
            self.pairing = Pairing::Waiting;
            self.link = Some(Connection::companion(ctx, json!({"type":"remote"})));
        }
    }
    fn receive(&mut self, packet: Value) -> Result<Option<Value>> {
        let invalid = "The remote disconnected.";
        match (&self.pairing, packet["event"].as_str()) {
            (Pairing::Waiting, Some("code")) => {
                self.pairing = Pairing::Code(digits(&packet["code"], 8).ok_or(invalid)?)
            }
            (Pairing::Code(_), Some("request")) => {
                self.pairing = Pairing::Confirm(digits(&packet["check"], 4).ok_or(invalid)?)
            }
            (Pairing::Approved, Some("paired")) => self.pairing = Pairing::Paired,
            (Pairing::Paired, Some("command")) => return Ok(Some(packet)),
            _ => return Err(invalid.into()),
        }
        Ok(None)
    }
    fn failed(&mut self) {
        *self = Self {
            error: true,
            ..Default::default()
        };
    }
}

// Only the public remote page goes in the image. The short-lived code
// stays on this screen and still requires approval on the desktop.
fn address_code(ctx: &Context, address: &str) -> Option<egui::TextureHandle> {
    use qrcodegen::{QrCode, QrCodeEcc};
    let qr = QrCode::encode_text(address, QrCodeEcc::Medium).ok()?;
    let n = qr.size() as usize + 8;
    let mut pixels = egui::ColorImage::filled([n, n], egui::Color32::WHITE);
    for y in 0..qr.size() {
        for x in 0..qr.size() {
            if qr.get_module(x, y) {
                pixels[(x as usize + 4, y as usize + 4)] = egui::Color32::BLACK;
            }
        }
    }
    Some(ctx.load_texture("Phone remote", pixels, egui::TextureOptions::NEAREST))
}

impl App {
    pub(super) fn pair_remote(&mut self, ctx: &Context) {
        if !self.lib.private {
            self.phone.start(ctx);
        }
    }
    pub(super) fn phone_preferences(&mut self, ui: &mut Ui) -> bool {
        if self.lib.private || self.playing.as_ref().is_some_and(|p| p.private) {
            return false;
        }
        let popup = self.dialog == Some(Dialog::Panel(Panel::Phone));
        let phone = &mut self.phone;
        let mut close = false;
        ui.push_id("remote", |ui| {
            ui.spacing_mut().item_spacing.y = 8.;
            let confirm = matches!(phone.pairing, Pairing::Confirm(_));
            let pairing = phone.link.is_some() && !phone.paired();
            if !popup || !pairing {
                ui.horizontal_wrapped(|ui| {
                    ui.set_row_height(32.);
                    if !popup {
                        panels::heading(ui, "Phone remote");
                    }
                    if phone.paired() {
                        panels::caption(ui, "Connected");
                    } else if phone.error {
                        panels::caption(ui, "Disconnected");
                    }
                    if confirm {
                        return;
                    }
                    let (icon, label) = match phone.pairing {
                        Pairing::Paired => ("Phone", "Disconnect"),
                        Pairing::Off if phone.error => ("Refresh", "Try again"),
                        Pairing::Off => ("Phone", if popup { "Pair phone" } else { "Pair" }),
                        _ => ("Close", "Cancel"),
                    };
                    if ui.available_size_before_wrap().x < panels::action_width(ui, label) {
                        ui.end_row();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if chrome::tool(ui, icon, label, false, false).clicked() {
                            if phone.link.is_some() {
                                *phone = Default::default();
                                close = popup;
                            } else {
                                phone.start(ui.ctx());
                            }
                        }
                    });
                });
            }
            if !pairing || phone.link.is_none() {
                return;
            }
            match &phone.pairing {
                Pairing::Waiting | Pairing::Approved => {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(dialogs::loading_marker(ui.ctx())).monospace(),
                        );
                        panels::caption(ui, "Connecting");
                    });
                }
                Pairing::Code(code) => {
                    let address = together::server_url()
                        .trim_end_matches("/session")
                        .replacen("wss://", "https://", 1)
                        .replacen("ws://", "http://", 1)
                        + "/remote";
                    if phone.qr.is_none() {
                        phone.qr = address_code(ui.ctx(), &address);
                    }
                    let stacked = ui.available_width() < 288.;
                    let layout = if stacked {
                        egui::Layout::top_down(egui::Align::Min)
                    } else {
                        egui::Layout::left_to_right(egui::Align::Min)
                    };
                    ui.with_layout(layout, |ui| {
                        if let Some(qr) = &phone.qr {
                            // Use an integer number of screen pixels for every QR module.
                            let unit = qr.size()[0] as f32 / ui.ctx().pixels_per_point();
                            let limit = ui.available_width().min(
                                if stacked || ui.available_width() >= 346. {
                                    138.
                                } else {
                                    114.
                                },
                            );
                            let size = ((limit / unit).floor().max(1.) * unit).min(limit);
                            ui.add(
                                egui::Image::new(qr)
                                    .fit_to_exact_size(egui::vec2(size, size))
                                    .corner_radius(4)
                                    .alt_text("Open the phone remote"),
                            );
                            if !stacked {
                                ui.add_space(7.);
                            }
                        }
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 4.;
                            ui.label(
                                egui::RichText::new(format!("{}  {}", &code[..4], &code[4..]))
                                    .font(chrome::bold(24.)),
                            );
                            panels::caption(ui, "Enter on your phone within 2 minutes.");
                            ui.add_space(1.);
                            if ui
                                .add(egui::Link::new(address.trim_start_matches("https://")))
                                .on_hover_text("Copy address")
                                .clicked()
                            {
                                ui.ctx().copy_text(address);
                            }
                        });
                    });
                }
                Pairing::Confirm(check) => {
                    panels::caption(ui, "Check that this code matches your phone.");
                    ui.label(egui::RichText::new(check).font(chrome::bold(24.)));
                    ui.label("Allow playback and search for up to 4 hours?");
                }
                Pairing::Off | Pairing::Paired => {}
            }
            if !popup && !confirm {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if confirm && panels::action(ui, "Complete", "Allow", true).clicked() {
                    if phone
                        .link
                        .as_ref()
                        .is_some_and(|c| c.send(json!({"type":"approve"})).is_ok())
                    {
                        phone.pairing = Pairing::Approved;
                    } else {
                        phone.failed();
                    }
                }
                if chrome::quiet_button(ui, if confirm { "Decline" } else { "Cancel" }, false) {
                    *phone = Default::default();
                    close = popup;
                }
            });
        });
        close
    }

    fn phone_state(&self) -> Controls {
        let busy = Controls {
            state: "busy",
            next: false,
            seek: false,
            skip: None,
        };
        if self.dialog.is_some() || self.source_switch.is_some() || self.lib.private {
            return busy;
        }
        let Some(p) = &self.playing else {
            return if self.together.connecting() || self.switching_episode() {
                busy
            } else {
                Controls {
                    state: "idle",
                    ..busy
                }
            };
        };
        if p.private || !p.video_ready || p.duration <= 0. || p.end {
            return busy;
        }
        let host = self.together.can_advance();
        if !host && self.together.room.as_ref().is_none_or(|r| !r.allow_pause) {
            return busy;
        }
        Controls {
            state: if p.paused { "paused" } else { "playing" },
            next: host && self.has_next_video(&p.item),
            seek: host,
            skip: if host && p.phone && !p.panel_open {
                p.phone_skip
            } else {
                None
            },
        }
    }

    fn phone_command(&mut self, ctx: &Context, packet: Value) {
        let action = packet["action"].as_str().unwrap_or_default();
        let Controls {
            state,
            next,
            seek: can_seek,
            skip,
        } = self.phone_state();
        if action == "search" && state == "idle" {
            if let Some(q) = packet["text"].as_str().map(str::trim)
                && !q.is_empty()
                && q.encode_utf16().count() <= 120
                && !q.contains("://")
                && !q.chars().any(char::is_control)
            {
                self.query = q.to_owned();
                self.choose_search(ctx, None, None);
            }
            return;
        }
        if !matches!(state, "paused" | "playing") {
            return;
        }
        let Some(p) = &self.playing else { return };
        let command = match action {
            "play" if p.paused => json!(["set_property", "pause", false]),
            "pause" if !p.paused => json!(["set_property", "pause", true]),
            "skip" if can_seek && self.phone.paired() => {
                // Each offer expires when the marker or active episode changes.
                // mpv rechecks its current position and applies its normal skip.
                if let Some(kind) = skip
                    && packet["offer"].as_u64() == Some(u64::from(self.phone.offer))
                    && self.phone.last.is_some_and(|last| last.skip == skip)
                {
                    let _ = p
                        .player
                        .control(json!(["script-message", "nen-phone-skip", kind]));
                }
                return;
            }
            "next" if next => {
                self.player_action(ctx, "next");
                return;
            }
            "backward" | "forward" if can_seek => {
                let to = (p.position + if action == "forward" { 10. } else { -10. })
                    .clamp(0., (p.duration - 0.1).max(0.));
                if self.together.connected() {
                    self.session_action(&format!("seek:{to}"));
                    return;
                }
                json!(["seek", to, "absolute+exact"])
            }
            _ => return,
        };
        if self.together.connected() {
            if self
                .together
                .room
                .as_ref()
                .is_some_and(|r| r.paused == (action == "play"))
            {
                self.session_action("pause");
            }
        } else {
            let _ = p.player.control(command);
        }
    }

    pub(super) fn phone_tick(&mut self, ctx: &Context) {
        if self.lib.private || self.playing.as_ref().is_some_and(|p| p.private) {
            self.phone = Default::default();
        }
        while let Some(connection) = self.phone.link.as_ref() {
            match connection.rx.try_recv() {
                Ok(Event::Companion { data }) => match self.phone.receive(data) {
                    Ok(Some(packet)) => self.phone_command(ctx, packet),
                    Ok(None) => {}
                    Err(_) => self.phone.failed(),
                },
                Ok(Event::Pong { .. }) => {}
                Err(mpsc::TryRecvError::Empty) => break,
                _ => self.phone.failed(),
            }
        }
        let paired = matches!(self.phone.pairing, Pairing::Paired);
        if paired {
            let flags = self.phone_state();
            if self.phone.last != Some(flags) {
                let Controls {
                    state,
                    next,
                    seek,
                    skip,
                } = flags;
                let mut packet =
                    json!({"type":"remoteState","state":state,"next":next,"seek":seek});
                if let Some(kind) = skip {
                    if self.phone.last.is_none_or(|last| last.skip != skip) {
                        self.phone.offer = self.phone.offer.wrapping_add(1).max(1);
                    }
                    packet["skip"] = json!(kind);
                    packet["offer"] = json!(self.phone.offer);
                }
                if self
                    .phone
                    .link
                    .as_ref()
                    .is_none_or(|c| c.send(packet).is_err())
                {
                    self.phone.failed();
                } else {
                    self.phone.last = Some(flags);
                }
            }
        }
        if let Some(p) = self.playing.as_mut().filter(|p| p.video_ready)
            && p.phone != paired
            && p.player
                .control(json!([
                    "script-message",
                    "nen-phone",
                    if paired { "on" } else { "off" }
                ]))
                .is_ok()
        {
            p.phone = paired;
            p.phone_skip = None;
        }
    }
}
