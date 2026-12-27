//! Keep the transfer queue running on the normal event loop while hidden.
use super::*;
use crate::tray::{Action, Tray};
use egui::ViewportCommand;

#[derive(Default)]
pub(in crate::app) struct Closing {
    tray: Option<Tray>,
    confirm: bool,
    show_downloads: bool,
    exiting: bool,
    pub(super) finished: bool,
    pub(super) quit_pending: bool,
    tray_error: Option<String>,
}

impl App {
    pub(in crate::app) fn unfinished_downloads(&self) -> bool {
        self.transfer.is_some() || self.downloads.busy()
    }

    pub(super) fn tray_text(&self) -> String {
        // No file names or titles in the Windows shell, including private playback.
        let pending = self.downloads.queue.len();
        let mut text = if let Some(job) = &self.transfer {
            match &job.phase {
                Phase::Saving(_) => "Nen · Saving video".into(),
                Phase::Direct(_) | Phase::Writing(..) if job.expected > 0 => {
                    let copied = job.copied();
                    let percent = (copied.saturating_mul(100) / job.expected).min(99);
                    if copied > 0 && percent == 0 {
                        "Nen · Downloading <1%".into()
                    } else {
                        format!("Nen · Downloading {percent}%")
                    }
                }
                _ => "Nen · Preparing download".into(),
            }
        } else if crate::network::status().is_err()
            && self
                .downloads
                .queue
                .iter()
                .any(|t| matches!(t.phase, Phase::Queued))
        {
            "Nen · Waiting for network".into()
        } else if self.closing.finished {
            "Nen · Downloads complete".into()
        } else {
            "Nen".to_owned()
        };
        if pending > 0 {
            let paused = self
                .downloads
                .queue
                .iter()
                .filter(|t| matches!(t.phase, Phase::Paused))
                .count();
            let failed = self
                .downloads
                .queue
                .iter()
                .filter(|t| matches!(t.phase, Phase::Failed(_)))
                .count();
            for (count, label) in [
                (pending - paused - failed, "queued"),
                (paused, "paused"),
                (failed, "failed"),
            ] {
                if count > 0 {
                    text.push_str(&format!(" · {count} {label}"));
                }
            }
        }
        text
    }

    fn minimize_to_tray(&mut self, ctx: &Context) {
        match Tray::new(self.parent, ctx, &self.tray_text(), &self.root) {
            Ok(tray) => {
                self.closing.tray = Some(tray);
                self.closing.tray_error = None;
                self.closing.confirm = false;
                self.closing.show_downloads = false;
                if let Some(p) = &self.playing
                    && !self.together.connected()
                {
                    let _ = p
                        .player
                        .control(serde_json::json!(["set_property", "pause", true]));
                }
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
            Err(error) => {
                // Keep a usable window even if Explorer is unavailable.
                self.closing.tray_error = Some(error);
                self.closing.confirm = true;
            }
        }
    }

    pub(super) fn restore_from_tray(&mut self, ctx: &Context, action: Action) {
        self.closing.tray = None;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        match action {
            Action::Quit if self.unfinished_downloads() => self.closing.confirm = true,
            Action::Quit => self.exit_nen(ctx),
            Action::Downloads => self.closing.show_downloads = true,
            Action::Failed => self.player_notice("The Windows tray icon is unavailable."),
            Action::Show => {}
        }
        ctx.request_repaint();
    }

    pub(in crate::app) fn exit_nen(&mut self, ctx: &Context) {
        self.closing.exiting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
        ctx.request_repaint();
    }

    fn can_exit_after_downloads(&self) -> bool {
        self.closing.quit_pending
            && self.lib.exit_after_downloads
            && !self.unfinished_downloads()
            && (self.dialog != Some(Dialog::Batch) || self.in_tray())
            && self.source_switch.is_none()
            && self.waiting.is_none()
            && !self.together.connected()
            && !self.switching_episode()
            && (self.playing.is_none() || self.closing.tray.is_some())
    }

    // Return true when the normal screen must not receive input this frame.
    pub(in crate::app) fn download_window(&mut self, ctx: &Context) -> bool {
        if self.closing.exiting {
            return true;
        }
        if let Some(action) = self.closing.tray.as_mut().and_then(Tray::poll) {
            self.restore_from_tray(ctx, action);
            return true;
        }
        if self.can_exit_after_downloads() {
            if self.dirty {
                self.save();
            }
            if !self.dirty {
                self.exit_nen(ctx);
                return true;
            }
            self.closing.quit_pending = false;
            if self.closing.tray.is_some() {
                self.restore_from_tray(ctx, Action::Show);
            }
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !(self.mini && self.playing.is_some())
            && (self.closing.confirm || self.lib.close_to_tray || self.unfinished_downloads())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !self.closing.confirm && self.lib.close_to_tray && self.closing.tray.is_none() {
                self.minimize_to_tray(ctx);
            } else if self.closing.tray.is_none() {
                self.closing.confirm = true;
            }
        }
        if self.in_tray() {
            let text = self.tray_text();
            if let Some(tray) = &mut self.closing.tray {
                tray.update(&text);
            }
            return true;
        }
        if !self.closing.confirm && !self.closing.show_downloads {
            return false;
        }
        // mpv owns a native child window above the main drawing surface.
        if let Some(p) = &self.playing {
            p.player.host.suspend_input();
            p.player.host.hide();
        }
        egui::CentralPanel::default().show(ctx, |_| {});
        if self.closing.confirm {
            self.confirm_download_exit(ctx);
        } else {
            self.tray_downloads(ctx);
        }
        true
    }

    pub(in crate::app) fn in_tray(&self) -> bool {
        self.closing.tray.is_some()
    }

    fn confirm_download_exit(&mut self, ctx: &Context) {
        let busy = self.unfinished_downloads();
        let saving = self
            .transfer
            .as_ref()
            .is_some_and(|j| matches!(j.phase, Phase::Saving(_)));
        let error = self.closing.tray_error.clone();
        let mut hide = false;
        // Keep the original dialog and any pending source selection on Cancel.
        let original = self.dialog;
        let title = if busy {
            "Quit with unfinished downloads?"
        } else {
            "Quit Nen?"
        };
        let answer = self.settings_prompt(ctx, title, |ui| {
            if let Some(msg) = &error {
                ui.label(msg);
            }
            if saving {
                ui.label("Nen is saving a video. Wait for the save to finish before quitting.");
            } else if busy {
                ui.label("Quitting cancels unfinished downloads and removes partial files.");
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Keep open").clicked() {
                    return Some(false);
                }
                if busy && error.is_none() && ui.button("Minimize to tray").clicked() {
                    hide = true;
                    return Some(false);
                }
                let quit = if busy {
                    "Cancel downloads and quit"
                } else {
                    "Quit Nen"
                };
                ui.add_enabled(!saving, egui::Button::new(quit))
                    .clicked()
                    .then_some(true)
            })
            .inner
        });
        self.dialog = original;
        if let Some(quit) = answer {
            self.closing.confirm = false;
            self.closing.tray_error = None;
            if quit {
                self.exit_nen(ctx);
            } else if hide {
                self.minimize_to_tray(ctx);
            }
            ctx.request_repaint();
        }
    }

    fn tray_downloads(&mut self, ctx: &Context) {
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("tray-downloads"))
            .frame(
                egui::Frame::window(&ctx.style())
                    .inner_margin(22)
                    .corner_radius(7),
            )
            .show(ctx, |ui| {
                ui.set_width(510_f32.min(ctx.content_rect().width() * 0.85));
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Downloads").font(chrome::bold(20.)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = chrome::quiet_button(ui, "Close", false);
                    });
                });
                ui.add_space(8.);
                chrome::vertical_scroll()
                    .max_height(ctx.content_rect().height() * 0.65)
                    .show(ui, |ui| {
                        self.download_rows(ui);
                    });
            });
        if close || dialogs::dismiss_modal(&modal) {
            self.closing.show_downloads = false;
            ctx.request_repaint();
        }
    }
}
