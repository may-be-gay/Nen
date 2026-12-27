use super::*;
use egui::{Align2, CursorIcon, FontId, Rect, Sense, StrokeKind, pos2, vec2};

#[derive(Clone, Default)]
struct Groups([Vec<String>; 2]);

impl Groups {
    fn from_order(order: Vec<String>, hidden: &[String]) -> Self {
        let mut groups = Self::default();
        for name in order {
            groups.0[usize::from(hidden.contains(&name))].push(name);
        }
        groups
    }

    // The slot is measured before removal. Moving down shifts later slots by one.
    fn move_to(&mut self, name: &str, group: usize, slot: usize) -> bool {
        for source in 0..2 {
            if let Some(index) = self.0[source].iter().position(|v| v == name) {
                let target = slot.min(self.0[group].len());
                let target = target - usize::from(group == source && index < target);
                if group == source && index == target {
                    return false;
                }
                let item = self.0[source].remove(index);
                self.0[group].insert(target, item);
                return true;
            }
        }
        false
    }
}

impl App {
    pub(super) fn shelves_tab(&mut self, ui: &mut Ui) {
        let lists = self.page == "Lists";
        let mut groups = if lists {
            Groups::from_order(self.list_order(), &self.lib.hidden_lists)
        } else {
            Groups::from_order(self.lib.home_order(), &self.lib.hidden)
        };
        let id = ui.make_persistent_id(("shelf-order", lists));
        let drag_id = id.with("drag");
        let mut dragging = ui.data(|d| d.get_temp::<String>(drag_id));
        if !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released()) {
            dragging = None;
        }
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut change = None;
        let origin = ui.next_widget_position();
        let fg = ui.visuals().text_color();
        let muted = ui.visuals().weak_text_color();
        let mut top = 0.;
        let clip = ui.clip_rect();
        for (group, rows) in groups.0.iter().enumerate() {
            let visible = group == 0;
            let step = if visible { 56.2 } else { 41. };
            let height = 44. + (rows.len() as f32 * step).max(38.) + 12.;
            let zone =
                Rect::from_min_size(origin + vec2(0., top), vec2(ui.available_width(), height));
            top += height + 14.;
            let painter = ui.painter();
            painter.rect_stroke(zone, 5., ui.visuals().window_stroke, StrokeKind::Inside);
            painter.text(
                zone.min + vec2(12., 20.),
                Align2::LEFT_CENTER,
                if visible { "Visible" } else { "Hidden" },
                chrome::bold(15.),
                fg,
            );
            if rows.is_empty() {
                painter.text(
                    zone.min + vec2(23., 61.),
                    Align2::LEFT_CENTER,
                    "Drop shelves here",
                    FontId::proportional(13.),
                    muted,
                );
            }
            if let (Some(name), Some(p)) = (&dragging, pointer)
                && zone.intersect(clip).contains(p)
            {
                let slot = ((p.y - zone.top() - 44.) / step).round().max(0.) as usize;
                change = Some((name.clone(), group, slot));
            }
            for (i, name) in rows.iter().enumerate() {
                let key = id.with(name);
                let target = zone.top() - origin.y + 44. + i as f32 * step;
                let active = dragging.as_ref() == Some(name);
                let offset = if chrome::reduced_motion() {
                    target
                } else {
                    ui.ctx().animate_value_with_time(
                        key.with("y"),
                        target,
                        if active { 0. } else { 0.18 },
                    )
                };
                let row = Rect::from_min_size(
                    origin + vec2(12., offset),
                    vec2(zone.width() - 24., step - 5.5),
                );
                let handle = Rect::from_min_max(
                    row.min,
                    pos2(row.right() - if visible { 86. } else { 0. }, row.bottom()),
                );
                let response = ui
                    .interact(handle, key, Sense::click_and_drag())
                    .on_hover_cursor(CursorIcon::Grab);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!(
                            "{name}. Press Space to {}.",
                            if visible { "hide" } else { "show" }
                        ),
                    )
                });
                if response.clicked_by(egui::PointerButton::Primary) {
                    response.request_focus();
                }
                if response.drag_started() {
                    dragging = Some(name.clone());
                }
                if response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Space)) {
                    change = Some((name.clone(), 1 - group, usize::MAX));
                    response.request_focus();
                }
                if response.gained_focus() {
                    response.scroll_to_me(None);
                }
                if !ui.is_rect_visible(row) {
                    continue;
                }
                let mut paint = ui.painter().clone();
                if active {
                    paint.multiply_opacity(0.25);
                }
                paint.rect_filled(row, 5., ui.visuals().panel_fill);
                if response.has_focus() && !active {
                    paint.rect_stroke(
                        row,
                        5.,
                        egui::Stroke::new(1_f32, ui.visuals().hyperlink_color),
                        StrokeKind::Inside,
                    );
                }
                let mid = row.left_center();
                for x in [11., 14.] {
                    for y in [-3.5, 0., 3.5] {
                        paint.circle_filled(mid + vec2(x, y), 1.2_f32, fg);
                    }
                }
                paint.with_clip_rect(handle.intersect(clip)).text(
                    mid + vec2(26., 0.),
                    Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(13.),
                    fg,
                );
                if visible {
                    for (up, enabled, x) in [(true, i > 0, 67.), (false, i + 1 < rows.len(), 25.)] {
                        let c = row.right_center() - vec2(x, 0.);
                        let r = Rect::from_center_size(c, vec2(35., 36.));
                        let button = ui.interact(
                            r,
                            key.with(up),
                            if enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        );
                        let hovered = enabled && (button.hovered() || button.has_focus());
                        let mut pen = paint.clone();
                        if !enabled {
                            pen.multiply_opacity(0.45);
                        }
                        let color = if hovered {
                            ui.visuals().widgets.hovered.bg_fill
                        } else {
                            ui.visuals().window_fill
                        };
                        pen.rect(r, 4., color, ui.visuals().window_stroke, StrokeKind::Inside);
                        let d = if up { -1. } else { 1. };
                        let stroke = egui::Stroke::new(1_f32, fg);
                        pen.line_segment([c - vec2(0., 4.), c + vec2(0., 4.)], stroke);
                        for x in [-2.5, 2.5] {
                            pen.line_segment([c + vec2(0., 4. * d), c + vec2(x, 1.5 * d)], stroke);
                        }
                        if enabled {
                            let button = button.on_hover_cursor(CursorIcon::PointingHand);
                            button.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    if up { "Move up" } else { "Move down" },
                                )
                            });
                            if button.clicked() {
                                change =
                                    Some((name.clone(), group, if up { i - 1 } else { i + 2 }));
                            }
                        }
                    }
                }
            }
        }
        ui.allocate_space(vec2(ui.available_width(), top));
        if dragging.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        ui.data_mut(|d| {
            if let Some(name) = dragging {
                d.insert_temp(drag_id, name);
            } else {
                d.remove::<String>(drag_id);
            }
        });
        if let Some((name, group, slot)) = change
            && groups.move_to(&name, group, slot)
        {
            let [mut order, hidden] = groups.0;
            order.extend(hidden.iter().cloned());
            if lists {
                self.lib.list_order = order;
                self.lib.hidden_lists = hidden;
            } else {
                self.lib.shelves = order;
                self.lib.hidden = hidden;
            }
            self.dirty = true;
            ui.ctx().request_repaint();
        }
    }
}

// Use the schedule already returned with a title without extra airing requests.
fn latest_unwatched(e: &crate::library::Entry, anime: &Anime, time: u64) -> Option<u64> {
    if !matches!(e.status.as_str(), "CURRENT" | "REPEATING" | "PLANNING") {
        return None;
    }
    [
        anime.last_airing,
        Some((anime.next_episode, anime.next_airing)),
    ]
    .into_iter()
    .flatten()
    .filter(|&(n, t)| n > 0 && t > 0 && t <= time)
    .max_by_key(|&(_, t)| t)
    .filter(|&(n, _)| !e.is_watched(n))
    .map(|(_, t)| t)
}

impl App {
    pub(super) fn new_episodes(&mut self) -> Arc<Vec<Anime>> {
        if let Some(rows) = self.local_shelves.get("New episodes") {
            return rows.clone();
        }
        let time = now();
        let trending: HashMap<_, _> = self.trending.iter().map(|a| (a.id, a)).collect();
        let mut rows: Vec<_> = self
            .lib
            .entries
            .values()
            .filter_map(|entry| {
                let anime = trending
                    .get(&entry.anime.id)
                    .copied()
                    .filter(|a| a.last_airing.is_some())
                    .unwrap_or(&entry.anime);
                if anime.adult && !self.lib.show_adult {
                    return None;
                }
                Some((latest_unwatched(entry, anime, time)?, anime.clone()))
            })
            .collect();
        rows.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        let rows = Arc::new(rows.into_iter().map(|(_, a)| a).collect::<Vec<_>>());
        self.local_shelves
            .insert("New episodes".into(), rows.clone());
        rows
    }
}

pub(super) fn continue_caption(
    e: &crate::library::Entry,
    protect: bool,
    cuts: &crate::edits::Cuts,
) -> String {
    if let Some(edit) = e.resume_edit(cuts) {
        let name = crate::edits::name(e.anime.id).unwrap();
        let mut text = format!("{name} · {}", edit.label(false));
        if let Some(row) = e.edits.records.get(&edit.id)
            && row.position > 0.
        {
            text.push_str(&format!(
                " · {} / {}",
                super::stamp(row.position),
                super::stamp(row.duration)
            ));
        }
        return text;
    }
    let n = e.continue_episode();
    if let Some(pos) = e.positions.get(&n) {
        let name = crate::episodes::saved_title(e, n)
            .filter(|_| !protect || e.is_watched(n))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Episode {n}"));
        let mut text = format!("{name} · {}", super::stamp(*pos));
        if let Some(total) = e.durations.get(&n) {
            text.push_str(&format!(" / {}", super::stamp(*total)));
        }
        text
    } else if e.anime.episodes > 0 {
        format!("Episode {n} / {}", e.anime.episodes)
    } else {
        format!("Episode {n}")
    }
}

// Edits to the count take precedence over older episode records on list cards.
pub(super) fn list_caption(
    e: &crate::library::Entry,
    protect: bool,
    cuts: &crate::edits::Cuts,
) -> String {
    if e.last_edit().is_some() {
        return continue_caption(e, protect, cuts);
    }
    let n = e
        .episode_updated
        .iter()
        .max_by_key(|(_, updated)| **updated)
        .filter(|(_, updated)| **updated > e.count_updated)
        .map_or(e.progress, |(&n, _)| n);
    let total = e.anime.episodes;
    if n == 0 {
        return if total > 0 && e.anime.total_known {
            format!("{total} episodes")
        } else {
            "Not started".into()
        };
    }
    let mut label = format!("Episode {n}");
    if total > 0 && e.anime.total_known {
        label.push_str(&format!(" / {total}"));
    }
    if (!protect || e.is_watched(n))
        && e.last_played() == Some(n)
        && let Some(name) = crate::episodes::saved_title(e, n)
    {
        label.push_str(" · ");
        label.push_str(name);
    }
    label
}
