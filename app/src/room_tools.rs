//! The room service owns the live queue and played episodes. Keep resume
//! points in the current local profile. Only a host's explicit choice shares one.
use super::*;
use egui::{Align2, FontId, Rect, Sense, pos2};

// A room supplies IDs and titles only. Draw posters from Nen's own catalog
// after releasing the room borrow, respecting the scroll and disclosure clips.
#[derive(Default)]
struct Posters(Vec<(u64, Rect, Rect)>);

#[derive(Default)]
pub(super) struct RoomArt {
    titles: std::collections::VecDeque<(u64, Option<Anime>)>,
    pending: Option<mpsc::Receiver<(u64, Option<Anime>)>>,
}

impl RoomArt {
    fn lookup(
        &mut self,
        ctx: &Context,
        catalog: &catalog::offline::Store,
        id: u64,
    ) -> Option<&Anime> {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.titles.push_front(result);
                    self.titles.truncate(80);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some((_, cached)) = self.titles.iter().find(|(key, _)| *key == id) {
            return cached.as_ref();
        }
        // The first catalog read can involve disk IO. Resolve one visible
        // title at a time without sending any room or profile data.
        if self.pending.is_none() {
            let (tx, rx) = mpsc::channel();
            let catalog = catalog.clone();
            let ctx = ctx.clone();
            self.pending = Some(rx);
            thread::spawn(move || {
                if tx.send((id, catalog.title(id, false))).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
        None
    }
}

impl App {
    pub(in crate::app) fn room_poster(&mut self, ui: &Ui, id: u64, rect: Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let art = self
            .lib
            .entries
            .get(&id)
            .map(|e| &e.anime)
            .into_iter()
            .chain(self.selected.as_deref())
            .chain(self.trending.iter())
            .chain(self.results.iter())
            .chain(self.shelves.values().flat_map(|s| s.iter()))
            .find(|a| a.id == id && !a.cover.is_empty())
            .or_else(|| {
                if self.lib.private {
                    None
                } else {
                    self.together.art.lookup(ui.ctx(), &self.offline, id)
                }
            })
            .filter(|a| {
                !a.cover.is_empty()
                    && (self.lib.show_adult || !a.adult && !a.genres.iter().any(|g| g == "Ecchi"))
            });
        ui.painter().rect_filled(rect, 4., ui.visuals().panel_fill);
        if let Some(a) = art {
            let card = if self.lib.spoiler_protection {
                a.clone()
            } else {
                Anime {
                    id,
                    cover: a.cover.clone(),
                    ..Default::default()
                }
            };
            self.poster(ui, &card, rect, 1.);
        } else {
            chrome::icon(ui, "Player", rect.center(), ui.visuals().weak_text_color());
        }
    }

    pub(super) fn session_tools(&mut self, ui: &mut Ui, player: bool) {
        let mut posters = Posters::default();
        if self.together.connected() {
            let current = self.playing.as_ref().and_then(|p| match &p.item {
                Item::Series(a, _) if player => Some(a),
                _ => None,
            });
            self.together
                .room_tools(ui, &mut self.lib, &mut self.dirty, current, &mut posters);
        } else {
            recent(ui, &mut self.lib, &mut self.dirty, None, &mut posters);
        }
        let clip = ui.clip_rect();
        for (id, rect, row_clip) in posters.0 {
            ui.set_clip_rect(row_clip.intersect(clip));
            self.room_poster(ui, id, rect);
        }
        ui.set_clip_rect(clip);
    }
}

type Action = (&'static str, &'static str, &'static str);

fn episode_row(
    ui: &mut Ui,
    posters: &mut Posters,
    id: u64,
    title: &str,
    detail: &str,
    vote: Option<(usize, bool)>,
    actions: &[Action],
) -> Option<&'static str> {
    let width = ui.available_width().max(1.);
    // Only the host can play a queue item. Keep ordering and removal
    // behind a separate target so neither can be mistaken for a vote.
    let menu_at = actions
        .iter()
        .position(|action| matches!(action.2, "queueFirst" | "queueRemove"))
        .unwrap_or(actions.len());
    let (primary, more) = actions.split_at(menu_at);
    let slots = primary.len() + usize::from(!more.is_empty());
    let controls = slots as f32 * 35.;
    let vote_width = if vote.is_some() { 52. } else { 0. };
    let stacked = controls > 0. && width < controls + vote_width + 170.;
    let height = if stacked { 94. } else { 61. };
    let (row, slot) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let body = Rect::from_min_size(
        row.min,
        vec2(if stacked { width } else { width - controls }, 60.),
    );
    let mut selected = None;
    let fg = ui.visuals().text_color();
    let muted = ui.visuals().weak_text_color();
    let play = vote.is_none() && actions.iter().any(|(_, _, kind)| *kind == "select");
    let active = vote.is_some() || play;
    let hit = ui.interact(
        body,
        slot.id.with("body"),
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let label = match vote {
        Some((_, true)) => "Remove vote",
        Some(_) => "Vote",
        None if play => actions[0].1,
        None => "",
    };
    if let Some((count, voted)) = vote {
        hit.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                true,
                voted,
                format!("{label} · {title} · {detail} · {count} votes"),
            )
        });
    } else {
        let kind = if play {
            egui::WidgetType::Button
        } else {
            egui::WidgetType::Label
        };
        hit.widget_info(|| {
            egui::WidgetInfo::labeled(kind, true, format!("{label} {title} · {detail}"))
        });
    }
    if active {
        if hit.gained_focus() {
            hit.scroll_to_me(None);
        }
        let t = chrome::transition(
            ui.ctx(),
            hit.id.with("hover"),
            hit.hovered() || hit.has_focus(),
            0.12,
        );
        if t > 0. {
            ui.painter().rect_filled(
                body,
                5.,
                ui.visuals().widgets.hovered.weak_bg_fill.gamma_multiply(t),
            );
        }
        if hit.clicked() {
            selected = Some(if play { "select" } else { "queueVote" });
        }
    }
    if ui.is_rect_visible(body) {
        let y = body.center().y;
        let mut x = body.left() + 6.;
        if body.width() - vote_width > 142. {
            posters.0.push((
                id,
                Rect::from_center_size(pos2(x + 16., y), vec2(32., 48.)),
                ui.clip_rect(),
            ));
            x += 44.;
        }
        let right = body.right() - vote_width - 6.;
        let mut job = egui::text::LayoutJob::simple_singleline(title.into(), chrome::bold(13.), fg);
        job.wrap.max_width = (right - x).max(1.);
        job.wrap.max_rows = 2;
        let text = ui.painter().layout_job(job);
        let clipped = text.elided;
        let top = y - (text.size().y + 19.) * 0.5;
        let subtitle = Rect::from_min_size(
            pos2(x, top + text.size().y + 2.),
            vec2((right - x).max(1.), 17.),
        );
        ui.painter().galley(pos2(x, top), text, fg);
        let clipped_detail =
            chrome::text_line(ui, subtitle, detail, FontId::proportional(12.), muted);
        let hit = if active {
            hit.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            hit
        };
        if clipped || clipped_detail {
            hit.on_hover_text(format!("{title}\n{detail}\n{label}").trim_end());
        } else if active {
            hit.on_hover_text(label);
        }
        if let Some((count, voted)) = vote {
            let c = body.right_center() - vec2(28., 0.);
            let color = if voted {
                ui.visuals().hyperlink_color
            } else {
                muted
            };
            let box_rect = Rect::from_center_size(c, vec2(45., 29.));
            let fill = if voted {
                color.gamma_multiply(0.13)
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect(
                box_rect,
                5.,
                fill,
                ui.visuals().window_stroke,
                egui::StrokeKind::Inside,
            );
            let arrow = c - vec2(9., 0.);
            ui.painter().add(egui::Shape::line(
                vec![
                    arrow + vec2(-4., 0.),
                    arrow - vec2(0., 4.),
                    arrow + vec2(4., 0.),
                ],
                (1.35, color),
            ));
            ui.painter()
                .line_segment([arrow - vec2(0., 4.), arrow + vec2(0., 5.)], (1.35, color));
            ui.painter().text(
                c + vec2(8., 0.),
                Align2::CENTER_CENTER,
                count,
                chrome::bold(12.),
                color,
            );
        }
        ui.painter()
            .hline(row.x_range(), row.bottom(), ui.visuals().window_stroke);
    }
    if !actions.is_empty() {
        let left = if stacked {
            row.left() + 5.
        } else {
            body.right() + 5.
        };
        let center = if stacked {
            row.bottom() - 19.
        } else {
            body.center().y
        };
        let area = Rect::from_min_max(pos2(left, center - 15.), pos2(row.right(), center + 15.));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(slot.id)
                .max_rect(area)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = 5.;
        let side = ((area.width() + 5.) / slots as f32 - 5.).clamp(21., 30.);
        for &(icon, hint, kind) in primary {
            if chrome::square_sized(&mut ui, icon, hint, true, side).clicked() {
                selected = Some(kind);
            }
        }
        if !more.is_empty() {
            let mut menu = Menu::new();
            for &(icon, hint, kind) in more {
                if kind == "queueRemove" {
                    menu.divide();
                }
                menu.add(kind, icon, hint);
            }
            if let Some(action) = menu.more(&mut ui, "Queue options", true, side) {
                selected = Some(action);
            }
        }
    }
    selected
}

pub(in crate::app) fn title(a: &Anime) -> String {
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
        self.waiting_on_me()
            || self
                .room
                .as_ref()
                .is_some_and(|r| r.cut_status == "different")
    }

    pub(super) fn waiting_on_me(&self) -> bool {
        self.room.as_ref().is_some_and(|r| {
            r.ready_check
                && r.selection.is_some()
                && r.members
                    .iter()
                    .any(|m| m.id == r.me && m.room_tools && !m.confirmed)
        })
    }

    fn room_tools(
        &mut self,
        ui: &mut Ui,
        lib: &mut Library,
        dirty: &mut bool,
        current: Option<&Anime>,
        posters: &mut Posters,
    ) {
        let Some(r) = &self.room else { return };
        let Some(queue) = &r.queue else { return };
        let mut command = None;
        ui.add_space(14.);
        ui.separator();
        ui.add_space(7.);
        ui.spacing_mut().button_padding = vec2(10., 6.);
        ui.spacing_mut().item_spacing = vec2(7., 7.);
        if r.room_plus && !r.cut_status.is_empty() {
            match r.cut_status.as_str() {
                "checking" => {
                    panels::caption(ui, "Checking episode versions");
                }
                "different" => {
                    heading(ui, "Episode versions differ", 14.);
                    panels::caption(ui, "Playback may drift out of sync.");
                    if r.host && panels::action(ui, "Player", "Continue anyway", false).clicked() {
                        command = Some(json!({"type":"acceptCut","revision":r.revision}));
                    }
                }
                "partial" => {
                    panels::caption(ui, "Some players can’t check their version.");
                }
                "accepted" => {
                    panels::caption(ui, "Playing different versions");
                }
                "same" => {
                    panels::caption(ui, "Episode versions match");
                }
                _ => {}
            }
        }
        if let Some(poll) = &r.poll {
            ui.horizontal_wrapped(|ui| {
                panels::heading(
                    ui,
                    if poll.fresh.is_some() {
                        "New to everyone"
                    } else {
                        "Unseen titles"
                    },
                );
                if poll.fresh.is_none() {
                    panels::caption(ui, format!("{} of {} replies", poll.count, r.members.len()));
                }
            });
            let ids = poll.fresh.as_ref().unwrap_or(&poll.ids);
            if ids.is_empty() {
                panels::caption(ui, "No titles are new to everyone.");
            }
            for id in ids {
                if let Some(row) = queue.iter().find(|q| q.media_id == *id) {
                    ui.add(egui::Label::new(&row.title).truncate());
                }
            }
            ui.horizontal_wrapped(|ui| {
                if !poll.answered
                    && !lib.private
                    && panels::action(ui, "Share", "Share answer", true)
                        .on_hover_text("The server sees which of these titles you’ve watched.\nOthers see only the group result.")
                        .clicked()
                {
                    let seen: Vec<_> = poll
                        .ids
                        .iter()
                        .filter(|id| {
                            lib.entries.get(id).is_some_and(|e| {
                                e.progress > 0
                                    || e.repeat > 0
                                    || e.status == "COMPLETED"
                                    || !e.history.is_empty()
                                    || !e.watched.is_empty()
                                    || e.positions.values().any(|&s| s > 0.)
                                    || !e.edits.records.is_empty()
                            })
                        })
                        .collect();
                    command = Some(json!({"type":"pollAnswer","id":poll.id,"seen":seen}));
                }
                if chrome::quiet_button(
                    ui,
                    if !poll.answered {
                        "Decline"
                    } else if poll.fresh.is_some() {
                        "Close results"
                    } else {
                        "End check"
                    },
                    false,
                ) {
                    command = Some(json!({"type":"pollStop","id":poll.id}));
                }
            });
            ui.separator();
        }
        let approved = queue.iter().filter(|item| item.approved).count();
        let suggestions = queue.len() - approved;
        let caption = if suggestions == 0 {
            format!("Room queue · {approved}")
        } else {
            format!("Room queue · {approved} · {suggestions} pending")
        };
        egui::CollapsingHeader::new(RichText::new(caption).font(chrome::bold(15.)))
            .id_salt("room queue")
            .default_open(self.key.is_none())
            .show_unindented(ui, |ui| {
                if let Some(a) = current
                    && r.selection.as_ref().is_some_and(|s| s.edit.is_none())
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
                    if panels::action(ui, "Queue", &format!("{label} episode {n}"), false).clicked()
                    {
                        command = Some(
                            json!({"type":"queueAdd","mediaId":id,"episode":n,"title":title(a)}),
                        );
                    }
                }
                if r.host && r.room_plus && !queue.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        let mut sort_by_votes = !r.manual_order;
                        if dialogs::switch(ui, "Sort by votes", &mut sort_by_votes) {
                            command = Some(json!({"type":"queueOrder","manual":!sort_by_votes}));
                        }
                        if r.all_updated
                            && r.members.len() > 1
                            && r.poll.is_none()
                            && !lib.private
                            && panels::action(ui, "Search", "Find unseen titles", false)
                                .on_hover_text("Ask about the first six titles in the queue.")
                                .clicked()
                        {
                            command = Some(json!({"type":"pollStart"}));
                        }
                    });
                }
                for section in [true, false] {
                    if !section && suggestions > 0 {
                        ui.add_space(4.);
                        heading(ui, "Suggestions", 14.);
                    }
                    for item in queue.iter().filter(|item| item.approved == section) {
                        let voted = item.votes.contains(&r.me);
                        let mut actions = Vec::with_capacity(4);
                        if r.host {
                            if !item.approved {
                                actions.push(("Complete", "Approve", "queueApprove"));
                            }
                            actions.push(("Player", "Play now", "queuePlay"));
                            if r.room_plus {
                                actions.push(("Queue up", "Play next", "queueFirst"));
                            }
                        }
                        if r.host || !item.approved && item.owner == r.me {
                            actions.push(("Remove", "Remove from queue", "queueRemove"));
                        }
                        let which = format!("Episode {} · {}", item.episode, item.name);
                        let action = ui
                            .push_id(("room item", item.media_id, item.episode), |ui| {
                                episode_row(
                                    ui,
                                    posters,
                                    item.media_id,
                                    &item.title,
                                    &which,
                                    Some((item.votes.len(), voted)),
                                    &actions,
                                )
                            })
                            .inner;
                        if let Some(kind) = action {
                            let mut msg = json!({
                                "type":kind, "mediaId":item.media_id,
                                "episode":item.episode, "revision":r.revision
                            });
                            if kind == "queueVote" {
                                msg["value"] = json!(!voted);
                            }
                            command = Some(msg);
                        }
                    }
                }
            })
            .header_response
            .on_hover_text("Add episodes from the episode menu.");
        if !r.watch_history.is_empty() {
            egui::CollapsingHeader::new(RichText::new("Room history").font(chrome::bold(14.)))
                .id_salt("room history")
                .show_unindented(ui, |ui| {
                    for point in &r.watch_history {
                        let host = r.host && (point.edit.is_none() || r.all_updated);
                        if history_item(ui, posters, point, host, false) == Some("select") {
                            command = history_request(point);
                        }
                    }
                });
        }
        if let Some(msg) = recent(ui, lib, dirty, Some(r.host), posters) {
            command = Some(msg);
        }
        if let Some(msg) = command {
            if msg.get("edit").is_some() && !r.all_updated {
                self.error = "Everyone needs a newer version of Nen to play this edit.".into();
                return;
            }
            self.send(msg);
        }
    }
}

fn history_item(
    ui: &mut Ui,
    posters: &mut Posters,
    point: &WatchPoint,
    host: bool,
    local: bool,
) -> Option<&'static str> {
    let status = if point.completed {
        "Finished".into()
    } else {
        stamp(point.position)
    };
    let which = point
        .edit
        .as_deref()
        .and_then(|key| edits::lookup(point.media_id, key))
        .map_or_else(|| format!("Episode {}", point.episode), |e| e.label(false));
    let mut actions = Vec::with_capacity(2);
    if host {
        actions.push((
            "Player",
            if point.completed {
                "Watch again"
            } else {
                "Resume together"
            },
            "select",
        ));
    }
    if local {
        actions.push(("Close", "Forget this episode", "forget"));
    }
    ui.push_id(
        (
            "room history",
            local,
            point.media_id,
            point.episode,
            &point.edit,
        ),
        |ui| {
            episode_row(
                ui,
                posters,
                point.media_id,
                &point.title,
                &format!("{which} · {status}"),
                None,
                &actions,
            )
        },
    )
    .inner
}

fn history_request(point: &WatchPoint) -> Option<Value> {
    let mut cmd = json!({"type":"select", "mediaId":point.media_id, "episode":point.episode_number()?,
        "title":point.title, "position":if point.completed {0.} else {point.position}});
    if let Some(k) = &point.edit {
        cmd["edit"] = json!(k);
    }
    Some(cmd)
}

fn recent(
    ui: &mut Ui,
    lib: &mut Library,
    dirty: &mut bool,
    host: Option<bool>,
    posters: &mut Posters,
) -> Option<Value> {
    if lib.private || lib.together_history.is_empty() {
        return None;
    }
    let mut command = None;
    let mut remove = None;
    ui.add_space(8.);
    egui::CollapsingHeader::new(RichText::new("My history").font(chrome::bold(15.)))
        .id_salt("local room history")
        .show_unindented(ui, |ui| {
            for (i, point) in lib
                .together_history
                .iter()
                .enumerate()
                .filter(|(_, p)| p.valid())
                .take(30)
            {
                match history_item(ui, posters, point, host == Some(true), true) {
                    Some("select") => command = history_request(point),
                    Some("forget") => remove = Some(i),
                    _ => {}
                }
            }
        })
        .header_response
        .on_hover_text(if host == Some(true) {
            "Only you see this history."
        } else {
            "Only you see this history. Host a room to resume together."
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
    lib.together_history.retain(|p| {
        p.media_id != point.media_id
            || p.edit != point.edit
            || p.edit.is_none() && p.episode != point.episode
    });
    lib.together_history.insert(0, point);
    lib.together_history.truncate(30);
    true
}

impl App {
    // Do not let an earlier room replay replace a later solo resume point.
    pub(in crate::app) fn can_record_shared(&self, item: &Item, position: f64, end: bool) -> bool {
        let id = match item {
            Item::Series(a, _) | Item::Edit(a, _, _) => a.id,
            Item::Local(_) => return false,
        };
        let Some(entry) = self.lib.entries.get(&id) else {
            return true;
        };
        // TV episodes count as watched at 85%. Keep saving through the end
        // only for the player that reached that point in this room.
        let current = self
            .playing
            .as_ref()
            .is_some_and(|p| self.together.saved_player == Some(p.started));
        if entry.status == "COMPLETED" && !current {
            return false;
        }
        match item {
            Item::Series(_, ep) => {
                entry.last_edit().is_none()
                    && entry.episode <= *ep
                    && (current || !entry.is_watched(*ep))
                    && (end || entry.positions.get(ep).is_none_or(|p| *p <= position))
            }
            Item::Edit(_, edit, _) => {
                let covered = edit
                    .episodes
                    .iter()
                    .max()
                    .copied()
                    .or_else(|| edit.preview_episode())
                    .unwrap_or(0);
                !entry.edits.finished(edit)
                    && (covered == 0 && entry.progress == 0 || covered > entry.progress)
                    && entry.last_edit().map_or_else(
                        || entry.episode <= covered.max(1),
                        |last| last.id == edit.id || last.index(id) < edit.index(id),
                    )
                    && entry
                        .edits
                        .records
                        .get(&edit.id)
                        .is_none_or(|prior| position >= prior.position)
            }
            Item::Local(_) => false,
        }
    }

    pub(in crate::app) fn record_together_history(&mut self) {
        let Some(p) = &self.playing else { return };
        if !p.shared
            || !self.together.connected()
            || self.lib.private
            || p.private
            || !p.video_ready
            || p.duration <= 0.
            || matches!(&p.item,Item::Edit(_,edit,_) if !edit.matches_duration(p.duration))
            || (!p.end && p.position <= 0.)
        {
            return;
        }
        if self.together.saved_player != Some(p.started)
            && matches!(p.item, Item::Series(..))
            && self.can_record_shared(&p.item, p.position, p.end)
        {
            self.together.saved_player = Some(p.started);
        }
        let (a, episode, edit) = match &p.item {
            Item::Series(a, n) => (a, *n, None),
            Item::Edit(a, e, _) => (a, e.index(a.id).unwrap_or(0) as u32 + 1, Some(e.id.clone())),
            Item::Local(_) => return,
        };
        let point = WatchPoint {
            media_id: a.id,
            episode,
            edit,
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
