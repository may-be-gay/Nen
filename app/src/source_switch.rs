//! Keep the old player and its stream alive until another video is ready.
use super::*;
use serde_json::json;

pub(super) struct SourceSwitch {
    pub(super) original: Playing,
    pub(super) wrong: bool,
    torrent: Option<Torrent>,
    pub(super) file: Option<usize>,
    prepared: preparation::Preparation,
    edit_attempts: edition::Attempts,
    results: Vec<Release>,
    matched: usize,
    query: String,
    backdrop: Option<TextureHandle>,
    hide_by: Option<Instant>,
}

impl App {
    pub(super) fn switching_hash(&self) -> Option<&str> {
        let previous = self.source_switch.as_ref()?;
        #[cfg(all(debug_assertions, feature = "player-fixture"))]
        if self.fixture_active() {
            return Some(self.fixture_hash(previous.file));
        }
        previous.torrent.as_ref().map(|t| t.hash.as_str())
    }

    pub(super) fn change_source(&mut self, ctx: &Context) {
        if self.source_switch.is_some() || self.together.connected() {
            return;
        }
        let Some(p) = &self.playing else { return };
        let (a, episode, edited) = match &p.item {
            Item::Series(a, n) => (a, Some(*n), None),
            Item::Edit(a, edit, _) => (a, None, Some(*edit)),
            Item::Local(_) => return,
        };
        if p.end || !p.video_ready || !p.window_ready {
            return;
        }
        if self
            .selected
            .as_ref()
            .is_none_or(|selected| selected.id != a.id)
        {
            self.selected = Some(Arc::new(a.clone()));
        }
        let policy = episode.map(|ep| self.lib.source_policy(a.id, ep));
        let wrong = episode.is_some_and(|ep| {
            self.current_source_hash()
                .is_some_and(|hash| self.lib.reported(a.id, ep, hash))
        });
        if p.player
            .control(json!(["set_property", "pause", true]))
            .is_err()
        {
            return;
        }
        let _ = p.player.control(json!(["source-backdrop"]));
        p.player.host.suspend_input();
        self.record();
        let mut original = self.playing.take().unwrap();
        // A search invalidates in-flight prefetches. Keep completed work,
        // and let the next stats poll retry an unfinished prefetch on return.
        original.download_complete = false;
        self.source_switch = Some(Box::new(SourceSwitch {
            original,
            wrong,
            torrent: self.torrent.take(),
            file: self.file_choice.take(),
            prepared: self.take_prepared(),
            edit_attempts: std::mem::take(&mut self.edition.attempts),
            results: self.results_rel.clone(),
            matched: self.matched_releases,
            query: self.source_query.clone(),
            backdrop: None,
            hide_by: Some(Instant::now() + Duration::from_millis(120)),
        }));
        if let Some(edit) = edited {
            self.edition.pending = Some(edit);
            self.dialog = Some(Dialog::Sources);
            ctx.request_repaint();
            return;
        }
        if let Some((ep, policy)) = episode.zip(policy) {
            self.ep = ep;
            policy.filter(&mut self.results_rel);
        }
        self.matched_releases = self.results_rel.partition_point(|r| r.target.is_some());
        if self.results_rel.is_empty() {
            self.set_query();
            self.sources(ctx);
        } else {
            self.show_releases();
        }
        ctx.request_repaint();
    }

    pub(super) fn return_to_source(&mut self) {
        let Some(previous) = self.source_switch.take() else {
            return;
        };
        // Invalidate outstanding file and URL responses before restoring the
        // original indices. Never record an unconfirmed replacement.
        self.playing = None;
        self.cancel_source();
        self.edition.attempts = previous.edit_attempts;
        self.recovery.reset_clock();
        self.torrent = previous.torrent;
        self.file_choice = previous.file;
        self.preparation = previous.prepared;
        self.results_rel = previous.results;
        self.matched_releases = previous.matched;
        self.source_query = previous.query;
        self.playing = Some(previous.original);
        self.dialog = None;
        self.notice.clear();
        self.restore_pause();
        self.send_window_state();
        self.repaint.request_repaint();
    }

    fn restore_pause(&self) {
        if let Some(p) = &self.playing {
            let _ = p.player.control(json!(["set_property", "pause", p.paused]));
        }
    }

    pub(super) fn confirm_source(&mut self) {
        if let Some(p) = &mut self.playing
            && p.window_ready
            && p.video_ready
            && !matches!(p.item, Item::Edit(_, edit, _) if !edit.matches_duration(p.duration))
            && !p.buffering
            && !p.end
            && let Some(previous) = self.source_switch.take()
        {
            p.paused = previous.original.paused;
            self.restore_pause();
        }
    }

    pub(super) fn source_screen(&mut self, ctx: &Context) {
        let Some(previous) = &mut self.source_switch else {
            return;
        };
        // Never route a delayed player click to a new source. While the
        // original is suspended, only its final position and still are useful.
        for event in previous.original.player.events.try_iter() {
            match event {
                Update::Position(pos) => previous.original.position = pos,
                Update::SourceBackdrop(image) => {
                    previous.backdrop =
                        Some(ctx.load_texture("paused frame", image, Default::default()));
                }
                _ => {}
            }
        }
        // Keep the native video visible until the paused frame can replace it.
        // A slow or failed snapshot must not block the picker.
        if let Some(deadline) = previous.hide_by {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if previous.backdrop.is_none() && !remaining.is_zero() {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.return_to_source();
                } else {
                    ctx.request_repaint_after(remaining);
                }
                return;
            }
            previous.original.player.host.hide();
            previous.hide_by = None;
        }
        let starting = self.playing.is_some();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ctx, |ui| {
                if starting {
                    Self::show_loading(ctx, ui);
                } else if let Some(frame) = &previous.backdrop {
                    let bounds = ui.max_rect();
                    let dims = frame.size_vec2();
                    let scale = (bounds.width() / dims.x).min(bounds.height() / dims.y);
                    ui.painter().image(
                        frame.id(),
                        egui::Rect::from_center_size(bounds.center(), dims * scale),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        Color32::WHITE,
                    );
                }
            });
        #[cfg(all(debug_assertions, feature = "player-fixture"))]
        let capture = previous.backdrop.is_some() && !starting;
        if let Some(dialog) = self.dialog {
            self.show_dialog(ctx, dialog);
            #[cfg(all(debug_assertions, feature = "player-fixture"))]
            if capture && self.fixture_active() {
                self.capture_picker(ctx);
            }
        } else if !starting || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.return_to_source();
        }
    }

    pub(super) fn show_loading(ctx: &Context, ui: &Ui) {
        ui.painter().text(
            ui.max_rect().center(),
            egui::Align2::CENTER_CENTER,
            format!("{}    Loading", dialogs::loading_marker(ctx)),
            egui::FontId::proportional(14.),
            Color32::WHITE,
        );
    }
}
