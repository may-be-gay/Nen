use super::*;

fn day_button(
    app: &mut App,
    ui: &mut Ui,
    r: Rect,
    day: u64,
    today: u64,
    data: &CalendarData,
    active: bool,
) -> egui::Response {
    let response = ui.interact(r, ui.id().with(("calendar-day", day)), Sense::click());
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let slots = data.days.get(&day).map_or(&[][..], Vec::as_slice);
    let caption = || match slots.len() {
        0 => label(day),
        1 => format!("{} · 1 release", label(day)),
        n => format!("{} · {n} releases", label(day)),
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, caption())
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.label(RichText::new(caption()).font(chrome::bold(12.5)));
            if slots.is_empty() {
                return;
            }
            ui.set_width((ui.ctx().content_rect().width() - 40.).clamp(150., 292.));
            ui.spacing_mut().item_spacing.y = 6.;
            for slot in slots.iter().take(4) {
                let a = &data.titles[&slot.id];
                let detail = if let Some(air) = slot.airing {
                    format!("{} · Episode {}", slot.clock, air.episode)
                } else if a.format == "MOVIE" {
                    "Film release".to_owned()
                } else {
                    "Premiere".to_owned()
                };
                ui.horizontal(|ui| {
                    if !app.lib.private && !(app.lib.spoiler_protection && day > today) {
                        let (art, _) = ui.allocate_exact_size(vec2(28., 42.), Sense::hover());
                        ui.painter().rect_filled(art, 3., ui.visuals().panel_fill);
                        chrome::icon(ui, "Player", art.center(), ui.visuals().weak_text_color());
                        if !a.cover.is_empty() {
                            app.poster(ui, a, art, 1.);
                        }
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        ui.add(
                            egui::Label::new(RichText::new(&a.title).font(chrome::bold(12.)))
                                .wrap(),
                        );
                        panels::caption(ui, detail);
                    });
                });
            }
            if slots.len() > 4 {
                panels::caption(ui, format!("{} more", slots.len() - 4));
            }
        })
}

// The year view uses the same local day keys as the detailed grid. Only the
// visible months need to lay out text, even when the window is narrow.
pub(super) fn year_view(
    app: &mut App,
    ui: &mut Ui,
    year: u16,
    today: u64,
    data: &CalendarData,
) -> Option<(u64, bool)> {
    let days = &data.days;
    let width = ui.available_width();
    let cols = if width >= 930. {
        4
    } else if width >= 682. {
        3
    } else if width >= 432. {
        2
    } else {
        1
    };
    let gap = if width > 810. { 27. } else { 16. };
    let w = (width - gap * (cols - 1) as f32) / cols as f32;
    let cell_w = w / 7.;
    // Fit all three rows at desktop sizes, but keep days easy to hit on a short window.
    let visible = ui.ctx().content_rect().height() - 208.;
    let fit = (visible / (12 / cols) as f32 - 74.) / 6.;
    let min_h = if cols == 4 { 18. } else { 20. };
    let cell_h = (cell_w * 0.71).min(fit).clamp(min_h, 30.).floor();
    let h = 56. + 6. * cell_h;
    let rows = (12 / cols) as f32;
    let (bounds, _) = ui.allocate_exact_size(
        vec2(width, rows * h + (rows - 1.) * 18. + 1.),
        Sense::hover(),
    );
    let mut choice = None;
    let fg = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let accent = ui.visuals().hyperlink_color;
    for i in 0..12 {
        let pos = bounds.min + vec2((i % cols) as f32 * (w + gap), (i / cols) as f32 * (h + 18.));
        if !ui.is_rect_visible(Rect::from_min_size(pos, vec2(w, h))) {
            continue;
        }
        let month = i as u16 + 1;
        let span = period(civil_day(year, month, 1).unwrap(), false);
        let count: usize = days
            .range(span.first..span.end)
            .map(|(_, slots)| slots.len())
            .sum();
        let title = Rect::from_min_size(pos, vec2(w, 30.));
        let r = ui
            .interact(title, ui.id().with(("open-month", month)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let name = month_name(month);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        if r.gained_focus() {
            r.scroll_to_me(None);
        }
        if r.clicked() {
            choice = Some((span.first, false));
        }
        let color = if r.hovered() || r.has_focus() || span.contains(today) {
            accent
        } else {
            fg
        };
        let p = ui.painter();
        p.text(
            title.left_center() + vec2(5., 0.),
            Align2::LEFT_CENTER,
            name,
            chrome::bold(14.),
            color,
        );
        if count > 0 {
            p.text(
                title.right_center() - vec2(23., 0.),
                Align2::RIGHT_CENTER,
                if count == 1 {
                    "1 release".into()
                } else {
                    format!("{count} releases")
                },
                FontId::proportional(11.5),
                weak,
            );
        }
        chrome::icon(ui, "Next", title.right_center() - vec2(8., 0.), color);
        p.hline(title.x_range(), title.bottom(), ui.visuals().window_stroke);
        for (i, d) in ["M", "T", "W", "T", "F", "S", "S"].into_iter().enumerate() {
            p.text(
                pos + vec2(cell_w * (i as f32 + 0.5), 45.),
                Align2::CENTER_CENTER,
                d,
                FontId::proportional(10.5),
                weak,
            );
        }
        for day in span.first..span.end {
            let n = day - span.first;
            let center = pos
                + vec2(
                    (day % 7) as f32 * cell_w + cell_w / 2.,
                    57. + ((n + span.first % 7) / 7) as f32 * cell_h + cell_h / 2.,
                );
            let amount = days.get(&day).map_or(0, Vec::len);
            let rect = Rect::from_center_size(center, vec2(cell_w, cell_h));
            let r = day_button(app, ui, rect, day, today, data, false);
            let p = ui.painter();
            let highlighted = r.hovered() || r.has_focus();
            if highlighted || amount > 0 {
                p.circle_filled(
                    center,
                    cell_h * 0.46,
                    if highlighted {
                        ui.visuals().widgets.hovered.bg_fill
                    } else {
                        accent.gamma_multiply(if amount > 1 { 0.32 } else { 0.18 })
                    },
                );
            }
            if day == today {
                p.circle_stroke(center, cell_h * 0.46, (1.2, accent));
            }
            p.text(
                center,
                Align2::CENTER_CENTER,
                n + 1,
                if amount > 0 {
                    chrome::bold(12.)
                } else {
                    FontId::proportional(11.5)
                },
                if highlighted || day == today || amount > 0 {
                    fg
                } else {
                    weak
                },
            );
            if r.clicked() {
                choice = Some((day, true));
            }
        }
    }
    choice
}

impl App {
    pub(super) fn month_grid(&mut self, ui: &mut Ui, data: &CalendarData, today: u64) {
        let span = data.span;
        let width = ui.available_width();
        let cell = width / 7.;
        let gap = if cell < 55. { 2. } else { 4. };
        let height = (cell * 0.92).clamp(45., 88.);
        let rows = (span.end - span.first + span.first % 7).div_ceil(7);
        let (grid, _) =
            ui.allocate_exact_size(vec2(width, rows as f32 * height + 32.), Sense::hover());
        let weak = ui.visuals().weak_text_color();
        let fg = ui.visuals().text_color();
        let accent = ui.visuals().hyperlink_color;
        for (n, label) in DAYS.iter().enumerate() {
            ui.painter().text(
                grid.min + vec2((n as f32 + 0.5) * cell, 11.),
                Align2::CENTER_CENTER,
                if cell < 40. { &label[..1] } else { label },
                chrome::bold(12.),
                weak,
            );
        }
        let start = span.first - span.first % 7;
        for offset in 0..rows * 7 {
            let day = start + offset;
            let origin = grid.min
                + vec2(
                    (offset % 7) as f32 * cell,
                    32. + (offset / 7) as f32 * height,
                );
            let r = Rect::from_min_size(origin, vec2(cell, height)).shrink(gap * 0.5);
            if !ui.is_rect_visible(r) {
                continue;
            }
            let selected = self.schedule.selected == Some(day);
            let slots = data.days.get(&day).map_or(&[][..], Vec::as_slice);
            let count = slots.len();
            let button = day_button(self, ui, r, day, today, data, selected);
            let t = chrome::transition(
                ui.ctx(),
                button.id.with("calendar"),
                selected || button.hovered() || button.has_focus(),
                0.12,
            );
            let tall = cell >= 72. && height >= 64.;
            let v = ui.visuals();
            let fill = v
                .panel_fill
                .lerp_to_gamma(v.window_fill, if count > 0 { 0.82 } else { 0.36 });
            let bg = if span.contains(day) {
                fill
            } else {
                v.panel_fill
            };
            ui.painter().rect(
                r,
                5.,
                bg.lerp_to_gamma(v.widgets.hovered.bg_fill, t),
                if selected {
                    Stroke::new(1.2_f32, accent)
                } else {
                    Stroke::NONE
                },
                StrokeKind::Inside,
            );
            let center = if tall {
                r.min + vec2(17., 16.)
            } else {
                r.center() - vec2(0., 4.)
            };
            if today == day {
                ui.painter().circle_filled(center, 11., accent);
            }
            let color = if today == day {
                v.panel_fill
            } else if !span.contains(day) {
                weak.gamma_multiply(0.48)
            } else if count > 0 || selected {
                fg
            } else {
                weak
            };
            let number = date(day * DAY).unwrap().wDay;
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                number,
                chrome::bold(13.),
                color,
            );
            if count > 0 {
                let cover_width = ((height - 37.) / 1.5).clamp(16., 26.);
                let limit = ((r.width() - 12.) / (cover_width + 3.))
                    .floor()
                    .clamp(1., 3.) as usize;
                if tall && !self.lib.private && !(self.lib.spoiler_protection && day > today) {
                    let shown = count.min(limit);
                    for (i, slot) in slots.iter().take(shown).enumerate() {
                        let size = vec2(cover_width, cover_width * 1.5);
                        let art = Rect::from_min_size(
                            r.left_bottom()
                                + vec2(7. + i as f32 * (cover_width + 3.), -size.y - 7.),
                            size,
                        );
                        ui.painter()
                            .rect_filled(art, 3., ui.visuals().widgets.hovered.bg_fill);
                        chrome::icon(ui, "Player", art.center(), weak);
                        self.poster(ui, &data.titles[&slot.id], art, 1.);
                    }
                    if count > shown {
                        ui.painter().text(
                            r.right_top() + vec2(-8., 16.),
                            Align2::RIGHT_CENTER,
                            format!("+{}", count - shown),
                            FontId::proportional(11.5),
                            weak,
                        );
                    }
                } else {
                    let n = count.min(3);
                    for i in 0..n {
                        ui.painter().circle_filled(
                            r.center_bottom() + vec2(i as f32 * 6. - (n - 1) as f32 * 3., -10.),
                            2.,
                            accent,
                        );
                    }
                }
            }
            if button.clicked() {
                if !span.contains(day) {
                    if (1970..=2037).contains(&date(day * DAY).unwrap().wYear) {
                        self.schedule.anchor = Some(day);
                        self.schedule.selected = Some(day);
                    }
                } else {
                    self.schedule.selected = (!selected).then_some(day);
                }
                ui.ctx().request_repaint();
            }
        }
    }
}
