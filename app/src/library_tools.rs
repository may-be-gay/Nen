//! Profile-local views for Lists. Smart lists never edit the user's watch status.
use super::*;
use crate::library::{Entry, PersonalNote};
use egui::{Align2, FontId, RichText, Sense, pos2, vec2};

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
            Self::Edited(index) => {
                app.lib.spoiler_protection
                    && !index
                        .and_then(|i| edits::catalog(id).get(i))
                        .is_some_and(|edit| {
                            app.lib
                                .entries
                                .get(&id)
                                .is_some_and(|e| e.edits.finished(edit))
                        })
            }
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Lists,
    Queue,
    Week,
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
        "Waiting for new episodes",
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
    // Player start time separates consecutive videos from the same title.
    sample: Option<(Instant, Instant)>,
    smart_minute: u64,
    sequel_titles: HashMap<u64, bool>,
}

fn watched(e: &Entry) -> u64 {
    u64::from(e.progress) + e.watched.iter().filter(|&&n| n > e.progress).count() as u64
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

    pub(super) fn sample_watch_time(&mut self) {
        // No timers or additional saves. The player already repaints on
        // pause, during playback and when it stops. Progress saves include the totals.
        let playing = self.playing.as_ref().filter(|p| {
            self.source_switch.is_none()
                && !self.lib.private
                && !p.private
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
            let ms = self.lib.watch_millis.entry(month()).or_default();
            *ms = ms.saturating_add(elapsed);
        }
        if self.page != "Lists" {
            self.library_tools.tab = Tab::Lists;
        }
    }

    pub(super) fn open_week(&mut self) {
        self.page = "Lists".into();
        self.expanded = None;
        self.library_tools.tab = Tab::Week;
    }

    pub(super) fn library_toolbar(&mut self, ui: &mut Ui) -> bool {
        if (self.lib.private && self.library_tools.tab == Tab::Notes)
            || (!self.can_use_queue() && self.library_tools.tab == Tab::Queue)
        {
            self.library_tools.tab = Tab::Lists;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(24., 6.);
            for (tab, label) in [
                (Tab::Lists, "My lists"),
                (Tab::Queue, "Queue"),
                (Tab::Week, "This week"),
                (Tab::Smart, "Smart lists"),
                (Tab::Stats, "Watch statistics"),
                (Tab::Notes, "Notes"),
            ] {
                if tab == Tab::Notes && self.lib.private
                    || tab == Tab::Queue && !self.can_use_queue()
                {
                    continue;
                }
                let active = self.library_tools.tab == tab;
                let (galley, muted) = (
                    ui.painter().layout_no_wrap(
                        label.into(),
                        FontId::proportional(12.),
                        ui.visuals().text_color(),
                    ),
                    ui.visuals().weak_text_color(),
                );
                let (rect, response) =
                    ui.allocate_exact_size(vec2(galley.size().x, 29.), Sense::click());
                let t = chrome::transition(
                    ui.ctx(),
                    response.id.with("tab"),
                    active || response.hovered() || response.has_focus(),
                    0.12,
                );
                let color = muted.lerp_to_gamma(ui.visuals().text_color(), t);
                ui.painter()
                    .galley_with_override_text_color(rect.min, galley, color);
                if active {
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 1.,
                        (1.8, ui.visuals().text_color()),
                    );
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
            ui.cursor().top(),
            ui.visuals().window_stroke,
        );
        ui.add_space(21.);
        match self.library_tools.tab {
            Tab::Lists => return false,
            Tab::Queue => self.queue_page(ui),
            Tab::Week => self.this_week(ui),
            Tab::Smart => self.smart_lists(ui),
            Tab::Stats => statistics(ui, &self.lib),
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
        let current = self.library_tools.smart;
        let (_, label, hint) = SMART[current as usize];
        let width = ui.available_width().min(244.);
        let next = ui
            .allocate_ui_with_layout(
                vec2(width, 36.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    chrome::select_value(
                        ui,
                        "Smart list",
                        label,
                        chrome::bold(12.),
                        36.,
                        SMART.map(|(kind, label, _)| (kind, label)),
                        current,
                    )
                },
            )
            .inner;
        if let Some(kind) = next {
            self.library_tools.smart = kind;
            ui.ctx().request_repaint();
            return;
        }
        ui.add_space(7.);
        ui.label(RichText::new(hint).weak().size(12.));
        ui.add_space(16.);
        let items = self.smart_items(current, now());
        if items.is_empty() {
            ui.weak("No titles match this list yet.");
        } else {
            self.cards(ui, &items, "", true);
        }
    }

    fn notes_page(&mut self, ui: &mut Ui) {
        let moments = self.moments_page(ui);
        let mut rows = self
            .lib
            .notes
            .iter()
            .filter(|(_, note)| !note.adult || self.lib.show_adult)
            .filter_map(|(key, note)| {
                let (id, scope) = NoteScope::parse(key)?;
                Some((id, scope, note, key))
            })
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| (&a.2.title, a.0, a.1).cmp(&(&b.2.title, b.0, b.1)));
        if rows.is_empty() {
            if !moments {
                ui.weak("Add a personal note from an episode or save a moment in the player.");
            }
            return;
        }
        if moments {
            ui.add_space(18.);
            ui.label(RichText::new("Personal notes").font(chrome::bold(16.)));
        }
        let mut selected = None;
        ui.set_max_width(ui.available_width().min(760.));
        for (id, scope, note, key) in rows {
            let (r, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 66.), Sense::click());
            if !ui.is_rect_visible(r) {
                continue;
            }
            let weak = ui.visuals().weak_text_color();
            if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(
                    r.shrink2(vec2(0., 3.)),
                    4,
                    ui.visuals().widgets.hovered.bg_fill,
                );
            }
            let area = r.shrink2(vec2(12., 11.));
            let clip = ui
                .painter()
                .with_clip_rect(area.shrink2(vec2(12., 0.)).translate(vec2(-12., 0.)));
            let caption = if let Some(label) = scope.label(id) {
                format!("{} · {label}", note.title)
            } else {
                note.title.clone()
            };
            clip.text(
                area.min,
                Align2::LEFT_TOP,
                &caption,
                chrome::bold(13.),
                ui.visuals().text_color(),
            );
            let preview = if scope.hidden(self, id) {
                "Open to read this episode note"
            } else {
                note.text.lines().next().unwrap_or_default()
            };
            clip.text(
                area.min + vec2(0., 22.),
                Align2::LEFT_TOP,
                preview,
                FontId::proportional(12.),
                weak,
            );
            chrome::icon(ui, "Next", area.right_center(), weak);
            ui.painter()
                .hline(r.x_range(), r.bottom(), ui.visuals().window_stroke);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &caption)
            });
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                selected = Some(watch::Action::Note {
                    id,
                    key: key.clone(),
                    scope,
                    note: note.clone(),
                });
            }
        }
        if let Some(action) = selected {
            self.watch = action;
            self.open_dialog(Dialog::Watch);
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

fn duration(ms: u64) -> String {
    let mins = ms / 60_000;
    if mins > 59 {
        format!("{} h {} min", mins / 60, mins % 60)
    } else if ms > 0 && mins == 0 {
        "<1 min".into()
    } else {
        format!("{mins} min")
    }
}

#[derive(Default)]
struct Stats {
    episodes: u64,
    finished: usize,
    genres: Vec<(String, usize)>,
}

fn stats(lib: &Library) -> Stats {
    let mut result = Stats::default();
    let mut genres = HashMap::new();
    for e in lib.entries.values() {
        let completed = e.status == "COMPLETED" || !e.history.is_empty() || e.completed.is_some();
        if !completed && !started(e) {
            continue;
        }
        result.finished += usize::from(completed);
        // Include manual completions and out-of-order episodes once each.
        result.episodes += watched(e);
        for run in &e.history {
            result.episodes += u64::from(run.count)
                + run
                    .episodes
                    .iter()
                    .filter(|(n, ep)| **n > run.count && ep.watched)
                    .count() as u64;
        }
        for name in &e.anime.genres {
            if !name.trim().is_empty() {
                *genres.entry(name).or_insert(0) += 1;
            }
        }
    }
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

fn stat_row(ui: &mut Ui, label: &str, value: &str, fraction: f32) {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
    let fg = ui.visuals().text_color();
    ui.painter().text(
        row.left_center(),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.),
        fg,
    );
    ui.painter().text(
        row.right_center(),
        Align2::RIGHT_CENTER,
        value,
        chrome::bold(12.),
        fg,
    );
    let r = egui::Rect::from_min_max(
        pos2(row.left() + 114., row.center().y - 2.),
        pos2(row.right() - 96., row.center().y + 2.),
    );
    if r.width() > 4. {
        ui.painter()
            .rect_filled(r, 2, ui.visuals().window_stroke.color);
        if fraction > 0. {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(r.min, vec2((r.width() * fraction).max(2.), 4.)),
                2,
                ui.visuals().hyperlink_color,
            );
        }
    }
}

fn statistics(ui: &mut Ui, lib: &Library) {
    let stats = stats(lib);
    let current = month();
    let overall = lib
        .watch_millis
        .values()
        .copied()
        .fold(0u64, u64::saturating_add);
    let month_time = lib.watch_millis.get(&current).copied().unwrap_or_default();
    ui.set_max_width(ui.available_width().min(760.));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(30., 18.);
        for (label, value) in [
            ("Watch time", duration(overall)),
            ("This month", duration(month_time)),
            ("Episodes completed", stats.episodes.to_string()),
            ("Titles finished", stats.finished.to_string()),
        ] {
            let (cell, _) = ui.allocate_exact_size(vec2(135., 49.), Sense::hover());
            ui.painter().text(
                cell.min,
                Align2::LEFT_TOP,
                value,
                chrome::bold(21.),
                ui.visuals().text_color(),
            );
            ui.painter().text(
                cell.left_bottom(),
                Align2::LEFT_BOTTOM,
                label,
                FontId::proportional(12.),
                ui.visuals().weak_text_color(),
            );
        }
    });
    ui.add_space(22.);
    ui.separator();
    ui.add_space(18.);
    ui.label(RichText::new("Monthly watch time").font(chrome::bold(17.)));
    ui.add_space(8.);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let index = (current / 100) * 12 + current % 100 - 1;
    let rows = (index - 5..=index)
        .map(|i| {
            let key = i / 12 * 100 + i % 12 + 1;
            (
                format!("{} {}", months[(i % 12) as usize], i / 12),
                lib.watch_millis.get(&key).copied().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    let max = rows.iter().map(|r| r.1).max().unwrap_or(0).max(1);
    for (label, ms) in rows {
        stat_row(ui, &label, &duration(ms), ms as f32 / max as f32);
    }
    ui.add_space(12.);
    ui.label(RichText::new("Time counts active playback in Nen since tracking began. Private sessions do not count. Episode totals include earlier records and rewatches.").size(11.5).weak());
    ui.add_space(26.);
    ui.label(RichText::new("Top genres").font(chrome::bold(17.)));
    ui.add_space(8.);
    if let Some((_, max)) = stats.genres.first() {
        for (label, n) in &stats.genres {
            let unit = if *n == 1 { "title" } else { "titles" };
            stat_row(ui, label, &format!("{n} {unit}"), *n as f32 / *max as f32);
        }
    } else {
        ui.weak("Your most watched genres will appear here.");
    }
}
