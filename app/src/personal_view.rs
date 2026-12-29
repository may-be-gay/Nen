use super::*;
use egui::{Rect, Stroke};

fn action_icon(ui: &mut Ui, center: egui::Pos2, action: &str, enabled: bool) -> bool {
    let label = match action {
        "up" => "Move up",
        "down" => "Move down",
        "share" => "Recommend this moment",
        "edit" => "Edit note",
        "delete" => "Remove moment",
        _ => "Remove from queue",
    };
    let rect = Rect::from_center_size(center, vec2(29., 29.));
    let response = ui.interact(
        rect,
        ui.id().with(action),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let over = enabled && (response.hovered() || response.has_focus());
    let hover = chrome::transition(ui.ctx(), response.id.with("hover"), over, 0.13);
    let fg = ui
        .visuals()
        .weak_text_color()
        .lerp_to_gamma(ui.visuals().text_color(), hover);
    let fg = if enabled { fg } else { fg.gamma_multiply(0.35) };
    let p = ui.painter();
    if hover > 0. {
        p.rect_filled(
            rect,
            4,
            ui.visuals().widgets.hovered.bg_fill.gamma_multiply(hover),
        );
    }
    let pen = Stroke::new(1.2_f32, fg);
    match action {
        "up" | "down" => {
            let dir = if action == "up" { 1. } else { -1. };
            p.add(egui::Shape::line(
                vec![
                    center + vec2(-5., 2.5 * dir),
                    center + vec2(0., -2.5 * dir),
                    center + vec2(5., 2.5 * dir),
                ],
                pen,
            ));
        }
        "share" => chrome::icon(ui, "Share", center, fg),
        "edit" => {
            p.add(egui::Shape::line(
                vec![
                    center + vec2(-5., 5.),
                    center + vec2(-4., 1.),
                    center + vec2(3., -6.),
                    center + vec2(6., -3.),
                    center + vec2(-1., 4.),
                    center + vec2(-5., 5.),
                ],
                pen,
            ));
            p.line_segment([center + vec2(1., -4.), center + vec2(4., -1.)], pen);
        }
        _ => chrome::icon(ui, "Close", center, fg),
    }
    enabled
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label)
            .clicked()
}

fn resume(v: &Video, lib: &Library) -> Option<(f64, f64)> {
    let e = lib.entries.get(&v.id()?)?;
    let (position, duration) = match &v.key {
        Key::Episode(_, n) => (*e.positions.get(n)?, *e.durations.get(n)?),
        Key::Edit(_, key) => {
            let p = e.edits.records.get(key)?;
            (p.position, p.duration)
        }
        Key::Local(..) => return None,
    };
    (position > 0. && position < duration && duration.is_finite()).then_some((position, duration))
}

fn play_queue_button(ui: &mut Ui) -> bool {
    let (r, b) = ui.allocate_exact_size(vec2(114., 34.), Sense::click());
    let t = chrome::transition(
        ui.ctx(),
        b.id.with("play"),
        b.hovered() || b.has_focus(),
        0.12,
    );
    let v = ui.visuals();
    let fill = v.hyperlink_color.lerp_to_gamma(v.text_color(), t * 0.24);
    let fg = v.panel_fill;
    ui.painter().rect_filled(r, 4., fill);
    chrome::icon(ui, "Player", r.left_center() + vec2(19., 0.), fg);
    ui.painter().text(
        r.left_center() + vec2(35., 0.),
        Align2::LEFT_CENTER,
        "Play queue",
        chrome::bold(12.5),
        fg,
    );
    b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Play queue"));
    b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

impl App {
    pub(in crate::app) fn queue_page(&mut self, ui: &mut Ui) {
        let visible = self.visible_queue();
        if visible.is_empty() {
            library_tools::empty(
                ui,
                "Queue",
                "Your queue is empty",
                "Right-click a title or episode to add it here.",
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Up next").font(chrome::bold(18.)));
            ui.label(RichText::new(visible.len().to_string()).weak().size(13.));
            if ui.available_size_before_wrap().x < 114. {
                ui.end_row();
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_size_before_wrap().x, 34.),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if play_queue_button(ui) {
                        self.play_queued(ui.ctx(), visible[0]);
                    }
                },
            );
        });
        ui.add_space(10.);
        let mut choice = None;
        for (row, &index) in visible.iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 73.), Sense::hover());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let v = &self.lib.solo_queue[index];
            let title = v.title.clone();
            let label = v.label(self);
            let progress = resume(v, &self.lib);
            let art = Anime {
                id: v.id().unwrap_or(0),
                cover: v.cover.clone(),
                title: title.clone(),
                ..Default::default()
            };
            ui.push_id(("queue", index), |ui| {
                let y = rect.center().y;
                let play = rect.with_max_x(rect.right() - 113.).shrink2(vec2(0., 3.));
                let click = ui
                    .interact(play, ui.id().with("play"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                click.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("Play {title} · {label}"),
                    )
                });
                let t = chrome::transition(
                    ui.ctx(),
                    click.id.with("hover"),
                    click.hovered() || click.has_focus(),
                    0.14,
                );
                let weak = ui.visuals().weak_text_color();
                if t > 0. {
                    ui.painter().rect_filled(
                        play,
                        5,
                        ui.visuals().widgets.hovered.bg_fill.gamma_multiply(t),
                    );
                }
                if click.clicked() {
                    choice = Some(("play", row));
                }
                let x = play.left();
                if t > 0.5 {
                    chrome::icon(ui, "Player", pos2(x + 20., y), ui.visuals().text_color());
                } else {
                    ui.painter().text(
                        pos2(x + 20., y),
                        Align2::CENTER_CENTER,
                        format!("{:02}", row + 1),
                        FontId::proportional(11.5),
                        weak,
                    );
                }
                let show_art = rect.width() >= 335. && !art.cover.is_empty();
                if show_art {
                    self.poster(
                        ui,
                        &art,
                        Rect::from_center_size(pos2(x + 58., y), vec2(36., 54.)),
                        1.,
                    );
                }
                let start = x + if show_art { 89. } else { 39. };
                let mut end = play.right() - 6.;
                if rect.width() >= 570.
                    && let Some((position, duration)) = progress
                {
                    let width = (rect.width() * 0.17).clamp(110., 154.);
                    let right = end - 14.;
                    let rail = Rect::from_min_size(pos2(right - width, y + 8.), vec2(width, 4.));
                    ui.painter().text(
                        pos2(right, y - 8.),
                        Align2::RIGHT_CENTER,
                        format!("{} / {}", stamp(position), stamp(duration)),
                        FontId::proportional(11.5),
                        weak,
                    );
                    ui.painter()
                        .rect_filled(rail, 2., ui.visuals().window_stroke.color);
                    ui.painter().rect_filled(
                        rail.with_max_x(rail.left() + width * (position / duration) as f32),
                        2.,
                        ui.visuals().hyperlink_color,
                    );
                    end = rail.left() - 16.;
                }
                let area = Rect::from_min_max(pos2(start, y - 20.), pos2(end, y));
                let clipped = chrome::text_line(
                    ui,
                    area,
                    &title,
                    chrome::bold(13.),
                    ui.visuals().text_color(),
                );
                let short = chrome::text_line(
                    ui,
                    area.translate(vec2(0., 21.)),
                    &label,
                    FontId::proportional(11.5),
                    weak,
                );
                if clipped || short {
                    click.on_hover_text(format!("{title}\n{label}"));
                }
                for (offset, action, enabled) in [
                    (89., "up", row > 0),
                    (55., "down", row + 1 < visible.len()),
                    (19., "remove", true),
                ] {
                    if action_icon(ui, pos2(rect.right() - offset, y), action, enabled) {
                        choice = Some((action, row));
                    }
                }
                ui.painter()
                    .hline(rect.x_range(), rect.bottom(), ui.visuals().window_stroke);
            });
        }
        if let Some((action, row)) = choice {
            self.edit_queue(ui.ctx(), action, row);
        }
    }
    pub(in crate::app) fn visible_moments(&self) -> usize {
        self.lib
            .moments
            .iter()
            .filter(|m| m.video.visible(&self.lib))
            .count()
    }

    pub(in crate::app) fn moments_page(&mut self, ui: &mut Ui, count: usize) {
        library_tools::section(ui, "Saved moments", count);
        ui.add_space(6.);
        let mut choice = None;
        for (index, m) in self
            .lib
            .moments
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, m)| m.video.visible(&self.lib))
        {
            let r = ui
                .allocate_exact_size(vec2(ui.available_width(), 73.), Sense::hover())
                .0;
            if ui.is_rect_visible(r) {
                let ui = &mut ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("moment", index))
                        .max_rect(r),
                );
                let share = m.video.id().is_some();
                let play = r
                    .with_max_x(r.right() - if share { 113. } else { 78. })
                    .shrink2(vec2(0., 3.));
                let click = ui
                    .interact(play, ui.id().with("play"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let t = chrome::transition(
                    ui.ctx(),
                    click.id.with("hover"),
                    click.hovered() || click.has_focus(),
                    0.14,
                );
                let fg = ui.visuals().text_color();
                let weak = ui.visuals().weak_text_color();
                if t > 0. {
                    ui.painter().rect_filled(
                        play,
                        5,
                        ui.visuals().widgets.hovered.bg_fill.gamma_multiply(t),
                    );
                }
                let time = stamp(m.millis as f64 / 1000.);
                let time = if m.end_ms.is_some() {
                    format!("↻ {time}")
                } else {
                    time
                };
                let title = if matches!(m.video.key, Key::Local(..)) && self.lib.spoiler_protection
                {
                    "Local file"
                } else {
                    &m.video.title
                };
                click.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("Play {title} from {time}"),
                    )
                });
                if click.clicked() {
                    choice = Some(("play", index))
                }
                let y = r.center().y;
                let x = r.left();
                chrome::icon(
                    ui,
                    "Player",
                    pos2(x + 16., y),
                    ui.visuals().hyperlink_color.lerp_to_gamma(fg, t),
                );
                ui.painter().text(
                    pos2(x + 34., y),
                    Align2::LEFT_CENTER,
                    time,
                    chrome::bold(12.),
                    fg,
                );
                let area = Rect::from_min_max(
                    pos2(
                        x + if r.width() < 355. { 75. } else { 86. },
                        y - if m.text.is_empty() { 20. } else { 30. },
                    ),
                    pos2(
                        play.right() - 6.,
                        y - if m.text.is_empty() { 0. } else { 10. },
                    ),
                );
                let mut clipped = chrome::text_line(ui, area, title, chrome::bold(13.), fg);
                let details = m.video.label(self);
                clipped |= chrome::text_line(
                    ui,
                    area.translate(vec2(0., 20.)),
                    &details,
                    FontId::proportional(11.5),
                    weak,
                );
                let mut preview = "";
                if !m.text.is_empty() {
                    let hidden = match m.video.key {
                        Key::Episode(id, n) => self.hide_episode(id, n),
                        Key::Edit(id, ref key) => self.hide_edit(id, edits::lookup(id, key)),
                        Key::Local(..) => self.lib.spoiler_protection,
                    };
                    preview = if hidden { "Note hidden" } else { &m.text };
                    clipped |= chrome::text_line(
                        ui,
                        area.translate(vec2(0., 40.)),
                        preview,
                        FontId::proportional(12.),
                        fg,
                    );
                }
                if clipped {
                    click.on_hover_text(format!("{title}\n{details}\n{preview}").trim());
                }
                if share && action_icon(ui, pos2(r.right() - 89., y), "share", true) {
                    choice = Some(("share", index));
                }
                for (offset, action) in [(54., "edit"), (19., "delete")] {
                    if action_icon(ui, pos2(r.right() - offset, y), action, true) {
                        choice = Some((action, index));
                    }
                }
                ui.painter()
                    .hline(r.x_range(), r.bottom(), ui.visuals().window_stroke);
            }
            if let Some((i, draft)) = &mut self.personal.editing
                && *i == index
            {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding = vec2(11., 7.);
                    let w = (ui.available_width() - 147.).max(96.);
                    let r = ui.add(chrome::input(
                        egui::TextEdit::singleline(draft)
                            .id(egui::Id::new(("moment-note", self.profiles.active, index)))
                            .margin(egui::Margin::symmetric(10, 7))
                            .desired_width(w)
                            .char_limit(500)
                            .hint_text("Add a note"),
                    ));
                    if ui.button("Save").clicked()
                        || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        choice = Some(("save", index));
                    }
                    if ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        choice = Some(("cancel", index));
                    }
                });
            }
        }
        if let Some((action, index)) = choice {
            let current = self.personal.editing.take();
            match action {
                "share" => self.share_saved_moment(index),
                "play" => {
                    let moment = self.lib.moments[index].clone();
                    self.open_personal(ui.ctx(), moment.video.clone(), Some(moment));
                }
                "edit" => {
                    let id = egui::Id::new(("moment-note", self.profiles.active, index));
                    ui.memory_mut(|mem| mem.request_focus(id));
                    self.personal.editing = Some((index, self.lib.moments[index].text.clone()))
                }
                "save" => {
                    if let Some((i, draft)) = current
                        && i == index
                    {
                        self.lib.moments[i].text = draft.trim().to_string();
                        self.dirty = true;
                    }
                }
                "delete" => {
                    self.lib.moments.remove(index);
                    self.dirty = true;
                }
                _ => {}
            }
        }
    }
}
