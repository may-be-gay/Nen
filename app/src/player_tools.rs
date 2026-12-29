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

#[derive(Default)]
pub(super) struct Previews {
    pub(super) count: u32,
    pub(super) credits: credits::PlayerCredits,
    pending: HashSet<u64>,
    finished: HashMap<u64, bool>,
}

// mpv takes premultiplied BGRA. Keep the top crop used on the details page.
pub(super) fn player_image(
    image: &image::RgbaImage,
    size: [u32; 2],
    blur: bool,
    radius: f32,
) -> Vec<u8> {
    let [tw, th] = size;
    use image::imageops::{FilterType, crop_imm, resize};
    let (w, h) = image.dimensions();
    let zoom = if blur { 1.2 } else { 1.0 };
    let width = ((w.min(h * tw / th) as f32 / zoom) as u32).max(1);
    let height = ((h.min(w * th / tw) as f32 / zoom) as u32).max(1);
    let crop = crop_imm(image, (w - width) / 2, 0, width, height);
    let mut thumb = resize(&*crop, tw, th, FilterType::Triangle);
    for (x, y, pixel) in thumb.enumerate_pixels_mut() {
        let dx = radius - 0.5 - x.min(tw - 1 - x) as f32;
        let dy = radius - 0.5 - y.min(th - 1 - y) as f32;
        if dx > 0. && dy > 0. {
            pixel[3] = (pixel[3] as f32 * (radius + 0.5 - dx.hypot(dy)).clamp(0., 1.)) as u8;
        }
        pixel.0.swap(0, 2);
        let alpha = pixel[3] as u16;
        if alpha < 255 {
            for channel in &mut pixel.0[..3] {
                *channel = ((*channel as u16 * alpha + 127) / 255) as u8;
            }
        }
    }
    thumb.into_raw()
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

    pub(super) fn receive_still(&mut self, ctx: &Context, dir: PathBuf, key: u64, ok: bool) {
        let Some(p) = &mut self.playing else { return };
        if p.player.preview_dir() != dir {
            return;
        }
        p.previews.pending.remove(&key);
        p.previews.finished.insert(key, ok);
        if let Some(first) = p.episode_panel_start.filter(|&n| n > 0) {
            self.episode_panel(ctx, first);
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
        let count = p.previews.count.clamp(1, 12);
        let start = if start == 0 {
            current.saturating_sub((count / 2).min(2)).max(1)
        } else {
            start.min(total)
        }
        .min(total.saturating_sub(count) + 1);
        let end = start.saturating_add(count - 1).min(total);
        let can_add = self.can_use_queue() && !matches!(p.item, Item::Local(_));
        let mut rows = Vec::with_capacity(12);
        let mut jobs = Vec::new();
        let mut pages = std::collections::BTreeSet::new();
        let mut preview = |id, number: Option<u32>, still: Option<&str>, watched| {
            let exact = still
                .filter(|url| Self::picture_url(url))
                .map(|url| (self.preview_key(Self::edit_key(url), watched), url));
            let (key, url) = exact
                .filter(|(key, _)| p.previews.finished.get(key) != Some(&false))
                .or_else(|| {
                    let number = number?;
                    if self.selected.as_ref()?.id != id {
                        return None;
                    }
                    let row = self.episode_data.rows.get(&number);
                    if row.is_none_or(|r| {
                        !Self::picture_url(&r.thumbnail)
                            || self.lib.episode_names
                                && crate::episodes::valid_title(&r.title).is_none()
                    }) {
                        pages.insert(crate::episodes::metadata::page(number));
                    }
                    let url = row?.thumbnail.as_str();
                    Self::picture_url(url)
                        .then(|| (self.preview_key(Self::tv_key(id, number), watched), url))
                })?;
            if let Some(ok) = p.previews.finished.get(&key) {
                return ok.then(|| format!("{key:x}"));
            }
            if jobs.len() + p.previews.pending.len() < 3 && !p.previews.pending.contains(&key) {
                jobs.push((key, url.to_owned()));
            }
            None
        };
        let mut push_row = |n: u32, title: &str, state: &str, image: Option<String>| {
            let queued = can_add && self.queued_episode(&p.item, n);
            rows.push(json!([n, title, state, queued, image]));
        };
        match &p.item {
            Item::Edit(a, playing, _) => {
                let entry = self.lib.entries.get(&a.id);
                for n in start..=end {
                    let edit = if n == current {
                        *playing
                    } else {
                        self.pace_cuts().pick(&edits::catalog(a.id)[n as usize - 1])
                    };
                    let watched = entry.is_some_and(|e| e.edits.finished(edit));
                    let state = if n == current {
                        "Playing"
                    } else if watched {
                        "Watched"
                    } else if entry.is_some_and(|e| e.edits.records.contains_key(&edit.id)) {
                        "Resume"
                    } else {
                        ""
                    };
                    let image =
                        preview(a.id, edit.preview_episode(), edit.still.as_deref(), watched);
                    push_row(n, &edit.label(self.edit_titles(a.id, edit)), state, image);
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
                    let watched = entry.is_some_and(|e| e.is_watched(n));
                    let state = if a.upcoming(n, now()) {
                        "Upcoming"
                    } else if n == current {
                        "Playing"
                    } else if watched {
                        "Watched"
                    } else if entry
                        .and_then(|e| e.positions.get(&n))
                        .is_some_and(|pos| *pos > 0.)
                    {
                        "Resume"
                    } else {
                        ""
                    };
                    push_row(n, title, state, preview(a.id, Some(n), None, watched));
                }
            }
            Item::Local(path) if total == 1 => {
                push_row(
                    1,
                    &path.file_stem().unwrap_or_default().to_string_lossy(),
                    "Playing",
                    None,
                );
            }
            Item::Local(_) => {
                for (index, file) in self
                    .local
                    .files()
                    .enumerate()
                    .skip((start - 1) as usize)
                    .take(count as usize)
                {
                    let n = index as u32 + 1;
                    let name = if self.lib.spoiler_protection && n != current {
                        ""
                    } else {
                        file.file_stem().and_then(|v| v.to_str()).unwrap_or("")
                    };
                    push_row(n, name, if n == current { "Playing" } else { "" }, None);
                }
            }
        }
        let page = json!({"current":current,"start":start,"total":total,"rows":rows,"add":can_add,
                          "local":matches!(p.item, Item::Local(_))});
        let _ = p
            .player
            .control(json!(["script-message", "nen-episodes", page.to_string()]));
        let dir = p.player.preview_dir().to_owned();
        if let Some(p) = &mut self.playing {
            p.episode_panel_start = Some(start);
            jobs.retain(|(key, _)| p.previews.pending.insert(*key));
        }
        for (key, url) in jobs {
            let dir = dir.clone();
            let covers = self.root.join("covers");
            self.work(ctx, move || {
                let ok = Self::read_picture(&covers, key, &url).is_some_and(|img| {
                    fs::write(
                        dir.join(format!("ep-{key:x}.bgra")),
                        player_image(&img, [80, 45], key & (1 << 62) != 0, 4.),
                    )
                    .is_ok()
                });
                Msg::EpisodeStill(dir, key, ok)
            });
        }
        if !pages.is_empty()
            && let Some(a) = self.selected.clone()
        {
            if a.mal == 0 {
                self.request_details(ctx, a.id, None);
            }
            for page in pages {
                self.episode_page(ctx, &a, page);
            }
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
                    && edit.id != current.episode_id()
                {
                    let cut = self.pace_cuts().pick(edit);
                    if !self.select_room_edit(cut) {
                        self.sleep.advance();
                        self.open_edit(ctx, cut);
                    }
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

impl App {
    pub(super) fn playback_preference(&mut self, event: &str) -> bool {
        let Some((key, value)) = event.split_once(':') else {
            return false;
        };
        if !matches!(
            key,
            "night" | "caption-mute" | "caption-replay" | "sub-pair" | "sub-style"
        ) {
            return false;
        }
        let Some(p) = &self.playing else { return true };
        if self.lib.private || p.private || self.source_switch.is_some() {
            return true;
        }
        let series = p.item.series_id();
        match key {
            "night" => self.lib.player.night_mode = value == "on",
            "caption-mute" => self.lib.player.captions_mute = value == "on",
            "caption-replay" => self.lib.player.captions_replay = value == "on",
            "sub-pair" => {
                if let Some((lang, choice)) = value.split_once(':')
                    && !lang.is_empty()
                    && lang.len() <= 32
                    && choice.len() <= 4096
                    && (choice == "off"
                        || serde_json::from_str::<serde_json::Value>(choice)
                            .is_ok_and(|v| v.is_object()))
                {
                    let pairs = &mut self.lib.choices_mut(series).audio_pairs;
                    if pairs.len() < 64 || pairs.contains_key(lang) {
                        pairs.insert(lang.to_owned(), choice.to_owned());
                    }
                }
            }
            "sub-style" => {
                let Some((n, style)) = value.split_once(':') else {
                    return true;
                };
                let scoped = series.is_some_and(|id| self.lib.scoped_for(id));
                if n == "6" && matches!(style, "force" | "scale") {
                    self.lib.choices_mut(series).custom_style = Some(style == "force");
                } else if n == "5" {
                    if scoped {
                        self.lib.choices_mut(series).shadow = Some(style == "2")
                    } else {
                        self.lib.subtitle_shadow = style == "2"
                    }
                } else if let Some(hex) = style.strip_prefix('#')
                    && hex.len() == 6
                    && let Ok(v) = u32::from_str_radix(hex, 16)
                {
                    let color = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                    match (n, scoped) {
                        ("3", true) => self.lib.choices_mut(series).colour = Some(color),
                        ("4", true) => self.lib.choices_mut(series).outline = Some(color),
                        ("3", false) => self.lib.subtitle_colour = color,
                        ("4", false) => self.lib.subtitle_outline = color,
                        _ => return true,
                    }
                }
            }
            _ => return false,
        }
        self.dirty = true;
        true
    }
}
