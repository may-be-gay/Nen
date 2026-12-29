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

fn week_title(view: Span) -> String {
    let last = view.end - 1;
    let first_year = date(view.first * DAY).unwrap().wYear;
    let last_year = date(last * DAY).unwrap().wYear;
    if first_year == last_year {
        format!("{} – {}, {last_year}", label(view.first), label(last))
    } else {
        format!(
            "{}, {first_year} – {}, {last_year}",
            label(view.first),
            label(last)
        )
    }
}

fn period_for(day: u64, annual: bool, weekly: bool) -> Span {
    if weekly {
        let first = day - day % 7;
        Span {
            first,
            end: first + 7,
        }
    } else {
        period(day, annual)
    }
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

#[derive(Clone, Copy)]
enum ReleaseRow<'a> {
    Scheduled(&'a Slot),
    EnglishDub(u32),
    Reminder,
    CompleteSeason(&'a str),
    Announcement,
}

#[derive(Clone, Copy)]
struct WeekRow {
    inline: bool,
    first: bool,
    day: u64,
    today: u64,
    select: Option<(u64, u32, bool)>,
}

fn row_button(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    icon: &str,
    label: &str,
    active: bool,
) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hover = chrome::transition(
        ui.ctx(),
        id.with("action"),
        response.hovered() || response.has_focus(),
        0.12,
    );
    let palette = ui.visuals();
    let color = if active {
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
    let color = color.lerp_to_gamma(palette.text_color(), hover);
    if icon == "Bell" {
        chrome::bell_icon(p, rect.center(), color, active);
    } else {
        chrome::icon(ui, icon, rect.center(), color);
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

fn bell(ui: &mut Ui, rect: Rect, id: egui::Id, kind: Option<Kind>) -> Option<Option<Kind>> {
    let label = kind.map_or("Remind me", Kind::label);
    let response = row_button(ui, rect, id, "Bell", label, kind.is_some());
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
            if span.end - span.first == 7
                && reminder.is_some_and(|r| {
                    r.recent.values().any(|v| {
                        v.dub_at != 0 && local(v.dub_at).is_some_and(|(day, _)| span.contains(day))
                    })
                })
            {
                titles.insert(id, anime.clone());
            }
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

    fn release_row(
        &mut self,
        ui: &mut Ui,
        a: &Anime,
        row: ReleaseRow<'_>,
        time: u64,
        week: Option<WeekRow>,
    ) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.), Sense::hover());
        let slot = match row {
            ReleaseRow::Scheduled(s) => Some(s),
            _ => None,
        };
        let select = week.and_then(|w| w.select);
        let selected = select.is_some_and(|k| self.schedule.export.contains(&k));
        let enabled = select.is_none()
            && match row {
                ReleaseRow::Announcement | ReleaseRow::CompleteSeason(_) => !self.lib.private,
                _ => self.can_remind(a),
            };
        let id = ui.make_persistent_id((
            "airing",
            a.id,
            std::mem::discriminant(&row),
            slot.and_then(|s| s.airing).map(|r| r.episode),
        ));
        let mut content = rect;
        if enabled {
            content.max.x -= 48.;
        }
        let response = ui.interact(content, id, Sense::click());
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if !ui.is_rect_visible(rect) && !response.has_focus() {
            return;
        }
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
        if week.is_none() {
            painter.hline(rect.x_range(), rect.top(), palette.window_stroke);
        }
        painter.rect_filled(
            rect.shrink2(vec2(0., 2.)),
            4.,
            palette.widgets.hovered.bg_fill.gamma_multiply(if selected {
                0.65 + hover * 0.35
            } else {
                hover
            }),
        );
        let mut x = content.left() + 8.;
        let mut right = content.right() - 5.;
        let y = content.center().y;
        if let Some(week) = week.filter(|w| w.inline) {
            // Leave the date column empty on subsequent releases of the same day.
            if week.first {
                let day = week.day;
                let current = day == week.today;
                painter.text(
                    pos2(x, y - 10.),
                    Align2::LEFT_CENTER,
                    label(day),
                    chrome::bold(13.),
                    if current { palette.hyperlink_color } else { fg },
                );
                painter.text(
                    pos2(x, y + 10.),
                    Align2::LEFT_CENTER,
                    if current {
                        "Today"
                    } else {
                        DAYS[(day % 7) as usize]
                    },
                    FontId::proportional(11.5),
                    muted,
                );
            }
            x += if rect.width() < 535. { 62. } else { 77. };
        }
        let remind = (!self.lib.private)
            .then(|| self.lib.reminders.get(&a.id))
            .flatten();
        let kind = remind.map(|r| r.kind);
        let mut hidden = self.lib.private
            || (self.lib.spoiler_protection && a.airing_status == "NOT_YET_RELEASED");
        let detail = if let Some(Slot {
            airing: Some(air),
            clock,
            ..
        }) = slot
        {
            let future = air.airing_at > time;
            hidden |= self.lib.spoiler_protection && future;
            let when = match week
                .filter(|_| future)
                .map(|w| w.day.saturating_sub(w.today))
            {
                _ if !future => "Aired".to_owned(),
                Some(0) => "Today".to_owned(),
                Some(1) => "Tomorrow".to_owned(),
                Some(days @ 2..=14) => format!("In {days} days"),
                _ => "Airs".to_owned(),
            };
            painter.text(
                pos2(right, y - 10.),
                Align2::RIGHT_CENTER,
                clock,
                chrome::bold(13.),
                fg,
            );
            painter.text(
                pos2(right, y + 10.),
                Align2::RIGHT_CENTER,
                when,
                FontId::proportional(11.),
                muted,
            );
            right -= 62.;
            let status = match remind.and_then(|r| r.recent.get(&air.episode)) {
                Some(r) if !future && r.dub => " · English dub listed",
                Some(r) if !future && r.episode && kind == Some(Kind::Dub) => {
                    " · Waiting for English dub"
                }
                Some(r) if !future && r.episode => " · Release listed",
                _ => "",
            };
            let kind = if air.episode == 1 && a.related.iter().any(|(k, _)| k == "PREQUEL") {
                " · Season premiere"
            } else if air.episode == 1 {
                " · Premiere"
            } else if a.episode_total() == Some(air.episode) {
                " · Finale"
            } else {
                ""
            };
            let mut detail = format!("Episode {}{kind}{status}", air.episode);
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
            chrome::icon(ui, "Calendar", pos2(right - 16., y), muted);
            right -= 62.;
            if a.format == "MOVIE" {
                "Film release".to_owned()
            } else {
                "Premiere".to_owned()
            }
        } else if let ReleaseRow::EnglishDub(episode) = row {
            chrome::icon(ui, "Audio", pos2(right - 16., y), muted);
            right -= 62.;
            format!("Episode {episode} · English dub listed")
        } else if let ReleaseRow::CompleteSeason(language) = row {
            format!("{language} audio")
        } else if matches!(row, ReleaseRow::Announcement) {
            match a.airing_status.as_str() {
                "RELEASING" => "Airing now".to_owned(),
                "HIATUS" => "On hiatus".to_owned(),
                _ => match a.premiere {
                    Some([year, month, day]) if month > 0 && month <= 12 && day > 0 => {
                        format!("Premieres {} {day}, {year}", MONTHS[month as usize - 1])
                    }
                    _ if a.year > 0 => format!("{} · {}", discover::format_name(&a.format), a.year),
                    _ => "Release date pending".into(),
                },
            }
        } else if let Some(reminder) = remind {
            let next = reminder
                .recent
                .iter()
                .rev()
                .find(|(_, item)| item.dub || (item.episode && reminder.kind != Kind::Dub));
            if let Some((ep, item)) = next {
                let detail = if item.dub {
                    "English dub listed"
                } else {
                    "Release listed"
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
                chrome::icon(ui, "Player", cover.center(), muted);
            } else {
                self.poster(ui, a, cover, 1.);
            }
            x += 48.;
        }
        let top = Rect::from_min_max(pos2(x, y - 20.), pos2(right, y));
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
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{} · {detail}", a.title),
            )
        });
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            if let Some(key) = select {
                if !self.schedule.export.remove(&key) {
                    self.schedule.export.insert(key);
                }
                return;
            }
            self.select(a.clone());
            if let ReleaseRow::EnglishDub(episode) = row {
                self.from_shelf = false;
                self.jump_to_story(episode);
            } else if let Some(row) = slot
                .and_then(|s| s.airing)
                .filter(|row| row.airing_at <= time)
            {
                self.show_all_episodes = row.episode > 50;
                self.episode_data.scroll_to = Some(row.episode);
            }
        }
        if !enabled {
            return;
        }
        let button = Rect::from_center_size(pos2(rect.right() - 24., y), vec2(33., 33.));
        match row {
            ReleaseRow::Announcement => {
                if row_button(
                    ui,
                    button,
                    id.with("save"),
                    "Bookmark",
                    "Add to list",
                    false,
                )
                .clicked()
                {
                    self.save_to_list(a);
                }
            }
            ReleaseRow::CompleteSeason(_) => {
                if row_button(
                    ui,
                    button,
                    id.with("remove"),
                    "Mute bell",
                    "Remove reminder",
                    false,
                )
                .clicked()
                {
                    self.lib.availability.seasons.remove(&a.id);
                    self.dirty = true;
                }
            }
            _ => {
                if let Some(choice) = bell(ui, button, id.with("remind"), kind) {
                    self.set_reminder(a, choice);
                }
            }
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
                    self.release_row(
                        ui,
                        &data.titles[&slot.id],
                        ReleaseRow::Scheduled(slot),
                        time,
                        None,
                    );
                }
            });
        }
    }

    fn export_key(&self, ui: &Ui) -> egui::Id {
        ui.id().with(("calendar export", self.profiles.active))
    }

    fn calendar_header(&mut self, ui: &mut Ui, today: u64, reminders: usize, time: u64) {
        let annual = self.schedule.annual;
        let anchor = self.schedule.anchor.unwrap_or(today);
        let weekly = self.schedule.weekly;
        let view = period_for(anchor, annual, weekly);
        let export_key = self.export_key(ui);
        // This cache includes dated dub releases as well as scheduled airings.
        let can_export =
            weekly && !self.lib.private && self.calendar_days(view).titles.values().any(exportable);
        let exporting =
            can_export && ui.data(|d| d.get_temp::<u64>(export_key)) == Some(view.first);
        if !exporting {
            ui.data_mut(|d| d.remove::<u64>(export_key));
            self.schedule.export.clear();
        }
        let d = date(anchor * DAY).unwrap();
        let year = d.wYear;
        let title = if weekly {
            week_title(view)
        } else if annual {
            year.to_string()
        } else {
            format!("{} {year}", month_name(d.wMonth))
        };
        let width = ui.available_width();
        let (prev, next) = if weekly {
            ("Previous week", "Next week")
        } else if annual {
            ("Previous year", "Next year")
        } else {
            ("Previous month", "Next month")
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(7., 8.);
            let left = ui.cursor().left();
            let split = width < if weekly { 690. } else { 585. };
            if split {
                ui.label(RichText::new(&title).font(chrome::bold(if width < 435. {
                    15.
                } else {
                    16.
                })));
            } else {
                heading(ui, title);
            }
            let reserve = if split {
                width - 134.
            } else if weekly {
                238.
            } else {
                145.
            };
            ui.add_space((left + reserve - ui.cursor().left()).max(2.));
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
                self.schedule.weekly = weekly;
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
                if reminders > 0
                    && chrome::square_sized(
                        ui,
                        "Bell",
                        &format!("Reminders ({reminders})"),
                        true,
                        31.,
                    )
                    .clicked()
                {
                    self.schedule.reminders = true;
                    self.schedule.export.clear();
                    ui.data_mut(|d| d.remove::<u64>(export_key));
                }
                if weekly && !self.lib.private {
                    let label = if exporting {
                        "Cancel export"
                    } else {
                        "Export dates"
                    };
                    if chrome::square_sized(
                        ui,
                        if exporting { "Close" } else { "Download" },
                        label,
                        can_export,
                        31.,
                    )
                    .clicked()
                    {
                        self.schedule.export.clear();
                        if exporting {
                            ui.data_mut(|d| d.remove::<u64>(export_key));
                        } else {
                            ui.data_mut(|d| d.insert_temp(export_key, view.first));
                        }
                    }
                }
                let mut periods = |ui: &mut Ui| {
                    for name in ["Week", "Month", "Year"] {
                        if library_tools::filter(
                            ui,
                            name,
                            None,
                            if weekly {
                                name == "Week"
                            } else if annual {
                                name == "Year"
                            } else {
                                name == "Month"
                            },
                        )
                        .clicked()
                        {
                            self.schedule.annual = name == "Year";
                            self.schedule.weekly = name == "Week";
                            self.schedule.export.clear();
                        }
                    }
                };
                if split {
                    ui.with_layout(
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                        periods,
                    );
                } else {
                    ui.allocate_ui_with_layout(
                        vec2(188., 31.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        &mut periods,
                    );
                }
            };
            if split {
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
        let seasons = self
            .lib
            .availability
            .seasons
            .iter()
            .filter(|(_, (a, _))| !self.lib.private && !a.adult)
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();
        self.schedule.reminders &= !reminders.is_empty() || !seasons.is_empty();
        if self.schedule.reminders {
            ui.horizontal_wrapped(|ui| {
                heading(ui, "Reminders");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chrome::quiet_button(ui, "Back to calendar", false) {
                        self.schedule.reminders = false;
                    }
                });
            });
            ui.add_space(12.);
            ui.spacing_mut().item_spacing.y = 0.;
            if !seasons.is_empty() {
                panels::heading(ui, "Complete seasons");
                ui.add_space(8.);
                for id in seasons {
                    let (a, language) = self.lib.availability.seasons[&id].clone();
                    self.release_row(ui, &a, ReleaseRow::CompleteSeason(&language), time, None);
                }
                ui.add_space(14.);
            }
            if !reminders.is_empty() {
                panels::heading(ui, "Episode reminders");
                ui.add_space(8.);
                reminders
                    .sort_by_cached_key(|id| self.lib.reminders[id].anime.title.to_lowercase());
                for id in reminders {
                    let a = self.lib.reminders[&id].anime.clone();
                    self.release_row(ui, &a, ReleaseRow::Reminder, time, None);
                }
            }
            return;
        }
        let header = ui.next_widget_position();
        let previous_day = self.schedule.selected;
        self.calendar_header(ui, today, reminders.len() + seasons.len(), time);
        let anchor = self.schedule.anchor.unwrap_or(today);
        let span = period_for(anchor, self.schedule.annual, self.schedule.weekly);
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
        let exporting = self.schedule.weekly
            && !self.lib.private
            && ui.data(|d| d.get_temp::<u64>(self.export_key(ui))) == Some(span.first);
        if !self.lib.private && !exporting {
            self.upcoming_seasons(ui, time);
        }
        if self.schedule.weekly {
            self.week_list(ui, &data, today, time, exporting);
            return;
        }
        if self.schedule.annual {
            if data.empty {
                ui.weak("Add a series to Continue watching or Watch Later.");
            }
            let year = date(anchor * DAY).unwrap().wYear;
            if let Some((day, shown)) = grid::year_view(self, ui, year, today, &data) {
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

// Timed releases use UTC. A calendar app can then apply its own time zone
// and daylight saving rules. A premiere with no time stays an all-day date.
fn stamp(t: u64, timed: bool) -> Option<String> {
    let d = date(t)?;
    let mut s = format!("{:04}{:02}{:02}", d.wYear, d.wMonth, d.wDay);
    if timed {
        s.push_str(&format!("T{:02}{:02}{:02}Z", d.wHour, d.wMinute, d.wSecond));
    }
    Some(s)
}
fn calendar_line(out: &mut String, value: &str) {
    let mut len = 0;
    for c in value.chars() {
        if len + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += c.len_utf8();
    }
    out.push_str("\r\n");
}

struct DateEntry<'a> {
    anime: &'a Anime,
    day: u64,
    episode: u32,
    time: Option<u64>,
    dub: bool,
}
fn exportable(anime: &Anime) -> bool {
    anime.id != 0 && !anime.adult
}
impl DateEntry<'_> {
    fn key(&self) -> (u64, u32, bool) {
        (self.anime.id, self.episode, self.dub)
    }
}
fn export_dates(events: &[DateEntry<'_>], time: u64) -> Option<String> {
    let mut doc =
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Nen//Release calendar//EN\r\n".to_owned();
    let created = stamp(time.checked_add(EPOCH)?, true)?;
    let mut seen = HashSet::new();
    for item in events {
        if !exportable(item.anime) || !seen.insert(item.key()) {
            continue;
        }
        let kind = if item.dub { "dub" } else { "air" };
        let title = item
            .anime
            .title
            .replace('\\', "\\\\")
            .replace(',', "\\,")
            .replace(';', "\\;")
            .replace(['\r', '\n'], " ");
        let mut summary = if item.anime.format == "MOVIE" {
            title
        } else {
            format!("{title} · Episode {}", item.episode)
        };
        if item.dub {
            summary.push_str(" · English dub listed");
        }
        let start = if let Some(t) = item.time {
            format!("DTSTART:{}", stamp(t.checked_add(EPOCH)?, true)?)
        } else {
            format!(
                "DTSTART;VALUE=DATE:{}",
                stamp(item.day.checked_mul(DAY)?, false)?
            )
        };
        doc.push_str("BEGIN:VEVENT\r\n");
        calendar_line(
            &mut doc,
            &format!(
                "UID:nen-{}-{}-{kind}@nen.crygup.com",
                item.anime.id, item.episode
            ),
        );
        calendar_line(&mut doc, &format!("DTSTAMP:{created}"));
        calendar_line(&mut doc, &start);
        calendar_line(&mut doc, &format!("SUMMARY:{summary}"));
        doc.push_str("TRANSP:TRANSPARENT\r\nEND:VEVENT\r\n");
    }
    doc.push_str("END:VCALENDAR\r\n");
    (!seen.is_empty()).then_some(doc)
}

impl App {
    fn upcoming_seasons(&mut self, ui: &mut Ui, time: u64) {
        let unseen = self
            .lib
            .interests
            .announcements
            .iter()
            .filter(|(_, a)| {
                !a.adult
                    && !self
                        .lib
                        .entries
                        .get(&a.id)
                        .is_some_and(|e| !e.status.is_empty())
                    && !matches!(a.airing_status.as_str(), "FINISHED" | "CANCELLED")
            })
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();
        if unseen.is_empty() {
            return;
        }
        let id = ui.id().with(("show new seasons", self.profiles.active));
        let columns = ((ui.available_width() / 365.) as usize)
            .clamp(1, 3)
            .min(unseen.len());
        let mut all = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            panels::heading(ui, "New seasons");
            if unseen.len() > columns {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chrome::disclosure(
                        ui,
                        &format!("Show all ({})", unseen.len()),
                        "Show less",
                        all,
                    ) {
                        all = !all;
                        ui.data_mut(|d| d.insert_temp(id, all));
                    }
                });
            }
        });
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(20., 0.);
            let count = if all { unseen.len() } else { columns };
            for row in unseen[..count].chunks(columns) {
                ui.columns(columns, |cols| {
                    for (col, id) in cols.iter_mut().zip(row) {
                        let title = self.lib.interests.announcements[id].clone();
                        self.release_row(col, &title, ReleaseRow::Announcement, time, None);
                    }
                });
            }
        });
        ui.add_space(12.);
    }

    fn week_list(
        &mut self,
        ui: &mut Ui,
        data: &CalendarData,
        today: u64,
        time: u64,
        exporting: bool,
    ) {
        let mut events = Vec::new();
        for (&day, slots) in &data.days {
            for s in slots {
                events.push(DateEntry {
                    anime: &data.titles[&s.id],
                    day,
                    episode: s.airing.map_or(1, |a| a.episode),
                    time: s.airing.map(|a| a.airing_at),
                    dub: false,
                });
            }
        }
        if !self.lib.private {
            for r in self
                .lib
                .reminders
                .values()
                .filter(|r| public(&self.lib, &r.anime))
            {
                for (&episode, item) in &r.recent {
                    if item.dub_at != 0
                        && let Some((day, _)) = local(item.dub_at)
                        && data.span.contains(day)
                        && let Some(anime) = data.titles.get(&r.anime.id)
                    {
                        events.push(DateEntry {
                            anime,
                            day,
                            episode,
                            time: None,
                            dub: true,
                        });
                    }
                }
            }
        }
        if exporting {
            events.retain(|e| exportable(e.anime));
        }
        if events.is_empty() {
            ui.weak("No releases this week.");
            return;
        }
        events.sort_by_key(|e| (e.day, e.time.unwrap_or(u64::MAX), e.anime.id, e.episode));
        if exporting {
            let eligible = events.iter().map(DateEntry::key).collect::<HashSet<_>>();
            self.schedule.export.retain(|k| eligible.contains(k));
            let export_key = self.export_key(ui);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                ui.set_row_height(32.);
                let all = self.schedule.export.len() == eligible.len();
                if chrome::quiet_button(
                    ui,
                    if all { "Clear selection" } else { "Select all" },
                    false,
                ) {
                    if all {
                        self.schedule.export.clear();
                    } else {
                        self.schedule.export = eligible;
                    }
                }
                let count = self.schedule.export.len();
                panels::caption(ui, format!("{count} selected"));
                if ui.available_size_before_wrap().x < 120. {
                    ui.end_row();
                }
                let save = ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(count > 0, |ui| {
                            panels::action(ui, "Download", "Export", true)
                                .on_hover_text("Save selected dates as a calendar file (.ics).")
                                .clicked()
                        })
                        .inner
                    })
                    .inner;
                if !save {
                    return;
                }
                let chosen = events
                    .iter()
                    .filter(|e| self.schedule.export.contains(&e.key()))
                    .map(|e| DateEntry { ..*e })
                    .collect::<Vec<_>>();
                if let Some(text) = export_dates(&chosen, time)
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("Calendar", &["ics"])
                        .set_file_name("Nen.ics")
                        .save_file()
                {
                    self.notice = match std::fs::write(path, text) {
                        Ok(()) => {
                            ui.data_mut(|d| d.remove::<u64>(export_key));
                            self.schedule.export.clear();
                            "Calendar saved."
                        }
                        Err(_) => "Could not save the calendar.",
                    }
                    .into();
                }
            });
            ui.add_space(6.);
        }
        let wide = ui.available_width() >= 380.;
        let mut at = 0;
        ui.spacing_mut().item_spacing.y = 0.;
        for e in events {
            let first = at != e.day;
            at = e.day;
            if first && !wide {
                ui.add_space(10.);
                let name = if at == today {
                    "Today"
                } else {
                    DAYS[(at % 7) as usize]
                };
                panels::heading(ui, format!("{name}, {}", label(at)));
                ui.add_space(6.);
            }
            let row = if e.dub {
                ReleaseRow::EnglishDub(e.episode)
            } else {
                let Some(slot) = data.days[&at]
                    .iter()
                    .find(|s| s.id == e.anime.id && s.airing.map_or(1, |a| a.episode) == e.episode)
                else {
                    continue;
                };
                ReleaseRow::Scheduled(slot)
            };
            ui.push_id(e.key(), |ui| {
                let top = ui.cursor().top();
                let left = ui.cursor().left();
                let right = left + ui.available_width();
                ui.painter()
                    .hline(left..=right, top, ui.visuals().window_stroke);
                ui.horizontal(|ui| {
                    ui.set_height(70.);
                    if exporting {
                        let mut enabled = self.schedule.export.contains(&e.key());
                        let label =
                            format!("Include {} episode {} in export", e.anime.title, e.episode);
                        let checkbox = ui.checkbox(&mut enabled, "").on_hover_text(&label);
                        checkbox.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                true,
                                enabled,
                                &label,
                            )
                        });
                        if checkbox.gained_focus() {
                            checkbox.scroll_to_me(None);
                        }
                        if checkbox.changed() {
                            if enabled {
                                self.schedule.export.insert(e.key());
                            } else {
                                self.schedule.export.remove(&e.key());
                            }
                        }
                    }
                    let week = WeekRow {
                        inline: wide,
                        first,
                        day: at,
                        today,
                        select: exporting.then(|| e.key()),
                    };
                    self.release_row(ui, e.anime, row, time, Some(week));
                });
            });
        }
    }
}
