use super::*;
use egui::{Align2, FontId, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime},
};

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

// A day is a local civil date, counted from Monday, Jan 1, 1601. Converting
// each airing independently keeps both sides of a daylight saving change right.
const TICKS: u64 = 10_000_000;
const EPOCH: u64 = 11_644_473_600;

fn date(seconds: u64) -> Option<SYSTEMTIME> {
    let ticks = seconds.checked_mul(TICKS)?;
    let stamp = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    (unsafe { FileTimeToSystemTime(&stamp, &mut utc) } != 0).then_some(utc)
}

fn local(seconds: u64) -> Option<(u64, String)> {
    let utc = date(seconds.checked_add(EPOCH)?)?;
    let mut local = SYSTEMTIME::default();
    let mut wall = FILETIME::default();
    if unsafe {
        SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut wall) == 0
    } {
        return None;
    }
    let ticks = (wall.dwHighDateTime as u64) << 32 | wall.dwLowDateTime as u64;
    Some((
        ticks / TICKS / DAY,
        format!("{:02}:{:02}", local.wHour, local.wMinute),
    ))
}

fn label(day: u64) -> String {
    let Some(d) = date(day * DAY) else {
        return String::new();
    };
    format!("{} {}", MONTHS[d.wMonth as usize - 1], d.wDay)
}

#[test]
fn local_midnight_crosses_year_without_switching_week() {
    use windows_sys::Win32::System::Time::TzSpecificLocalTimeToSystemTime;
    let midnight = SYSTEMTIME {
        wYear: 2027,
        wMonth: 1,
        wDay: 1,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut stamp = FILETIME::default();
    unsafe {
        assert_ne!(
            TzSpecificLocalTimeToSystemTime(std::ptr::null(), &midnight, &mut utc),
            0
        );
        assert_ne!(SystemTimeToFileTime(&utc, &mut stamp), 0);
    }
    let ticks = (stamp.dwHighDateTime as u64) << 32 | stamp.dwLowDateTime as u64;
    let at = ticks / TICKS - EPOCH;
    let (day, clock) = local(at).unwrap();
    assert_eq!(clock, "00:00");
    assert_eq!(DAYS[day as usize % 7], "Fri");
    assert_eq!(label(day), "Jan 1");
    assert_eq!(label(day - day % 7), "Dec 28");
    assert_eq!(label(day - day % 7 + 6), "Jan 3");
    assert_eq!(local(at - 1), Some((day - 1, "23:59".into())));
    assert!(local(u64::MAX).is_none());
}

fn day_picker(ui: &mut Ui, today: u64, selected: &mut u64, counts: &[usize; 7]) {
    let monday = today - today % 7;
    let gap = if ui.available_width() > 480. { 8. } else { 3. };
    let width = ((ui.available_width() - 6. * gap) / 7.).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (index, count) in counts.iter().enumerate() {
            let day = monday + index as u64;
            let Some(d) = date(day * DAY) else {
                continue;
            };
            let (rect, response) = ui.allocate_exact_size(vec2(width, 62.), Sense::click());
            let active = day == *selected;
            let noun = if *count == 1 { "episode" } else { "episodes" };
            let caption = format!("{} {}, {count} {noun}", DAYS[index], label(day));
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, &caption)
            });
            let hover = chrome::transition(
                ui.ctx(),
                response.id.with("day"),
                active || response.hovered() || response.has_focus(),
                0.12,
            );
            let palette = ui.visuals();
            let muted = palette.weak_text_color();
            let fg = palette.text_color();
            let accent = palette.hyperlink_color;
            let p = ui.painter();
            p.rect(
                rect,
                4.,
                palette.widgets.hovered.bg_fill.gamma_multiply(hover),
                if active {
                    Stroke::new(1_f32, accent)
                } else {
                    palette.window_stroke
                },
                StrokeKind::Inside,
            );
            let c = rect.center();
            p.text(
                c - vec2(0., 15.),
                Align2::CENTER_CENTER,
                if day == today && width > 45. {
                    "Today"
                } else {
                    DAYS[index]
                },
                FontId::proportional(11.),
                muted.lerp_to_gamma(fg, hover),
            );
            p.text(
                c + vec2(0., 3.),
                Align2::CENTER_CENTER,
                d.wDay,
                chrome::bold(16.),
                if day == today { accent } else { fg },
            );
            if *count != 0 {
                p.circle_filled(c + vec2(0., 21.), 2., accent);
            }
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(caption)
                .clicked()
            {
                *selected = day;
            }
        }
    });
}

fn bell(ui: &mut Ui, rect: Rect, id: egui::Id, kind: Option<Kind>) -> Option<Option<Kind>> {
    let response = ui.interact(rect, id, Sense::click());
    let label = kind.map_or("Remind me", Kind::label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hover = chrome::transition(
        ui.ctx(),
        id.with("bell"),
        response.hovered() || response.has_focus(),
        0.12,
    );
    let palette = ui.visuals();
    let color = if kind.is_some() {
        palette.hyperlink_color
    } else {
        palette.weak_text_color()
    };
    let p = ui.painter();
    p.rect_filled(
        rect,
        4.,
        palette.widgets.hovered.bg_fill.gamma_multiply(hover),
    );
    chrome::bell_icon(
        p,
        rect.center(),
        color.lerp_to_gamma(palette.text_color(), hover),
        kind.is_some(),
    );
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label);
    if !response.clicked() && !response.context_menu_opened() {
        return None;
    }
    let mut menu = Menu::new();
    menu.add(Some(Kind::Episode), "Player", Kind::Episode.label());
    menu.add(Some(Kind::Dub), "Audio", Kind::Dub.label());
    menu.add(Some(Kind::Both), "Bell", Kind::Both.label());
    if kind.is_some() {
        menu.divide();
        menu.add(None, "Mute bell", "Turn off reminders");
    }
    menu.show(egui::Popup::menu(&response), Some("Remind me about"))
}

fn line(ui: &Ui, x: f32, y: f32, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap.max_width = width.max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(pos2(x, y - galley.size().y * 0.5), galley, color);
}

impl App {
    fn week_row(&mut self, ui: &mut Ui, a: &Anime, slot: Option<(Airing, &str)>, time: u64) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let enabled = self.can_remind(a);
        let id = ui.make_persistent_id(("airing", a.id, slot.map(|(row, _)| row.episode)));
        let mut content = rect;
        if enabled {
            content.max.x -= 48.;
        }
        let response = ui.interact(content, id, Sense::click());
        let hover = chrome::transition(
            ui.ctx(),
            id.with("entry"),
            response.hovered() || response.has_focus(),
            0.12,
        );
        let muted = ui.visuals().weak_text_color();
        let fg = ui.visuals().text_color();
        let palette = ui.visuals();
        let painter = ui.painter();
        painter.hline(rect.x_range(), rect.top(), palette.window_stroke);
        painter.rect_filled(
            rect.shrink2(vec2(0., 2.)),
            4.,
            palette.widgets.hovered.bg_fill.gamma_multiply(hover),
        );
        let mut x = content.left() + 8.;
        let y = content.center().y;
        let remind = (!self.lib.private)
            .then(|| self.lib.reminders.get(&a.id))
            .flatten();
        let kind = remind.map(|r| r.kind);
        let mut hidden = self.lib.private;
        let detail = if let Some((air, clock)) = slot {
            let future = air.airing_at > time;
            hidden |= self.lib.spoiler_protection && future;
            painter.text(
                pos2(x, y - 10.),
                Align2::LEFT_CENTER,
                clock,
                chrome::bold(13.),
                fg,
            );
            painter.text(
                pos2(x, y + 10.),
                Align2::LEFT_CENTER,
                if future { "Airs" } else { "Aired" },
                FontId::proportional(11.),
                muted,
            );
            x += 60.;
            let status = match remind.and_then(|r| r.recent.get(&air.episode)) {
                Some(r) if !future && r.dub => " · English dub available",
                Some(r) if !future && r.episode && kind == Some(Kind::Dub) => {
                    " · Waiting for English dub"
                }
                Some(r) if !future && r.episode => " · Release available",
                _ => "",
            };
            let mut detail = format!("Episode {}{status}", air.episode);
            if self.lib.episode_names
                && !self.lib.private
                && !future
                && let Some(entry) = self.lib.entries.get(&a.id)
                && (!self.lib.spoiler_protection || entry.is_watched(air.episode))
                && let Some(name) = crate::episodes::saved_title(entry, air.episode)
            {
                detail.push_str(" · ");
                detail.push_str(name);
            }
            detail
        } else if let Some(reminder) = remind {
            hidden |= self.lib.spoiler_protection && a.airing_status == "NOT_YET_RELEASED";
            let next = reminder
                .recent
                .iter()
                .rev()
                .find(|(_, item)| item.dub || (item.episode && reminder.kind != Kind::Dub));
            if let Some((ep, item)) = next {
                let detail = if item.dub {
                    "English dub available"
                } else {
                    "Release available"
                };
                format!("{} · Episode {ep} · {detail}", reminder.kind.label())
            } else {
                reminder.kind.label().to_owned()
            }
        } else {
            return;
        };
        if rect.width() > 285. {
            let cover = Rect::from_center_size(pos2(x + 18., y), vec2(36., 54.));
            painter.rect_filled(cover, 4., ui.visuals().window_fill);
            if hidden || a.cover.is_empty() {
                chrome::icon(ui, "Changelog", cover.center(), muted);
            } else {
                self.poster(ui, a, cover, 1.);
            }
            x += 48.;
        }
        let width = content.right() - x - 5.;
        line(ui, x, y - 10., width, &a.title, chrome::bold(13.), fg);
        line(
            ui,
            x,
            y + 10.,
            width,
            &detail,
            FontId::proportional(11.5),
            muted,
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &a.title));
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.select(a.clone());
            if let Some((row, _)) = slot.filter(|(row, _)| row.airing_at <= time) {
                self.show_all_episodes = row.episode > 50;
                self.episode_data.scroll_to = Some(row.episode);
            }
        }
        if enabled
            && let Some(choice) = bell(
                ui,
                Rect::from_center_size(pos2(rect.right() - 24., y), vec2(33., 33.)),
                id.with("remind"),
                kind,
            )
        {
            self.set_reminder(a, choice);
        }
    }

    pub(in crate::app) fn this_week(&mut self, ui: &mut Ui) {
        let time = now();
        let Some((today, _)) = local(time) else {
            ui.weak("Local time is unavailable.");
            return;
        };
        let monday = today - today % 7;
        let frame = ui.ctx().cumulative_frame_nr();
        if self.schedule.last_frame.is_none_or(|n| frame > n + 1) {
            self.schedule.next_poll = 0;
            ui.ctx().request_repaint();
        }
        self.schedule.last_frame = Some(frame);
        self.schedule.visible = true;
        ui.set_max_width(ui.available_width().min(800.));
        let mut reminders: Vec<_> = self
            .lib
            .reminders
            .values()
            .filter(|r| !self.lib.private && public(&self.lib, &r.anime))
            .map(|r| r.anime.id)
            .collect();
        if reminders.is_empty() {
            self.schedule.reminders = false;
        }
        let managing = self.schedule.reminders;
        let narrow = ui.available_width() < 450.;
        ui.horizontal(|ui| {
            let title = if managing {
                "Reminders".to_owned()
            } else {
                format!("{} – {}", label(monday), label(monday + 6))
            };
            ui.label(RichText::new(title).font(chrome::bold(if narrow { 13. } else { 17. })));
            if !narrow && !managing {
                ui.weak("Local time")
                    .on_hover_text("Air times can differ from release times.");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.lib.private
                    && !managing
                    && !narrow
                    && chrome::square(
                        ui,
                        "Refresh",
                        "Refresh schedule",
                        self.schedule.worker.is_none() && time >= self.schedule.refresh_at,
                    )
                    .clicked()
                {
                    self.schedule.refresh_at = time + 30;
                    self.schedule.next_poll = 0;
                    for cached in self.schedule.cache.values_mut() {
                        cached.attempted = 0;
                    }
                    ui.ctx().request_repaint();
                }
                if !reminders.is_empty() {
                    let button = if managing {
                        "Back to week".into()
                    } else {
                        format!("Reminders ({})", reminders.len())
                    };
                    if chrome::quiet_button(ui, &button, false) {
                        self.schedule.reminders = !managing;
                    }
                }
            });
        });
        ui.add_space(12.);
        if managing {
            ui.weak("Nen checks for new releases while it’s open or in the system tray.");
            ui.add_space(10.);
            reminders.sort_by_cached_key(|id| self.lib.reminders[id].anime.title.to_lowercase());
            for id in reminders {
                let a = self.lib.reminders[&id].anime.clone();
                self.week_row(ui, &a, None, time);
            }
            return;
        }

        let shows = self.followed(true);
        let mut counts = [0; 7];
        let mut week = Vec::new();
        let mut stale = false;
        for (&id, &anime) in &shows {
            let cache = self.schedule.cache.get(&id);
            stale |= cache.is_some_and(|c| c.failed);
            let reminder = (!self.lib.private)
                .then(|| self.lib.reminders.get(&id))
                .flatten();
            for row in airings(anime, cache, reminder) {
                if let Some((day, clock)) = local(row.airing_at)
                    && (monday..monday + 7).contains(&day)
                {
                    counts[(day - monday) as usize] += 1;
                    week.push((day, row, clock));
                }
            }
        }
        let mut day = self
            .schedule
            .selected
            .filter(|d| (monday..monday + 7).contains(d))
            .unwrap_or(today);
        day_picker(ui, today, &mut day, &counts);
        let rows = {
            week.retain(|(d, ..)| *d == day);
            week.sort_by_key(|(_, r, _)| (r.airing_at, r.media_id, r.episode));
            week.into_iter()
                .map(|(_, r, c)| (shows[&r.media_id].clone(), r, c))
                .collect::<Vec<_>>()
        };
        let empty = shows.is_empty();
        self.schedule.selected = (day != today).then_some(day);
        ui.add_space(16.);
        if self.lib.private {
            ui.weak("Private mode uses saved air times and pauses reminders.");
        } else if crate::network::status().is_err() || stale {
            ui.weak("Could not refresh all air times. Showing saved times.");
        }
        if rows.is_empty() {
            if empty {
                ui.weak("Add a series to Watching or Planning to see its air times.");
            } else if self.schedule.worker.is_some() && self.schedule.cache.is_empty() {
                ui.weak("Checking air times");
            } else {
                ui.weak(format!("No episodes scheduled for {}.", label(day)));
            }
        } else {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for (a, slot, clock) in rows {
                    self.week_row(ui, &a, Some((slot, &clock)), time);
                }
            });
        }
    }
}
