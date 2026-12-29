use super::*;

#[path = "grid.rs"]
mod grid;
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
pub(super) const EPOCH: u64 = 11_644_473_600;

fn date(seconds: u64) -> Option<SYSTEMTIME> {
    let ticks = seconds.checked_mul(TICKS)?;
    let stamp = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    (unsafe { FileTimeToSystemTime(&stamp, &mut utc) } != 0).then_some(utc)
}

pub(super) fn local(seconds: u64) -> Option<(u64, String)> {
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

pub(in crate::app) fn year_of(ms: u64) -> Option<u32> {
    if ms == 0 {
        return None;
    }
    let (day, _) = local(ms / 1000)?;
    Some(date(day * DAY)?.wYear as u32)
}
fn label(day: u64) -> String {
    let Some(d) = date(day * DAY) else {
        return String::new();
    };
    format!("{} {}", MONTHS[d.wMonth as usize - 1], d.wDay)
}

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

pub(super) fn civil_day(year: u16, month: u16, day: u16) -> Option<u64> {
    let wall = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        ..Default::default()
    };
    let mut stamp = FILETIME::default();
    if unsafe { SystemTimeToFileTime(&wall, &mut stamp) } == 0 {
        return None;
    }
    Some(((u64::from(stamp.dwHighDateTime) << 32) | u64::from(stamp.dwLowDateTime)) / TICKS / DAY)
}

fn period(day: u64, annual: bool) -> Span {
    // Navigation only passes days in the range of AniList's Unix timestamps.
    let wall = date(day * DAY).unwrap();
    let (y, m) = (wall.wYear, if annual { 1 } else { wall.wMonth });
    let (next_y, next_m) = if annual || m == 12 {
        (y + 1, 1)
    } else {
        (y, m + 1)
    };
    Span {
        first: civil_day(y, m, 1).unwrap(),
        end: civil_day(next_y, next_m, 1).unwrap(),
    }
}

struct Slot {
    id: u64,
    airing: Option<Airing>,
    clock: String,
}

type Days = BTreeMap<u64, Vec<Slot>>;

// A view only changes on navigation, catalog edits, or a schedule response.
// Hover animations can reuse the local dates and poster metadata.
pub(super) struct CalendarData {
    span: Span,
    days: Days,
    titles: BTreeMap<u64, Anime>,
    stale: bool,
    empty: bool,
}

fn month_name(month: u16) -> &'static str {
    MONTH_NAMES[month as usize - 1]
}

fn heading(ui: &mut Ui, s: impl Into<String>) {
    ui.label(RichText::new(s).font(chrome::bold(18.)));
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

impl App {
    fn calendar_days(&mut self, span: Span) -> Arc<CalendarData> {
        if let Some(display) = &self.schedule.display
            && display.span == span
        {
            return display.clone();
        }
        let mut days = Days::new();
        let mut titles = BTreeMap::new();
        let mut stale = false;
        let shows = self.followed(true);
        let empty = shows.is_empty();
        for (&id, &anime) in &shows {
            let page = self.schedule.for_span(span, id);
            stale |= page.is_some_and(|c| c.failed);
            let cache = page
                .filter(|c| !c.rows.is_empty() || !c.failed)
                .or_else(|| self.schedule.cache.get(&id));
            let reminder = (!self.lib.private)
                .then(|| self.lib.reminders.get(&id))
                .flatten();
            let mut rows = airings(anime, cache, reminder);
            // When switching from month to year, keep the dates already shown
            // until the response for the whole year arrives.
            if page.is_none_or(|p| p.failed) && span.end - span.first > 31 {
                let mut seen: HashSet<_> = rows.iter().map(|r| r.episode).collect();
                for (month, cache) in &self.schedule.pages {
                    if span.contains(month.first)
                        && month.end <= span.end
                        && let Some(c) = cache.get(&id)
                    {
                        rows.extend(c.rows.iter().copied().filter(|r| seen.insert(r.episode)));
                    }
                }
            }
            // A premiere may have a known date but no time, particularly for a
            // film. Never infer a time or use a date-only entry for a reminder.
            if let Some([y, m, d]) = anime.premiere
                && let Some(day) = civil_day(y, m, d)
                && span.contains(day)
                && !rows.iter().any(|r| r.episode == 1)
            {
                days.entry(day).or_default().push(Slot {
                    id,
                    airing: None,
                    clock: String::new(),
                });
            }
            for row in rows {
                if let Some((day, clock)) = local(row.airing_at)
                    && span.contains(day)
                {
                    days.entry(day).or_default().push(Slot {
                        id,
                        airing: Some(row),
                        clock,
                    });
                }
            }
        }
        for slots in days.values_mut() {
            slots.sort_by_key(|s| {
                (
                    s.airing.map(|a| a.airing_at),
                    s.id,
                    s.airing.map(|a| a.episode),
                )
            });
            for s in slots.iter() {
                titles.entry(s.id).or_insert_with(|| shows[&s.id].clone());
            }
        }
        let display = Arc::new(CalendarData {
            span,
            days,
            titles,
            stale,
            empty,
        });
        self.schedule.display = Some(display.clone());
        display
    }

    fn release_row(&mut self, ui: &mut Ui, a: &Anime, slot: Option<&Slot>, time: u64) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let enabled = self.can_remind(a);
        let id = ui.make_persistent_id((
            "airing",
            a.id,
            slot.map(|s| s.airing.map(|row| row.episode)),
        ));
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
        let detail = if let Some(Slot {
            airing: Some(air),
            clock,
            ..
        }) = slot
        {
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
        } else if slot.is_some() {
            hidden |= self.lib.spoiler_protection && a.airing_status == "NOT_YET_RELEASED";
            chrome::icon(ui, "Calendar", pos2(x + 16., y), muted);
            x += 60.;
            if a.format == "MOVIE" {
                "Film release".to_owned()
            } else {
                "Premiere".to_owned()
            }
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
        let top = Rect::from_min_max(pos2(x, y - 20.), pos2(content.right() - 5., y));
        let short = chrome::text_line(ui, top, &a.title, chrome::bold(13.), fg);
        let clipped = chrome::text_line(
            ui,
            top.translate(vec2(0., 20.)),
            &detail,
            FontId::proportional(11.5),
            muted,
        );
        let response = if short || clipped {
            response.on_hover_text(format!("{}\n{detail}", a.title))
        } else {
            response
        };
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &a.title));
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.select(a.clone());
            if let Some(row) = slot
                .and_then(|s| s.airing)
                .filter(|row| row.airing_at <= time)
            {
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

    fn agenda(&mut self, ui: &mut Ui, data: &CalendarData, time: u64, today: u64) {
        let span = data.span;
        let days = &data.days;
        let selected = self.schedule.selected.filter(|day| span.contains(*day));
        let any_future = days.range(today..).next().is_some();
        let title = match selected {
            Some(day) => format!("{}, {}", DAYS[(day % 7) as usize], label(day)),
            None if span.contains(today) && any_future => "Coming up".to_string(),
            None if span.contains(today) && !days.is_empty() => "Recently aired".to_string(),
            None => "Releases".to_string(),
        };
        ui.horizontal(|ui| {
            ui.set_min_height(29.);
            ui.label(RichText::new(title).font(chrome::bold(16.)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if selected.is_some() {
                    if chrome::quiet_button(ui, "All dates", false) {
                        self.schedule.selected = None;
                    }
                } else {
                    ui.label(RichText::new("Local time").weak().size(11.5))
                        .on_hover_text("Air times can differ from release times.");
                }
            });
        });
        ui.add_space(5.);
        let mut dates: Vec<_> = days
            .keys()
            .copied()
            .filter(|d| selected.is_none_or(|s| s == *d))
            .collect();
        if span.contains(today) {
            dates.sort_by_key(|&d| (d < today, d.abs_diff(today)));
        }
        if dates.is_empty() {
            let hint = if data.empty {
                "Add a series to Continue watching or Watch Later."
            } else if self.schedule.worker.is_some() && days.is_empty() {
                "Checking release dates"
            } else if selected.is_some() {
                "No releases scheduled for this day."
            } else {
                "No known releases this month."
            };
            ui.label(RichText::new(hint).size(12.).weak());
            return;
        }
        let mut earlier = false;
        for day in dates {
            if selected.is_none() {
                if day < today && !earlier && any_future {
                    ui.add_space(14.);
                    ui.label(RichText::new("Earlier this month").font(chrome::bold(15.)));
                    earlier = true;
                }
                let date = if day == today {
                    "Today".into()
                } else {
                    format!("{}, {}", DAYS[(day % 7) as usize], label(day))
                };
                ui.add_space(6.);
                ui.label(
                    RichText::new(date)
                        .color(ui.visuals().hyperlink_color)
                        .font(chrome::bold(12.)),
                );
                ui.add_space(3.);
            }
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for slot in &days[&day] {
                    self.release_row(ui, &data.titles[&slot.id], Some(slot), time);
                }
            });
        }
    }

    fn calendar_header(&mut self, ui: &mut Ui, today: u64, reminders: usize, time: u64) {
        let annual = self.schedule.annual;
        let anchor = self.schedule.anchor.unwrap_or(today);
        let view = period(anchor, annual);
        let d = date(anchor * DAY).unwrap();
        let year = d.wYear;
        let title = if annual {
            year.to_string()
        } else {
            format!("{} {year}", month_name(d.wMonth))
        };
        let width = ui.available_width();
        let (prev, next) = if annual {
            ("Previous year", "Next year")
        } else {
            ("Previous month", "Next month")
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(7., 8.);
            let left = ui.cursor().left();
            heading(ui, title);
            // Keep the arrow targets fixed when a shorter month name appears.
            let reserve = if !annual && width >= 385. { 145. } else { 0. };
            ui.add_space((left + reserve - ui.cursor().left()).max(4.));
            if chrome::square_sized(
                ui,
                "Previous",
                prev,
                year > 1970 || (!annual && d.wMonth > 1),
                30.,
            )
            .clicked()
            {
                self.schedule.anchor = Some(view.first - 1);
                self.schedule.selected = None;
            }
            if chrome::square_sized(
                ui,
                "Next",
                next,
                year < 2037 || (!annual && d.wMonth < 12),
                30.,
            )
            .clicked()
            {
                self.schedule.anchor = Some(view.end);
                self.schedule.selected = None;
            }
            ui.add_space(6.);
            if chrome::quiet_button(ui, "Today", false) {
                self.schedule.today();
                self.schedule.selected = Some(today);
            }
            let actions = |ui: &mut Ui| {
                if self
                    .schedule
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.browse == Some(view))
                {
                    let (r, response) = ui.allocate_exact_size(vec2(31., 31.), Sense::hover());
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        dialogs::loading_marker(ui.ctx()),
                        chrome::bold(14.),
                        ui.visuals().weak_text_color(),
                    );
                    response.on_hover_text("Checking release dates");
                } else if !self.lib.private
                    && chrome::square_sized(
                        ui,
                        "Refresh",
                        "Refresh calendar",
                        self.schedule.worker.is_none() && time >= self.schedule.refresh_at,
                        31.,
                    )
                    .clicked()
                {
                    self.schedule.refresh_at = time + 30;
                    self.schedule.next_poll = 0;
                    for (s, page) in &mut self.schedule.pages {
                        if s.first <= view.first && s.end >= view.end {
                            for cached in page.values_mut() {
                                cached.attempted = 0;
                            }
                        }
                    }
                    ui.ctx().request_repaint();
                }
                for (is_year, name) in [(true, "Year"), (false, "Month")] {
                    if library_tools::filter(ui, name, None, annual == is_year).clicked() {
                        self.schedule.annual = is_year;
                    }
                }
                if reminders > 0
                    && chrome::quiet_button(ui, &format!("Reminders ({reminders})"), false)
                {
                    self.schedule.reminders = true;
                }
            };
            let need = if reminders > 0 { 325. } else { 198. };
            if ui.available_size_before_wrap().x < need {
                ui.end_row();
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_size_before_wrap().x.min(width), 33.),
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                actions,
            );
        });
        ui.add_space(14.);
    }

    pub(in crate::app) fn release_calendar(&mut self, ui: &mut Ui) {
        let time = now();
        let Some((today, _)) = local(time) else {
            ui.weak("Local time is unavailable.");
            return;
        };
        let mut reminders: Vec<_> = self
            .lib
            .reminders
            .values()
            .filter(|r| !self.lib.private && public(&self.lib, &r.anime))
            .map(|r| r.anime.id)
            .collect();
        self.schedule.reminders &= !reminders.is_empty();
        if self.schedule.reminders {
            ui.horizontal_wrapped(|ui| {
                heading(ui, "Reminders");
                if chrome::quiet_button(ui, "Back to calendar", false) {
                    self.schedule.reminders = false;
                }
            });
            ui.add_space(12.);
            reminders.sort_by_cached_key(|id| self.lib.reminders[id].anime.title.to_lowercase());
            for id in reminders {
                let a = self.lib.reminders[&id].anime.clone();
                self.release_row(ui, &a, None, time);
            }
            return;
        }
        let header = ui.next_widget_position();
        let previous_day = self.schedule.selected;
        self.calendar_header(ui, today, reminders.len(), time);
        let anchor = self.schedule.anchor.unwrap_or(today);
        let span = period(anchor, self.schedule.annual);
        let frame = ui.ctx().cumulative_frame_nr();
        let changed = self.schedule.visible_span != Some(span);
        if changed || self.schedule.last_frame.is_none_or(|n| frame > n + 1) {
            self.schedule.next_poll = 0;
            ui.ctx().request_repaint();
        }
        self.schedule.last_frame = Some(frame);
        self.schedule.visible_span = Some(span);
        self.schedule.visible = true;
        let data = self.calendar_days(span);
        if self.lib.private {
            ui.weak("Private mode · Saved dates only");
        } else if crate::network::status().is_err() || data.stale {
            ui.weak("Some release dates could not be refreshed.");
        }
        if self.schedule.annual {
            if data.empty {
                ui.weak("Add a series to Continue watching or Watch Later.");
            }
            let year = date(anchor * DAY).unwrap().wYear;
            if let Some((day, shown)) = grid::year_view(ui, year, today, &data) {
                self.schedule.anchor = Some(day);
                self.schedule.selected = shown.then_some(day);
                self.schedule.annual = false;
                ui.ctx().request_repaint();
            }
            return;
        }
        let width = ui.available_width();
        if width >= 790. {
            let gap = 32.;
            let left = (width * 0.56).floor().min(width - gap - 345.);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let grid = ui.vertical(|ui| {
                    ui.set_width(left);
                    self.month_grid(ui, &data, today);
                });
                ui.vertical(|ui| {
                    ui.set_width(width - left - gap);
                    ui.spacing_mut().item_spacing.x = 8.;
                    chrome::vertical_scroll()
                        .id_salt(("releases", span.first, self.schedule.selected))
                        .auto_shrink([false, true])
                        .max_height(grid.response.rect.height())
                        .show(ui, |ui| {
                            ui.set_width((ui.available_width() - 10.).max(1.));
                            self.agenda(ui, &data, time, today);
                        });
                });
            });
        } else {
            self.month_grid(ui, &data, today);
            ui.add_space(18.);
            let top = ui.next_widget_position();
            self.agenda(ui, &data, time, today);
            // In the stacked layout a selection may be below the fold.
            // Only move for a new selection, never while browsing the results.
            if let Some(day) = self.schedule.selected {
                if span.contains(day) && (previous_day != Some(day) || changed) {
                    let visible = (ui.cursor().top() - top.y).clamp(1., 190.);
                    ui.scroll_to_rect(Rect::from_min_size(top, vec2(width, visible)), None);
                }
            } else if previous_day.is_some() {
                ui.scroll_to_rect(Rect::from_min_size(header, vec2(width, 34.)), None);
            }
        }
    }
}
