//! Profile-local views for Lists. Smart lists never edit the user's watch status.
use super::*;
#[path = "watch_statistics.rs"]
mod watch_statistics;
use crate::library::{Entry, PersonalNote};
use egui::{Align2, FontId, RichText, Sense, vec2};

// The number shown beside an edit can change with a catalog update.
// Only its release ID belongs in the saved key. Keep the old TV keys intact.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum NoteScope {
    Original(u32),
    Edited(Option<usize>),
}

impl NoteScope {
    fn parse(key: &str) -> Option<(u64, Self)> {
        let (id, part) = key.split_once(':')?;
        let id = id.parse().ok()?;
        let scope = if let Some(release) = part.strip_prefix("edit:") {
            // Keep notes readable if a release leaves the catalog.
            Self::Edited(
                edits::catalog(id)
                    .iter()
                    .position(|edit| edit.id == release),
            )
        } else {
            Self::Original(part.parse().ok()?)
        };
        Some((id, scope))
    }

    pub(super) fn label(self, id: u64) -> Option<String> {
        match self {
            Self::Original(0) => None,
            Self::Original(n) => Some(format!("Episode {n}")),
            Self::Edited(index) => {
                let name = edits::name(id).unwrap_or("Edited episode");
                Some(match index.and_then(|i| edits::catalog(id).get(i)) {
                    Some(edit) => format!("{name} · {}", edit.label(false)),
                    None => name.to_owned(),
                })
            }
        }
    }

    fn hidden(self, app: &App, id: u64) -> bool {
        match self {
            Self::Original(0) => false,
            Self::Original(n) => app.hide_episode(id, n),
            Self::Edited(index) => app.hide_edit(id, index.and_then(|i| edits::catalog(id).get(i))),
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Lists,
    Queue,
    Calendar,
    Smart,
    Stats,
    Notes,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Smart {
    #[default]
    NearlyDone,
    Waiting,
    Stalled,
    Finished,
}

const SMART: [(Smart, &str, &str); 4] = [
    (
        Smart::NearlyDone,
        "Almost finished",
        "Up to three episodes left in a finished series.",
    ),
    (
        Smart::Waiting,
        "Caught up",
        "Caught up with a series that is still airing.",
    ),
    (
        Smart::Stalled,
        "Not watched lately",
        "Unfinished titles you last watched at least 30 days ago.",
    ),
    (
        Smart::Finished,
        "Ready to watch",
        "Titles in Watch Later that have finished airing.",
    ),
];

#[derive(Default)]
pub(super) struct State {
    tab: Tab,
    smart: Smart,
    year: Option<u32>,
    report: Option<watch_statistics::Report>,
    summary: Option<watch_statistics::Stats>,
    // Player start time separates consecutive videos from the same title.
    sample: Option<(Instant, Instant)>,
    smart_minute: u64,
    sequel_titles: HashMap<u64, bool>,
}

pub(super) fn filter(
    ui: &mut Ui,
    label: &str,
    count: Option<usize>,
    active: bool,
) -> egui::Response {
    let fg = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let text = ui
        .painter()
        .layout_no_wrap(label.to_string(), chrome::bold(12.), fg);
    let n = count.map(|n| {
        ui.painter()
            .layout_no_wrap(n.to_string(), FontId::proportional(11.5), weak)
    });
    let width = text.size().x + 24. + n.as_ref().map_or(0., |n| n.size().x + 9.);
    let (r, response) = ui.allocate_exact_size(vec2(width, 32.), Sense::click());
    let t = chrome::transition(
        ui.ctx(),
        response.id.with("filter"),
        active || response.hovered() || response.has_focus(),
        0.12,
    );
    let fill = ui.visuals().widgets.hovered.bg_fill;
    ui.painter().rect_filled(r, 5., fill.gamma_multiply(t));
    ui.painter().galley_with_override_text_color(
        r.left_center() + vec2(12., -text.size().y * 0.5),
        text,
        weak.lerp_to_gamma(fg, t),
    );
    if let Some(n) = n {
        ui.painter().galley(
            r.right_center() - vec2(12. + n.size().x, n.size().y * 0.5),
            n,
            weak,
        );
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn section(ui: &mut Ui, label: &str, count: usize) {
    ui.horizontal(|ui| {
        ui.set_min_height(34.);
        ui.label(RichText::new(label).font(chrome::bold(18.)));
        ui.label(RichText::new(count.to_string()).weak().size(13.));
    });
}

pub(super) fn empty(ui: &mut Ui, icon: &str, title: &str, hint: &str) {
    ui.add_space(40.);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(42., 42.), Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 21., ui.visuals().widgets.hovered.bg_fill);
        chrome::icon(ui, icon, r.center(), ui.visuals().hyperlink_color);
        ui.add_space(7.);
        ui.label(RichText::new(title).font(chrome::bold(16.)));
        ui.label(RichText::new(hint).weak().size(12.5));
    });
}

fn watched(e: &Entry) -> u64 {
    let limit = e.anime.episode_total().unwrap_or(u32::MAX);
    u64::from(e.progress.min(limit))
        + e.watched
            .iter()
            .filter(|&&n| n > e.progress && n <= limit)
            .count() as u64
}

fn started(e: &Entry) -> bool {
    e.progress > 0 || !e.watched.is_empty() || e.positions.values().any(|&p| p > 0.)
}

fn matches_list(kind: Smart, entry: &Entry, anime: &Anime, time: u64) -> bool {
    if kind == Smart::Finished {
        return entry.status == "PLANNING" && anime.airing_status == "FINISHED" && !started(entry);
    }
    if !matches!(entry.status.as_str(), "CURRENT" | "REPEATING" | "PAUSED") || !started(entry) {
        return false;
    }
    let aired = if anime.next_episode > 0 {
        anime.next_episode - u32::from(anime.next_airing == 0 || anime.next_airing > time)
    } else {
        anime
            .last_airing
            .filter(|&(_, at)| at <= time)
            .map_or(0, |(n, _)| n)
    };
    let caught_up = anime.airing_status == "RELEASING" && aired > 0 && entry.progress >= aired;
    let finished = anime.airing_status == "FINISHED" && anime.episodes > 0;
    let left = u64::from(anime.episodes).saturating_sub(watched(entry));
    match kind {
        Smart::NearlyDone => finished && (1..=3).contains(&left) && watched(entry) > 0,
        Smart::Waiting => caught_up,
        Smart::Stalled => {
            let last = entry
                .episode_updated
                .values()
                .max()
                .map_or(entry.updated, |ms| ms / 1000);
            !caught_up
                && !(finished && left == 0)
                && last > 0
                && time.saturating_sub(last) >= 30 * 86400
        }
        Smart::Finished => false,
    }
}

impl App {
    pub(super) fn hide_episode(&self, id: u64, episode: u32) -> bool {
        self.lib.spoiler_protection
            && !self
                .lib
                .entries
                .get(&id)
                .is_some_and(|e| e.is_watched(episode))
    }

    fn hide_poster(&mut self, anime: &Anime) -> bool {
        if !self.lib.spoiler_protection {
            return false;
        }
        let record = self.lib.entries.get(&anime.id);
        if record
            .is_some_and(|e| e.status == "COMPLETED" || !e.history.is_empty() || watched(e) > 0)
        {
            return false;
        }
        // Detail pages include relation metadata. Search suggestions and
        // older imported records can have only the title.
        let sequel = |a: &Anime| a.related.iter().any(|(kind, _)| kind == "PREQUEL");
        if sequel(anime)
            || record.is_some_and(|e| sequel(&e.anime))
            || self.selected.as_ref().is_some_and(|selected| {
                selected
                    .related
                    .iter()
                    .any(|(kind, a)| kind == "SEQUEL" && a.id == anime.id)
            })
        {
            return true;
        }
        if anime.title.is_empty() {
            return false;
        }
        *self
            .library_tools
            .sequel_titles
            .entry(anime.id)
            .or_insert_with(|| catalog::sources::sequel_title(&anime.title))
    }

    pub(super) fn poster(&mut self, ui: &Ui, anime: &Anime, rect: egui::Rect, zoom: f32) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        // Reuse the blur cache used for episode stills. A normal cover
        // already in memory must never appear while its blur is loading.
        let id = if self.hide_poster(anime) {
            anime.id | (1u64 << 62)
        } else {
            anime.id
        };
        self.picture_zoom(ui, id, &anime.cover, rect, 4, zoom);
    }

    pub(super) fn open_note(&mut self, anime: &Anime, episode: u32) {
        self.open_note_for(
            anime,
            format!("{}:{episode}", anime.id),
            NoteScope::Original(episode),
        );
    }

    pub(super) fn open_edit_note(&mut self, anime: &Anime, edit: &Edit) {
        self.open_note_for(
            anime,
            edit.note_key(anime.id),
            NoteScope::Edited(edit.index(anime.id)),
        );
    }

    fn open_note_for(&mut self, anime: &Anime, key: String, scope: NoteScope) {
        if self.lib.private {
            return;
        }
        let note = self
            .lib
            .notes
            .get(&key)
            .cloned()
            .unwrap_or_else(|| PersonalNote {
                title: anime.title.clone(),
                adult: anime.adult,
                ..Default::default()
            });
        self.watch = watch::Action::Note {
            id: anime.id,
            key,
            scope,
            note,
        };
        self.open_dialog(Dialog::Watch);
    }

    pub(super) fn invalidate_lists(&mut self) {
        self.local_shelves.clear();
        self.library_tools.summary = None;
        self.accounts.invalidate_previews();
        self.library_tools.report = None;
        self.picks.invalidate();
        self.schedule.invalidate();
    }

    pub(super) fn sample_watch_time(&mut self) {
        // No timers or additional saves. The player already repaints on
        // pause, during playback and when it stops. Progress saves include the totals.
        let playing = self.playing.as_ref().filter(|p| {
            self.source_switch.is_none()
                && !self.lib.private
                && !p.private
                && !self.personal.replaying(p)
                && p.video_ready
                && p.window_ready
                && !p.end
                && !p.paused
                && !p.buffering
        });
        let elapsed = sample(
            &mut self.library_tools.sample,
            playing.map(|p| p.started),
            Instant::now(),
        );
        if elapsed > 0 {
            let month = month();
            let ms = self.lib.watch_millis.entry(month).or_default();
            *ms = ms.saturating_add(elapsed);
            if let Some(id) = playing
                .and_then(|p| p.item.series_id())
                .filter(|&id| id > 0)
            {
                let title = self
                    .lib
                    .title_millis
                    .entry(month)
                    .or_default()
                    .entry(id)
                    .or_default();
                *title = title.saturating_add(elapsed);
            }
        }
        if self.page != "Lists" {
            self.library_tools.tab = Tab::Lists;
        }
    }

    pub(super) fn open_calendar(&mut self) {
        self.page = "Lists".into();
        self.expanded = None;
        self.library_tools.tab = Tab::Calendar;
        self.schedule.today();
    }

    pub(super) fn lists_scroll_id(&self) -> (u8, Option<(bool, bool, bool)>) {
        (
            self.library_tools.tab as u8,
            (self.library_tools.tab == Tab::Calendar).then(|| self.schedule.view_kind()),
        )
    }

    pub(super) fn on_my_lists(&self) -> bool {
        self.page == "Lists" && self.library_tools.tab == Tab::Lists
    }

    pub(super) fn library_toolbar(&mut self, ui: &mut Ui) -> bool {
        if (self.lib.private && self.library_tools.tab == Tab::Notes)
            || (!self.can_use_queue() && self.library_tools.tab == Tab::Queue)
        {
            self.library_tools.tab = Tab::Lists;
        }
        let tabs = [
            (Tab::Lists, "My lists", "Lists"),
            (Tab::Queue, "Queue", "Player"),
            (Tab::Calendar, "Calendar", "Calendar"),
            (Tab::Smart, "Smart lists", "Smart lists"),
            (Tab::Stats, "Watch time", "Statistics"),
            (Tab::Notes, "Notes", "Note"),
        ];
        let roomy = ui.available_width() > 600.;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(if roomy { 23. } else { 12. }, 4.);
            for (tab, label, icon) in tabs {
                if tab == Tab::Notes && self.lib.private
                    || tab == Tab::Queue && !self.can_use_queue()
                {
                    continue;
                }
                let active = self.library_tools.tab == tab;
                let text = ui.painter().layout_no_wrap(
                    label.into(),
                    chrome::bold(13.),
                    ui.visuals().text_color(),
                );
                let inset = if roomy { 23. } else { 0. };
                let (r, response) =
                    ui.allocate_exact_size(vec2(text.size().x + inset + 4., 39.), Sense::click());
                let hover = chrome::transition(
                    ui.ctx(),
                    response.id.with(tab as u8),
                    active || response.hovered() || response.has_focus(),
                    0.12,
                );
                let fg = ui
                    .visuals()
                    .weak_text_color()
                    .lerp_to_gamma(ui.visuals().text_color(), hover);
                let accent = ui.visuals().hyperlink_color;
                let origin = r.left_center() + vec2(2., -2.);
                if roomy {
                    chrome::icon(
                        ui,
                        icon,
                        origin + vec2(8., 0.),
                        if active { accent } else { fg },
                    );
                }
                ui.painter().galley_with_override_text_color(
                    origin + vec2(inset, -text.size().y * 0.5),
                    text,
                    fg,
                );
                if active {
                    ui.painter()
                        .hline(r.x_range(), r.bottom() - 1., (2., accent));
                }
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label)
                });
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.library_tools.tab = tab;
                }
            }
        });
        ui.painter().hline(
            ui.available_rect_before_wrap().x_range(),
            ui.cursor().top() - ui.spacing().item_spacing.y,
            ui.visuals().window_stroke,
        );
        ui.add_space(17.);
        match self.library_tools.tab {
            Tab::Lists => return false,
            Tab::Queue => self.queue_page(ui),
            Tab::Calendar => self.release_calendar(ui),
            Tab::Smart => self.smart_lists(ui),
            Tab::Stats => self.statistics(ui),
            Tab::Notes => self.notes_page(ui),
        }
        true
    }

    fn smart_items(&mut self, kind: Smart, time: u64) -> Arc<Vec<Anime>> {
        let key = |kind| format!("\0smart:{kind:?}");
        if time / 60 != self.library_tools.smart_minute {
            self.library_tools.smart_minute = time / 60;
            for (list, ..) in SMART {
                self.local_shelves.remove(&key(list));
            }
        }
        let key = key(kind);
        if let Some(items) = self.local_shelves.get(&key) {
            return items.clone();
        }
        let trending: HashMap<_, _> = self.trending.iter().map(|a| (a.id, a)).collect();
        let mut items = self
            .lib
            .entries
            .values()
            .filter_map(|e| {
                let a = trending
                    .get(&e.anime.id)
                    .copied()
                    .filter(|a| !a.airing_status.is_empty())
                    .unwrap_or(&e.anime);
                if !self.lib.show_adult && (e.anime.adult || a.adult) {
                    return None;
                }
                matches_list(kind, e, a, time).then_some((e.updated, a))
            })
            .collect::<Vec<_>>();
        items.sort_by_key(|(when, _)| std::cmp::Reverse(*when));
        let items = Arc::new(
            items
                .into_iter()
                .map(|(_, a)| a.clone())
                .collect::<Vec<_>>(),
        );
        self.local_shelves.insert(key, items.clone());
        items
    }

    fn smart_lists(&mut self, ui: &mut Ui) {
        let time = now();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            if !self.lib.private && chrome::quiet_button(ui, "Tonight and reruns", true) {
                self.open_picks(0);
            }
            for (kind, label, hint) in SMART {
                let count = self.smart_items(kind, time).len();
                let active = self.library_tools.smart == kind;
                if filter(ui, label, Some(count), active)
                    .on_hover_text(hint)
                    .clicked()
                {
                    self.library_tools.smart = kind;
                }
            }
        });
        ui.add_space(19.);
        let current = self.library_tools.smart;
        let items = self.smart_items(current, time);
        if items.is_empty() {
            empty(
                ui,
                "Smart lists",
                "No matches yet",
                SMART[current as usize].2,
            );
        } else {
            self.cards(ui, &items, "", true);
        }
    }

    fn notes_page(&mut self, ui: &mut Ui) {
        let moments = self.visible_moments();
        let mut rows = self
            .lib
            .notes
            .iter()
            .filter_map(|(key, note)| {
                let (id, scope) = NoteScope::parse(key)?;
                if !self.lib.show_adult
                    && (note.adult || self.lib.entries.get(&id).is_some_and(|e| e.anime.adult))
                {
                    return None;
                }
                Some((id, scope, key.clone()))
            })
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| {
            (&self.lib.notes[&a.2].title, a.0, a.1).cmp(&(&self.lib.notes[&b.2].title, b.0, b.1))
        });
        if rows.is_empty() && moments == 0 {
            empty(
                ui,
                "Note",
                "No notes yet",
                "Add a note to a title or save a moment in the player.",
            );
            return;
        }
        if !rows.is_empty() && moments > 0 && ui.available_width() >= 785. {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 36.;
                ui.columns(2, |columns| {
                    for column in &mut *columns {
                        column.spacing_mut().item_spacing.x = 8.;
                    }
                    self.note_rows(&mut columns[0], &rows);
                    self.moments_page(&mut columns[1], moments);
                });
            });
        } else {
            if !rows.is_empty() {
                self.note_rows(ui, &rows);
                ui.add_space(18.);
            }
            if moments > 0 {
                self.moments_page(ui, moments);
            }
        }
    }

    fn note_rows(&mut self, ui: &mut Ui, rows: &[(u64, NoteScope, String)]) {
        section(ui, "Personal notes", rows.len());
        ui.add_space(6.);
        for (id, scope, key) in rows {
            let (r, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 73.), Sense::click());
            if !ui.is_rect_visible(r) {
                continue;
            }
            let weak = ui.visuals().weak_text_color();
            let fg = ui.visuals().text_color();
            let t = chrome::transition(
                ui.ctx(),
                response.id.with("note"),
                response.hovered() || response.has_focus(),
                0.12,
            );
            ui.painter().rect_filled(
                r.shrink2(vec2(0., 2.)),
                4,
                ui.visuals().widgets.hovered.bg_fill.gamma_multiply(t),
            );
            let art = self
                .lib
                .entries
                .get(id)
                .map(|e| &e.anime)
                .filter(|a| !a.cover.is_empty());
            let cover =
                egui::Rect::from_center_size(r.left_center() + vec2(25., 0.), vec2(36., 54.));
            if let Some(a) = art {
                let a = Anime {
                    id: *id,
                    cover: a.cover.clone(),
                    title: a.title.clone(),
                    ..Default::default()
                };
                self.poster(ui, &a, cover, 1.);
            } else {
                ui.painter()
                    .rect_filled(cover, 4., ui.visuals().window_fill);
                chrome::icon(ui, "Note", cover.center(), weak);
            }
            let note = &self.lib.notes[key];
            let caption = match scope.label(*id) {
                Some(label) => format!("{} · {label}", note.title),
                None => note.title.clone(),
            };
            let preview = if scope.hidden(self, *id) {
                "Open to read this episode note"
            } else {
                note.text.lines().next().unwrap_or_default()
            };
            let top = egui::Rect::from_min_max(
                r.left_center() + vec2(56., -21.),
                r.right_center() - vec2(31., 0.),
            );
            let clipped = chrome::text_line(ui, top, &caption, chrome::bold(13.), fg);
            let cut = chrome::text_line(
                ui,
                top.translate(vec2(0., 22.)),
                preview,
                FontId::proportional(12.),
                weak,
            );
            chrome::icon(
                ui,
                "Next",
                r.right_center() - vec2(14., 0.),
                weak.lerp_to_gamma(fg, t),
            );
            ui.painter()
                .hline(r.x_range(), r.bottom(), ui.visuals().window_stroke);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &caption)
            });
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            let response = if clipped || cut {
                response.on_hover_text(format!("{caption}\n{preview}"))
            } else {
                response
            };
            if response.clicked() {
                self.watch = watch::Action::Note {
                    id: *id,
                    key: key.clone(),
                    scope: *scope,
                    note: note.clone(),
                };
                self.open_dialog(Dialog::Watch);
            }
        }
    }
}

// Ignore gaps caused by lock, sleep or a suspended UI thread. Normal playback
// requests a repaint every 400 ms or sooner.
fn sample(previous: &mut Option<(Instant, Instant)>, playing: Option<Instant>, at: Instant) -> u64 {
    let last = previous.take();
    let Some(started) = playing else { return 0 };
    *previous = Some((started, at));
    let Some((session, before)) = last else {
        return 0;
    };
    let dt = at.saturating_duration_since(before);
    if session != started || dt > Duration::from_secs(2) {
        return 0;
    }
    // Keep fractional milliseconds to avoid a drift on high refresh displays.
    let elapsed = dt.as_millis() as u64;
    *previous = Some((started, before + Duration::from_millis(elapsed)));
    elapsed
}

fn month() -> u32 {
    let mut date = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut date);
    }
    u32::from(date.wYear) * 100 + u32::from(date.wMonth)
}
