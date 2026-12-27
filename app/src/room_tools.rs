//! The room service owns the live queue and played episodes. Keep resume
//! points in the current local profile. Only a host's explicit choice shares one.
use super::*;

pub(super) fn title(a: &Anime) -> String {
    let title: String = a
        .title
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(100)
        .collect();
    if title.trim().is_empty() {
        format!("Anime #{}", a.id)
    } else {
        title.trim().to_owned()
    }
}

impl Together {
    fn next_queued(&self) -> Option<(u64, &session::QueueEntry)> {
        let room = self.room.as_ref().filter(|r| r.host)?;
        let item = room.queue.as_ref()?.iter().find(|item| item.approved)?;
        Some((room.revision, item))
    }

    pub(in crate::app) fn can_queue(&self) -> bool {
        self.room.as_ref().is_some_and(|r| r.queue.is_some())
    }

    pub(in crate::app) fn needs_confirmation(&self) -> bool {
        self.room.as_ref().is_some_and(|r| {
            r.ready_check
                && r.selection.is_some()
                && r.members
                    .iter()
                    .any(|m| m.id == r.me && m.room_tools && !m.confirmed)
        })
    }

    pub(super) fn room_tools(
        &mut self,
        ui: &mut Ui,
        lib: &mut Library,
        dirty: &mut bool,
        current: Option<&Anime>,
    ) {
        let Some(r) = &self.room else { return };
        let Some(queue) = &r.queue else { return };
        let mut command = None;
        ui.add_space(14.);
        ui.separator();
        ui.add_space(7.);
        ui.spacing_mut().button_padding = vec2(10., 6.);
        ui.spacing_mut().item_spacing = vec2(7., 7.);
        let approved = queue.iter().filter(|item| item.approved).count();
        let suggestions = queue.len() - approved;
        let caption = if suggestions == 0 {
            format!("Room queue ({approved})")
        } else {
            format!("Room queue ({approved}) · {suggestions} pending")
        };
        egui::CollapsingHeader::new(RichText::new(caption).font(chrome::bold(14.)))
            .id_salt("room queue")
            .default_open(self.key.is_none())
            .show_unindented(ui, |ui| {
                if let Some(a) = current
                    && let Some((id, episode)) = self.key
                    && a.id == id
                    && let Some(n) =
                        (episode.saturating_add(1)..=a.episodes.min(10_000)).find(|&n| {
                            !queue
                                .iter()
                                .any(|entry| entry.media_id == id && entry.episode == n)
                        })
                    && !a.upcoming(n, now())
                {
                    let label = if r.host { "Add" } else { "Suggest" };
                    if ui.button(format!("{label} episode {n}")).clicked() {
                        command = Some(
                            json!({"type":"queueAdd","mediaId":id,"episode":n,"title":title(a)}),
                        );
                    }
                }
                ui.weak("Right-click an episode and select Add to room queue.");
                if queue.is_empty() {
                    ui.weak("Everyone can vote. The host approves suggestions.");
                }
                for section in [true, false] {
                    if !section && suggestions > 0 {
                        ui.add_space(4.);
                        heading(ui, "Suggestions", 13.);
                    }
                    for item in queue.iter().filter(|item| item.approved == section) {
                        ui.separator();
                        heading(ui, &item.title, 13.);
                        ui.weak(format!("Episode {} · {}", item.episode, item.name));
                        let voted = item.votes.contains(&r.me);
                        let label = format!(
                            "{} ({})",
                            if voted { "Voted" } else { "Vote" },
                            item.votes.len()
                        );
                        let action = |kind: &str| {
                            json!({
                                "type":kind, "mediaId":item.media_id,
                                "episode":item.episode, "revision":r.revision
                            })
                        };
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(egui::Button::new(label).selected(voted)).clicked() {
                                let mut vote = action("queueVote");
                                vote["value"] = json!(!voted);
                                command = Some(vote);
                            }
                            if r.host {
                                if !item.approved && ui.button("Approve").clicked() {
                                    command = Some(action("queueApprove"));
                                }
                                if ui.button("Play now").clicked() {
                                    command = Some(action("queuePlay"));
                                }
                            }
                            if (r.host || (!item.approved && item.owner == r.me))
                                && ui.button("Remove").clicked()
                            {
                                command = Some(action("queueRemove"));
                            }
                        });
                    }
                }
            });
        if !r.watch_history.is_empty() {
            egui::CollapsingHeader::new(RichText::new("Room history").font(chrome::bold(14.)))
                .id_salt("room history")
                .show_unindented(ui, |ui| {
                    for point in &r.watch_history {
                        ui.separator();
                        if let Some(msg) = history_item(ui, point, r.host) {
                            command = Some(msg);
                        }
                    }
                });
        }
        if let Some(msg) = recent(ui, lib, dirty, Some(r.host)) {
            command = Some(msg);
        }
        if let Some(msg) = command {
            self.send(msg);
        }
    }
}

fn history_item(ui: &mut Ui, point: &WatchPoint, host: bool) -> Option<Value> {
    heading(ui, &point.title, 13.);
    let status = if point.completed {
        "Finished".into()
    } else {
        stamp(point.position)
    };
    ui.weak(format!("Episode {} · {status}", point.episode));
    if host
        && ui
            .button(if point.completed {
                "Watch again"
            } else {
                "Resume together"
            })
            .clicked()
    {
        return Some(
            json!({"type":"select", "mediaId":point.media_id, "episode":point.episode,
            "title":point.title, "position":if point.completed {0.} else {point.position}}),
        );
    }
    None
}

pub(super) fn recent(
    ui: &mut Ui,
    lib: &mut Library,
    dirty: &mut bool,
    host: Option<bool>,
) -> Option<Value> {
    if lib.private || lib.together_history.is_empty() {
        return None;
    }
    let mut command = None;
    let mut remove = None;
    ui.add_space(8.);
    egui::CollapsingHeader::new(RichText::new("My Watch together history").font(chrome::bold(14.)))
        .id_salt("local room history")
        .show_unindented(ui, |ui| {
            ui.weak(if host == Some(true) {
                "Only you see this list. Select an episode to play it for everyone."
            } else {
                "Only you see this list. Create a session to resume with others."
            });
            for (i, point) in lib
                .together_history
                .iter()
                .enumerate()
                .filter(|(_, p)| p.valid())
                .take(30)
            {
                ui.separator();
                if let Some(msg) = history_item(ui, point, host == Some(true)) {
                    command = Some(msg);
                }
                if ui.small_button("Forget").clicked() {
                    remove = Some(i);
                }
            }
        });
    if let Some(i) = remove {
        lib.together_history.remove(i);
        *dirty = true;
    }
    command
}

fn remember(lib: &mut Library, point: WatchPoint) -> bool {
    if lib.private || !point.valid() {
        return false;
    }
    lib.together_history
        .retain(|p| p.media_id != point.media_id || p.episode != point.episode);
    lib.together_history.insert(0, point);
    lib.together_history.truncate(30);
    true
}

impl App {
    pub(in crate::app) fn record_together_history(&mut self) {
        let Some(p) = &self.playing else { return };
        if !self.together.connected()
            || self.lib.private
            || p.private
            || !p.video_ready
            || p.duration <= 0.
            || (!p.end && p.position <= 0.)
        {
            return;
        }
        let Item::Series(a, ep) = &p.item else { return };
        let point = WatchPoint {
            media_id: a.id,
            episode: *ep,
            title: title(a),
            completed: p.end,
            position: if p.end {
                0.
            } else {
                p.position.clamp(0., 86400.)
            },
        };
        self.dirty |= remember(&mut self.lib, point);
    }

    pub(in crate::app) fn queue_episode(&mut self, a: &Anime, ep: u32) {
        if !self.together.can_queue() || a.upcoming(ep, now()) {
            return;
        }
        let host = self.together.can_advance();
        if self
            .together
            .send(json!({"type":"queueAdd","mediaId":a.id,"episode":ep,"title":title(a)}))
        {
            self.notice = if host {
                "Sent to the room queue."
            } else {
                "Suggestion sent to the host."
            }
            .into();
        }
    }

    pub(in crate::app) fn room_queue_available(&self) -> bool {
        self.together.next_queued().is_some()
    }

    pub(in crate::app) fn play_from_room_queue(&mut self) -> bool {
        let Some((revision, item)) = self.together.next_queued() else {
            return false;
        };
        let msg = json!({"type":"queuePlay","revision":revision,"mediaId":item.media_id,"episode":item.episode});
        if !self.together.send(msg) {
            return false;
        }
        if self.playing.as_ref().is_some_and(|p| p.end) {
            // Stop the finished player once. A manual Next can keep playing
            // until the authoritative selection update arrives.
            self.stop();
            self.cancel_source();
            self.dialog = Some(Dialog::Finding);
        }
        true
    }
}
