use super::*;
use egui::{Color32, Rect, Stroke};

fn action_icon(ui: &mut Ui, center: egui::Pos2, action: &str, enabled: bool) -> bool {
    let label = match action {
        "up" => "Move up",
        "down" => "Move down",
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

fn line(ui: &Ui, area: Rect, label: &str, font: FontId, color: Color32) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, color);
    job.wrap.max_width = area.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let value = ui.painter().layout_job(job);
    let clipped = value.elided;
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(area))
        .galley(
            area.left_center() - vec2(0., value.size().y * 0.5),
            value,
            color,
        );
    clipped
}

impl App {
    pub(in crate::app) fn queue_page(&mut self, ui: &mut Ui) {
        let visible = self.visible_queue();
        ui.set_max_width(ui.available_width().min(900.));
        ui.horizontal(|ui| {
            ui.label(RichText::new("Up next").font(chrome::bold(16.)));
            if !visible.is_empty() {
                ui.weak(format!("({})", visible.len()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("Play queue").min_size(vec2(96., 33.)))
                        .clicked()
                    {
                        self.play_queued(ui.ctx(), visible[0]);
                    }
                });
            }
        });
        ui.add_space(8.);
        if visible.is_empty() {
            ui.weak("Right-click an episode or film and select Add to queue.");
            return;
        }
        let mut choice = None;
        for (row, &index) in visible.iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 73.), Sense::hover());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let v = &self.lib.solo_queue[index];
            let title = v.title.clone();
            let label = v.label(self);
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
                if !art.cover.is_empty() {
                    self.poster(
                        ui,
                        &art,
                        Rect::from_center_size(pos2(x + 58., y), vec2(36., 54.)),
                        1.,
                    );
                }
                let start = x + if art.cover.is_empty() { 43. } else { 89. };
                let area = Rect::from_min_max(pos2(start, y - 20.), pos2(play.right() - 6., y));
                let clipped = line(
                    ui,
                    area,
                    &title,
                    chrome::bold(13.),
                    ui.visuals().text_color(),
                );
                let short = line(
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
    pub(in crate::app) fn moments_page(&mut self, ui: &mut Ui) -> bool {
        if self.lib.private || !self.lib.moments.iter().any(|m| m.video.visible(&self.lib)) {
            return false;
        }
        ui.set_max_width(ui.available_width().min(760.));
        ui.label(RichText::new("Saved moments").font(chrome::bold(16.)));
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
                .allocate_exact_size(
                    vec2(
                        ui.available_width(),
                        if m.text.is_empty() { 60. } else { 80. },
                    ),
                    Sense::hover(),
                )
                .0;
            if ui.is_rect_visible(r) {
                ui.push_id(("moment", index), |ui| {
                    let play = r.with_max_x(r.right() - 78.).shrink2(vec2(0., 3.));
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
                    let title =
                        if matches!(m.video.key, Key::Local(..)) && self.lib.spoiler_protection {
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
                    chrome::icon(ui, "Player", pos2(x + 16., y), weak.lerp_to_gamma(fg, t));
                    ui.painter().text(
                        pos2(x + 34., y),
                        Align2::LEFT_CENTER,
                        time,
                        chrome::bold(12.),
                        fg,
                    );
                    let area = Rect::from_min_max(
                        pos2(x + 91., r.top() + 10.),
                        pos2(play.right() - 6., r.top() + 30.),
                    );
                    let mut clipped = line(ui, area, title, chrome::bold(13.), fg);
                    let details = m.video.label(self);
                    clipped |= line(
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
                            Key::Edit(id, ref key) => {
                                self.lib.spoiler_protection
                                    && !self
                                        .lib
                                        .entries
                                        .get(&id)
                                        .and_then(|e| e.edits.records.get(key))
                                        .is_some_and(|e| e.watched)
                            }
                            Key::Local(..) => self.lib.spoiler_protection,
                        };
                        preview = if hidden { "Note hidden" } else { &m.text };
                        clipped |= line(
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
                    for (offset, action) in [(54., "edit"), (19., "delete")] {
                        if action_icon(ui, pos2(r.right() - offset, y), action, true) {
                            choice = Some((action, index));
                        }
                    }
                    ui.painter()
                        .hline(r.x_range(), r.bottom(), ui.visuals().window_stroke);
                });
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
        true
    }
}
