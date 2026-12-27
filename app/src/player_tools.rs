//! Native shortcuts and episode pages requested by the video overlay.
use super::*;
use crate::options::{ACTIONS, key_name};
use egui::{RichText, vec2};
use serde_json::json;

const SHORTCUT_GROUPS: [(&str, [&str; 5]); 4] = [
    ("Playback", ["pause", "left", "right", "replay", "next"]),
    ("Volume and speed", ["up", "down", "mute", "speed", "boost"]),
    ("Menus", ["episodes", "sources", "sub", "audio", "sleep"]),
    (
        "Window and capture",
        [
            "fullscreen",
            "mini",
            "bookmark",
            "copy-screenshot",
            "screenshot",
        ],
    ),
];

#[derive(Default)]
pub(super) struct ShortcutEditor {
    waiting: Option<&'static str>,
    message: String,
}

fn virtual_key(key: egui::Key) -> Option<u16> {
    use egui::Key::*;
    match key {
        ArrowLeft => Some(37),
        ArrowRight => Some(39),
        ArrowUp => Some(38),
        ArrowDown => Some(40),
        Space => Some(32),
        _ => {
            let name = key.name().as_bytes();
            if name.len() == 1 && name[0].is_ascii_uppercase() {
                Some(name[0] as u16)
            } else {
                key.name()
                    .strip_prefix('F')?
                    .parse::<u16>()
                    .ok()
                    .filter(|n| (1..=10).contains(n))
                    .map(|n| 111 + n)
            }
        }
    }
}

impl App {
    pub(super) fn shortcut_settings(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(10., 6.);
        if let Some(action) = self.shortcuts.waiting {
            let event = ui.input_mut(|i| {
                let idx = i.events.iter().position(|ev| {
                    matches!(
                        ev,
                        egui::Event::Key {
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                })?;
                Some(i.events.remove(idx))
            });
            if let Some(egui::Event::Key { key, modifiers, .. }) = event {
                if key == egui::Key::Escape {
                    self.shortcuts = Default::default();
                } else if modifiers.is_none()
                    && let Some(k) = virtual_key(key)
                {
                    self.lib.player.bind(action, k);
                    self.dirty = true;
                    self.shortcuts = Default::default();
                } else {
                    self.shortcuts.message =
                        "Use a letter, Space, an arrow or F1 to F10 without modifiers.".into();
                }
            }
        }

        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(29.);
            ui.label(RichText::new("Player shortcuts").font(chrome::bold(16.)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::quiet_button(ui, "Restore defaults", false) {
                    self.lib.player.shortcuts.clear();
                    self.dirty = true;
                    self.shortcuts = Default::default();
                }
            });
        });
        let hint = if !self.shortcuts.message.is_empty() {
            self.shortcuts.message.as_str()
        } else if self.shortcuts.waiting.is_some() {
            "Press a letter, Space, an arrow or F1 to F10. Esc cancels."
        } else {
            "Select a key to change it. Assigning a key moves it from its previous action."
        };
        ui.label(RichText::new(hint).size(12.).weak());
        ui.add_space(9.);

        let columns = if ui.available_width() >= 466. { 2 } else { 1 };
        ui.spacing_mut().item_spacing.x = 26.;
        for (i, groups) in SHORTCUT_GROUPS.chunks(columns).enumerate() {
            if i > 0 {
                ui.add_space(8.);
                ui.separator();
                ui.add_space(8.);
            }
            ui.columns(columns, |cols| {
                for (ui, (heading, ids)) in cols.iter_mut().zip(groups) {
                    ui.spacing_mut().item_spacing.y = 5.;
                    ui.label(RichText::new(*heading).font(chrome::bold(13.5)));
                    ui.add_space(2.);
                    for &id in ids {
                        let &(_, label, _) = ACTIONS
                            .iter()
                            .find(|&&(action, _, _)| id == action)
                            .unwrap();
                        self.shortcut_row(ui, id, label);
                    }
                }
            });
        }
    }

    fn shortcut_row(&mut self, ui: &mut Ui, id: &'static str, label: &str) {
        let value = self.lib.player.binding(id);
        let listening = self.shortcuts.waiting == Some(id);
        let (row, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 31.), egui::Sense::hover());
        let remove =
            egui::Rect::from_center_size(row.right_center() - vec2(10., 0.), vec2(20., 27.));
        let key =
            egui::Rect::from_center_size(remove.left_center() - vec2(44., 0.), vec2(82., 29.));
        let key_id = ui.id().with(("key", id));
        let button = ui
            .interact(key, key_id, egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let name = if listening {
            "Press a key".into()
        } else {
            key_name(value)
        };
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label}, {name}"))
        });
        let t = chrome::transition(
            ui.ctx(),
            key_id.with("hover"),
            button.hovered() || button.has_focus(),
            0.12,
        );
        let fg = ui.visuals().text_color();
        let muted = ui.visuals().weak_text_color();
        let line = ui.visuals().window_stroke;
        let fill = ui
            .visuals()
            .panel_fill
            .lerp_to_gamma(ui.visuals().widgets.hovered.bg_fill, t);
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.into(),
            egui::FontId::proportional(12.5),
            fg,
        );
        job.wrap =
            egui::text::TextWrapping::truncate_at_width((key.left() - row.left() - 5.).max(1.));
        let text = ui.fonts_mut(|f| f.layout_job(job));
        if text.elided {
            button.clone().on_hover_text(label);
        }
        ui.painter()
            .galley(row.left_center() - vec2(0., text.size().y * 0.5), text, fg);
        ui.painter().rect(
            key,
            4.,
            if listening {
                ui.visuals().widgets.hovered.bg_fill
            } else {
                fill
            },
            if listening {
                egui::Stroke::new(1_f32, ui.visuals().hyperlink_color)
            } else {
                line
            },
            egui::StrokeKind::Inside,
        );
        let empty = value == 0 && !listening;
        ui.painter().text(
            key.center(),
            egui::Align2::CENTER_CENTER,
            name,
            if empty {
                egui::FontId::proportional(11.5)
            } else {
                chrome::bold(12.)
            },
            if empty { muted } else { fg },
        );
        if button.clicked() {
            self.shortcuts.waiting = (!listening).then_some(id);
            self.shortcuts.message.clear();
            ui.memory_mut(|m| m.stop_text_input());
        }
        if value != 0 {
            let clear = ui
                .interact(remove, key_id.with("clear"), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Unassign");
            clear.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    format!("Unassign {label}"),
                )
            });
            let hot = clear.hovered() || clear.has_focus();
            if hot {
                ui.painter()
                    .rect_filled(remove, 4., ui.visuals().widgets.hovered.bg_fill);
            }
            chrome::icon(
                ui,
                "Close",
                remove.center(),
                if hot { fg } else { muted.gamma_multiply(0.72) },
            );
            if clear.clicked() {
                self.lib.player.bind(id, 0);
                self.dirty = true;
                self.shortcuts = Default::default();
            }
        }
    }

    pub(super) fn episode_panel(&mut self, ctx: &Context, start: u32) {
        self.personal.close_queue();
        let Some(p) = &self.playing else { return };
        if !self.together.can_advance() {
            return;
        }
        let (current, total) = match &p.item {
            Item::Edit(a, edit, _) => (
                edit.index(a.id).unwrap() as u32 + 1,
                edits::catalog(a.id).len() as u32,
            ),
            Item::Series(a, n) => (*n, a.row_count().max(*n)),
            Item::Local(path) => self
                .local
                .files()
                .position(|f| f == path)
                .map_or((1, 1), |n| {
                    (n as u32 + 1, self.local.files().count() as u32)
                }),
        };
        let start = if start == 0 {
            current.saturating_sub(2).max(1)
        } else {
            start.min(total)
        };
        let end = start.saturating_add(11).min(total);
        let mut rows = vec![];
        match &p.item {
            Item::Edit(a, ..) => {
                let entry = self.lib.entries.get(&a.id);
                for n in start..=end {
                    let edit = &edits::catalog(a.id)[n as usize - 1];
                    let state = if n == current {
                        "Playing"
                    } else if entry.is_some_and(|e| e.edits.finished(edit)) {
                        "Watched"
                    } else if entry.is_some_and(|e| e.edits.records.contains_key(&edit.id)) {
                        "Resume"
                    } else {
                        ""
                    };
                    rows.push(json!([n, edit.label(self.edit_titles(a.id, edit)), state]));
                }
            }
            Item::Series(a, _) => {
                let entry = self.lib.entries.get(&a.id);
                for n in start..=end {
                    let title = self
                        .lib
                        .episode_names
                        .then(|| self.episode_title(a.id, n))
                        .flatten()
                        .unwrap_or("");
                    let state = if a.upcoming(n, now()) {
                        "Upcoming"
                    } else if n == current {
                        "Playing"
                    } else if entry.is_some_and(|e| e.is_watched(n)) {
                        "Watched"
                    } else if entry
                        .and_then(|e| e.positions.get(&n))
                        .is_some_and(|pos| *pos > 0.)
                    {
                        "Resume"
                    } else {
                        ""
                    };
                    rows.push(json!([n, title, state]));
                }
            }
            Item::Local(path) if total == 1 => {
                rows.push(json!([
                    1,
                    path.file_stem().unwrap_or_default().to_string_lossy(),
                    "Playing"
                ]));
            }
            Item::Local(_) => {
                for (index, file) in self
                    .local
                    .files()
                    .enumerate()
                    .skip((start - 1) as usize)
                    .take(12)
                {
                    let n = index as u32 + 1;
                    let name = if self.lib.spoiler_protection && n != current {
                        ""
                    } else {
                        file.file_stem().and_then(|v| v.to_str()).unwrap_or("")
                    };
                    rows.push(json!([n, name, if n == current { "Playing" } else { "" }]));
                }
            }
        }
        let can_add = self.can_use_queue() && !matches!(p.item, Item::Local(_));
        if can_add {
            for (n, row) in (start..=end).zip(&mut rows) {
                row[3] = json!(self.queued_episode(&p.item, n));
            }
        }
        let page = json!({"current":current,"start":start,"total":total,"rows":rows,"add":can_add});
        let _ = p
            .player
            .control(json!(["script-message", "nen-episodes", page.to_string()]));
        if self.lib.episode_names
            && let Item::Series(a, _) = &p.item
            && a.mal != 0
            && let Some(a) = self.selected.clone().filter(|s| s.id == a.id)
        {
            for page in start.div_ceil(100)..=end.div_ceil(100) {
                self.episode_page(ctx, &a, page, true);
            }
        }
        if let Some(p) = &mut self.playing {
            p.episode_panel_start = Some(start);
        }
    }
    pub(super) fn choose_episode(&mut self, ctx: &Context, n: u32) {
        if n == 0 || !self.together.can_advance() || self.source_switch.is_some() {
            return;
        }
        let Some(p) = &self.playing else { return };
        match &p.item {
            Item::Edit(a, current, _) => {
                if let Some(edit) = edits::catalog(a.id).get(n as usize - 1)
                    && edit.id != current.id
                {
                    self.sleep.advance();
                    self.open_edit(ctx, edit);
                }
            }
            Item::Series(a, current) => {
                if n == *current || n > a.row_count() || a.upcoming(n, now()) {
                    return;
                }
                let a = a.clone();
                if self.together.connected() {
                    self.selected = Some(Arc::new(a));
                    self.ep = n;
                    self.together_select();
                    return;
                }
                self.sleep.advance();
                let mut prepared = self.stop_for_next();
                if prepared.episode != Some((a.id, n)) {
                    prepared = Default::default();
                }
                self.cancel_source();
                self.selected = Some(Arc::new(a));
                self.ep = n;
                self.episode_data.scroll_to = Some(n);
                self.show_all_episodes = n > 50;
                self.set_query();
                self.preparation = prepared;
                self.open_episode(ctx);
            }
            Item::Local(current) => {
                let chosen = self.local.files().nth((n - 1) as usize).cloned();
                if let Some(file) = chosen
                    && file != *current
                {
                    self.sleep.advance();
                    self.play_local_entry(file);
                }
            }
        }
    }
}

#[test]
fn shortcut_codes_match_windows() {
    use egui::Key;
    assert_eq!(virtual_key(Key::K), Some(75));
    assert_eq!(virtual_key(Key::F6), Some(117));
    assert_eq!(virtual_key(Key::F11), None);
    assert_eq!(virtual_key(Key::Space), Some(32));
}
