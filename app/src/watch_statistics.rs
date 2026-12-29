use super::*;
use egui::pos2;

fn duration(ms: u64) -> String {
    let mins = ms / 60_000;
    if mins > 59 {
        format!("{} h {} min", mins / 60, mins % 60)
    } else if (1..1000).contains(&ms) {
        "<1 s".into()
    } else if ms > 0 && mins == 0 {
        format!("{} s", ms / 1000)
    } else {
        format!("{mins} min")
    }
}

#[derive(Default)]
pub(super) struct Stats {
    episodes: u64,
    archived: u64,
    imported: u64,
    finished: usize,
    genres: Vec<(String, usize)>,
}

fn stats(lib: &Library) -> Stats {
    let mut result = Stats::default();
    let mut genres = HashMap::new();
    for e in lib.entries.values() {
        // An imported rewatch can have no local history yet. The original
        // run is complete even when the new run is still at episode zero.
        let total = e.anime.episode_total();
        let current = if e.status == "PLANNING" {
            0
        } else {
            watched(e)
        };
        let completed = matches!(e.status.as_str(), "COMPLETED" | "REPEATING")
            || (e.status == "CURRENT" && total.is_some_and(|length| current == u64::from(length)))
            || e.repeat > 0
            || e.history.iter().any(|run| run.completed.is_some());
        if !completed && (e.status == "PLANNING" || !started(e)) {
            continue;
        }
        result.finished += usize::from(completed);
        result.episodes += current;

        // A saved run and a provider repeat often describe the same viewing.
        // Prefer its recorded episode count, including out-of-order marks.
        let limit = total.unwrap_or(u32::MAX);
        for run in &e.history {
            let count = u64::from(run.count.min(limit))
                + run
                    .episodes
                    .iter()
                    .filter(|(n, ep)| **n > run.count && **n <= limit && ep.watched)
                    .count() as u64;
            result.archived += count;
        }
        // The repeat counter only includes completed rewatches. A local
        // archive already accounts for one prior run, even if it was partial.
        let rewatching = e.status == "REPEATING"
            || (!e.history.is_empty()
                && e.status != "COMPLETED"
                && e.completed.is_none()
                && e.started > 0);
        let prior_runs = u64::from(e.repeat) + u64::from(rewatching);
        let missing = prior_runs.saturating_sub(e.history.len() as u64);
        result.imported += missing * u64::from(total.unwrap_or(0));
        for name in &e.anime.genres {
            if !name.trim().is_empty() {
                *genres.entry(name).or_insert(0) += 1;
            }
        }
    }
    result.episodes += result.archived + result.imported;
    result.genres = genres
        .into_iter()
        .map(|(name, n)| (name.clone(), n))
        .collect();
    result
        .genres
        .sort_by(|(a, n), (b, m)| m.cmp(n).then(a.cmp(b)));
    result.genres.truncate(5);
    result
}

// The local clock counts active playback only. Keep the imported list counts
// and service-specific, all-time estimates out of the monthly graph.
fn metrics(ui: &mut Ui, cells: &[(&str, String, &str)]) {
    let cols = if ui.available_width() >= 620. {
        4
    } else if ui.available_width() >= 265. {
        2
    } else {
        1
    };
    let fg = ui.visuals().text_color();
    let muted = ui.visuals().weak_text_color();
    for group in cells.chunks(cols) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.), Sense::hover());
        let width = r.width() / group.len() as f32;
        for (i, (label, value, hint)) in group.iter().enumerate() {
            let x = r.left() + width * i as f32;
            if i > 0 {
                ui.painter().vline(
                    x - width * 0.09,
                    r.y_range().shrink(8.),
                    ui.visuals().window_stroke,
                );
            }
            let area = egui::Rect::from_min_size(pos2(x, r.top()), vec2(width * 0.91, r.height()));
            let font = chrome::bold(if width < 173. { 17. } else { 23. });
            let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(area));
            p.text(
                pos2(x, r.top() + 11.),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(12.),
                muted,
            );
            p.text(pos2(x, r.top() + 40.), Align2::LEFT_CENTER, value, font, fg);
            let response = ui.interact(area, ui.id().with(label), Sense::hover());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{label} {value}"))
            });
            response.on_hover_text(format!("{value} · {hint}"));
        }
    }
}

fn graph(ui: &mut Ui, lib: &Library, active: &mut Option<u32>, current: u32) {
    let year = current / 100;
    let first = lib
        .watch_millis
        .keys()
        .map(|key| key / 100)
        .find(|y| (1970..=year).contains(y))
        .unwrap_or(year);
    let mut shown = active.unwrap_or(year).clamp(first, year);
    ui.horizontal_wrapped(|ui| {
        ui.set_min_height(32.);
        ui.label(RichText::new("Monthly watch time").font(chrome::bold(16.)));
        let controls = if first < year { 112. } else { 42. };
        if ui.available_size_before_wrap().x < controls {
            ui.end_row();
        }
        ui.allocate_ui_with_layout(
            vec2(ui.available_size_before_wrap().x, 30.),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if first < year
                    && chrome::square_sized(ui, "Next", "Next year", shown < year, 28.).clicked()
                {
                    shown += 1;
                }
                ui.label(RichText::new(shown.to_string()).font(chrome::bold(13.)));
                if first < year
                    && chrome::square_sized(ui, "Previous", "Previous year", shown > first, 28.)
                        .clicked()
                {
                    shown -= 1;
                }
            },
        );
    });
    *active = (shown < year).then_some(shown);
    let amounts: [u64; 12] = std::array::from_fn(|i| {
        lib.watch_millis
            .get(&(shown * 100 + i as u32 + 1))
            .copied()
            .unwrap_or_default()
    });
    let peak = *amounts.iter().max().unwrap();
    let total = amounts.iter().fold(0u64, |s, &v| s.saturating_add(v));
    ui.label(
        RichText::new(format!("{} in {shown}", duration(total)))
            .size(12.)
            .weak(),
    );
    ui.add_space(14.);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 170.), Sense::hover());
    let v = ui.visuals();
    let weak = v.weak_text_color();
    let accent = v.hyperlink_color;
    let fg = v.text_color();
    let plot = egui::Rect::from_min_max(area.min + vec2(36., 9.), area.max - vec2(0., 25.));
    let pitch = plot.width() / 12.;
    let (unit, suffix) = if peak >= 3_600_000 {
        (3_600_000., "h")
    } else if peak >= 60_000 || peak == 0 {
        (60_000., "m")
    } else {
        (1_000., "s")
    };
    let raw = (peak as f64 / unit / 4.).max(1.);
    let increment = 10_f64.powf(raw.log10().floor());
    let step = (raw / increment).ceil() * increment;
    for i in 0..=4 {
        let y = plot.bottom() - plot.height() * i as f32 / 4.;
        let name = if i == 0 {
            "0".to_owned()
        } else {
            format!("{}{suffix}", i as f64 * step)
        };
        ui.painter().text(
            pos2(plot.left() - 8., y),
            Align2::RIGHT_CENTER,
            name,
            FontId::proportional(10.5),
            weak,
        );
        ui.painter().hline(
            plot.x_range(),
            y,
            (
                1.,
                v.window_stroke
                    .color
                    .gamma_multiply(if i == 0 { 1. } else { 0.65 }),
            ),
        );
    }
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    for (i, ms) in amounts.into_iter().enumerate() {
        let x = plot.left() + (i as f32 + 0.5) * pitch;
        let rect =
            egui::Rect::from_center_size(pos2(x, area.center().y), vec2(pitch, area.height()));
        let hit = ui.interact(rect, ui.id().with(("month-time", i)), Sense::hover());
        let current_month = shown * 100 + i as u32 + 1 == current;
        let hovered = hit.hovered();
        let t = chrome::transition(ui.ctx(), hit.id, hovered, 0.12);
        let w = (pitch * 0.58).min(37.);
        let h = plot.height() * (ms as f64 / unit / (step * 4.)) as f32;
        if ms > 0 {
            let r = egui::Rect::from_center_size(
                pos2(x, plot.bottom() - h.max(2.) * 0.5),
                vec2(w, h.max(2.)),
            );
            let color = if current_month {
                accent
            } else {
                v.panel_fill.lerp_to_gamma(accent, 0.65)
            };
            ui.painter().rect_filled(
                r,
                egui::CornerRadius {
                    nw: 4,
                    ne: 4,
                    ..Default::default()
                },
                color.lerp_to_gamma(fg, t * 0.6),
            );
        }
        let label = months[i];
        ui.painter().text(
            pos2(x, area.bottom() - 7.),
            Align2::CENTER_CENTER,
            if pitch < 27. { &label[..1] } else { label },
            FontId::proportional(11.),
            if current_month || hovered { fg } else { weak },
        );
        if shown * 100 + i as u32 + 1 <= current {
            let detail = format!("{label} {shown} · {}", duration(ms));
            hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &detail));
            hit.on_hover_text(detail);
        }
    }
    if peak == 0 {
        let r = egui::Rect::from_center_size(plot.center(), vec2(160., 28.));
        ui.painter().rect_filled(r, 4., v.panel_fill);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            "No watch time recorded",
            FontId::proportional(12.),
            weak,
        );
    }
}
fn genres_view(ui: &mut Ui, rows: &[(String, usize)]) {
    ui.set_min_height(32.);
    ui.horizontal(|ui| {
        ui.set_min_height(32.);
        ui.label(RichText::new("Top genres").font(chrome::bold(16.)));
    });
    let Some((_, max)) = rows.first() else {
        ui.label(RichText::new("No genre data yet.").weak().size(12.));
        return;
    };
    ui.label(RichText::new("By titles watched").weak().size(12.));
    ui.add_space(8.);
    for (i, (genre, n)) in rows.iter().enumerate() {
        let (row, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
        let fg = ui.visuals().text_color();
        let accent = ui.visuals().hyperlink_color;
        let rail =
            egui::Rect::from_min_size(row.left_bottom() - vec2(0., 6.), vec2(row.width(), 4.));
        let p = ui.painter();
        p.text(
            row.min,
            Align2::LEFT_TOP,
            genre,
            FontId::proportional(12.5),
            fg,
        );
        p.text(
            row.right_top(),
            Align2::RIGHT_TOP,
            n,
            chrome::bold(12.5),
            fg,
        );
        p.rect_filled(rail, 2., ui.visuals().window_stroke.color);
        let color = accent.lerp_to_gamma(ui.visuals().panel_fill, 0.09 * i as f32);
        p.rect_filled(
            rail.with_max_x(rail.left() + rail.width() * (*n as f32 / *max as f32)),
            2.,
            color,
        );
        r.on_hover_text(format!(
            "{genre} · {n} {}",
            if *n == 1 { "title" } else { "titles" }
        ));
    }
}

fn break_line(ui: &mut Ui) {
    ui.add_space(17.);
    ui.separator();
    ui.add_space(17.);
}

impl App {
    pub(super) fn statistics(&mut self, ui: &mut Ui) {
        let time = month();
        let lib = &self.lib;
        let total = lib
            .watch_millis
            .values()
            .copied()
            .fold(0u64, u64::saturating_add);
        let recent = lib.watch_millis.get(&time).copied().unwrap_or_default();
        let summary = self.library_tools.summary.get_or_insert_with(|| stats(lib));
        let episode_detail = format!(
            "{} current · {} in local history · {} from imported rewatches",
            summary.episodes - summary.archived - summary.imported,
            summary.archived,
            summary.imported,
        );
        metrics(
            ui,
            &[
                (
                    "Time in Nen",
                    duration(total),
                    "Active playback since tracking began in Nen. Private sessions are excluded.",
                ),
                (
                    "This month",
                    duration(recent),
                    "Active playback in Nen this month",
                ),
                (
                    "Episodes watched",
                    summary.episodes.to_string(),
                    &episode_detail,
                ),
                (
                    "Titles finished",
                    summary.finished.to_string(),
                    "Each title counts once, including titles you are watching again",
                ),
            ],
        );
        break_line(ui);
        let w = ui.available_width();
        if w >= 690. {
            let left = (w * 0.62).floor();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 40.;
                ui.vertical(|ui| {
                    ui.set_width(left);
                    ui.spacing_mut().item_spacing.x = 8.;
                    graph(ui, lib, &mut self.library_tools.year, time);
                });
                ui.vertical(|ui| {
                    ui.set_width(w - left - 40.);
                    genres_view(ui, &summary.genres);
                });
            });
        } else {
            graph(ui, lib, &mut self.library_tools.year, time);
            ui.add_space(20.);
            genres_view(ui, &summary.genres);
        }
        if !lib.private {
            break_line(ui);
            self.account_statistics(ui);
        }
        ui.add_space(22.);
    }

    fn account_statistics(&mut self, ui: &mut Ui) {
        let mut open = false;
        let connected = self.accounts.watch_totals().len() > 0;
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(32.);
            ui.label(RichText::new("Account totals").font(chrome::bold(16.)))
                .on_hover_text("Each service tracks watch time separately from Nen.");
            let label = if connected {
                "Manage accounts"
            } else {
                "Connect account"
            };
            if ui.available_size_before_wrap().x < 144. {
                ui.end_row();
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_size_before_wrap().x, 32.),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    open = chrome::quiet_button(ui, label, true);
                },
            );
        });
        if open {
            self.open_dialog(Dialog::Settings);
            self.tab = "Account";
        }
        if !connected {
            ui.label(
                RichText::new("Connect AniList or MyAnimeList to see your all-time totals.")
                    .size(12.)
                    .weak(),
            );
            return;
        }
        ui.add_space(6.);
        let wide = ui.available_width() >= 580.;
        let labels = ["Watch time", "Episodes", "Titles finished", "Mean score"];
        let print = |ui: &mut Ui, name: &str, values: [&str; 4], header: bool| {
            let width = ui.available_width();
            let (r, response) =
                ui.allocate_exact_size(vec2(width, if header { 30. } else { 43. }), Sense::hover());
            let fg = ui.visuals().text_color();
            let weak = ui.visuals().weak_text_color();
            let color = if header { weak } else { fg };
            let x = r.left() + 3.;
            ui.painter().text(
                pos2(x, r.center().y),
                Align2::LEFT_CENTER,
                name,
                if header {
                    FontId::proportional(12.)
                } else {
                    chrome::bold(13.)
                },
                color,
            );
            for (v, frac) in values.iter().zip([0.40, 0.59, 0.8, 1.]) {
                ui.painter().text(
                    pos2(r.left() + (width - 6.) * frac, r.center().y),
                    Align2::RIGHT_CENTER,
                    v,
                    FontId::proportional(if header { 12. } else { 13. }),
                    color,
                );
            }
            ui.painter()
                .hline(r.x_range(), r.bottom(), ui.visuals().window_stroke);
            response
        };
        if wide {
            print(ui, "Service", labels, true);
        }
        for (provider, totals, synced) in self.accounts.watch_totals() {
            let show_info = |ui: &mut Ui| {
                if totals.is_none() {
                    ui.label(format!("Refresh {provider} in Account to load totals."));
                    return;
                }
                ui.label(format!("All-time totals from {provider}"));
                if let Some(date) = accounts::sync_time(synced) {
                    ui.weak(format!("Last sync · {date}"));
                }
            };
            let t = totals.unwrap_or_default();
            let missing = || "–".to_owned();
            let cells = [
                t.minutes
                    .map(|m| duration(m.saturating_mul(60000)))
                    .unwrap_or_else(missing),
                t.episodes.map(|n| n.to_string()).unwrap_or_else(missing),
                t.completed.map(|n| n.to_string()).unwrap_or_else(missing),
                t.score
                    .map(|s| format!("{:.2} / 10", (s * 100.).round() / 100.))
                    .unwrap_or_else(missing),
            ];
            if wide {
                print(ui, provider, cells.each_ref().map(String::as_str), false)
                    .on_hover_ui(show_info);
            } else {
                ui.label(RichText::new(provider).font(chrome::bold(14.)))
                    .on_hover_ui(show_info);
                ui.add_space(6.);
                for (name, value) in labels.into_iter().zip(cells) {
                    ui.horizontal(|ui| {
                        ui.weak(name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(value);
                        });
                    });
                }
                ui.add_space(10.);
            }
        }
    }
}
