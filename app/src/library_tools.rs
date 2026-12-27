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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (tempfile::TempDir, App) {
        let root = tempfile::tempdir().unwrap();
        let app = App::initial(
            root.path().to_owned(),
            File::create(root.path().join("test.lock")).unwrap(),
            Library::default(),
            crate::library::Profiles::read(root.path()).unwrap(),
            0,
        );
        (root, app)
    }

    #[test]
    fn library_tabs_fit_narrow_windows_and_protect_note_previews() {
        let (_root, mut app) = test_app();
        app.page = "Lists".into();
        app.lib.spoiler_protection = true;
        app.lib.notes.insert(
            "21:12".into(),
            PersonalNote {
                title: "Example".into(),
                text: "Spoiler".into(),
                ..Default::default()
            },
        );
        app.lib.watch_millis.insert(month(), 5_400_000);
        app.lib
            .entry(&Anime {
                id: 21,
                title: "Example".into(),
                episodes: 12,
                airing_status: "FINISHED".into(),
                ..Default::default()
            })
            .edit_progress(11);
        app.lib.entries.get_mut(&21).unwrap().status = "CURRENT".into();
        let ctx = Context::default();
        chrome::fonts(&ctx);
        for width in [320., 450., 900.] {
            for tab in [Tab::Stats, Tab::Smart, Tab::Notes, Tab::Week, Tab::Queue] {
                app.library_tools.tab = tab;
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width, 900.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            assert!(app.library_toolbar(ui));
                        });
                    },
                );
                let mut labels = Vec::new();
                for shape in &output.shapes {
                    if let egui::Shape::Text(t) = &shape.shape {
                        let s = t.galley.text();
                        assert!(
                            t.pos.x + t.galley.size().x <= width,
                            "{s} at {:?} beyond {width}",
                            t.pos
                        );
                        labels.push(s);
                    }
                }
                let check = match tab {
                    Tab::Stats => "Titles finished",
                    Tab::Smart => "Example",
                    Tab::Notes => "Example · Episode 12",
                    Tab::Week => {
                        // The narrow picker keeps the weekday name in place of Today.
                        let days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun", "Today"];
                        assert_eq!(
                            labels.iter().filter(|label| days.contains(label)).count(),
                            7
                        );
                        "This week"
                    }
                    Tab::Queue => "Up next",
                    Tab::Lists => unreachable!(),
                };
                assert!(labels.contains(&check), "Missing {check} in {labels:?}");
                assert!(!labels.contains(&"Spoiler"));
            }
        }
    }

    #[test]
    fn art_protection_uses_relationships_and_catalog_numbering() {
        let (_root, mut app) = test_app();
        app.lib.spoiler_protection = true;
        for (id, title, sequel) in [
            (21, "Example", false),
            (22, "Example Season 2", true),
            (23, "Example 3rd Season", true),
            (24, "Example Part 2", true),
            (25, "Example II", true),
            (26, "Example S01", false),
            (27, "Example S02", true),
        ] {
            let anime = Anime {
                id,
                title: title.into(),
                ..Default::default()
            };
            assert_eq!(app.hide_poster(&anime), sequel, "{title}");
            app.lib.entry(&anime).complete_episode(1);
            assert!(!app.hide_poster(&anime));
        }
        let anime = Anime {
            id: 28,
            related: vec![("PREQUEL".into(), Anime::default())],
            ..Default::default()
        };
        assert!(app.hide_poster(&anime));
        app.lib.spoiler_protection = false;
        assert!(!app.hide_poster(&anime));
    }

    #[test]
    fn watch_time_skips_pauses_session_changes_and_sleep() {
        let start = Instant::now();
        let mut sample_at = None;
        let mut track = |playing, offset| {
            sample(
                &mut sample_at,
                playing,
                start + Duration::from_micros(offset),
            )
        };
        assert_eq!(track(Some(start), 0), 0);
        assert_eq!(track(Some(start), 16_667), 16);
        assert_eq!(track(Some(start), 33_333), 17);
        assert_eq!(track(None, 50_000), 0);
        assert_eq!(track(Some(start), 150_000), 0);
        assert_eq!(track(Some(start), 550_000), 400);
        let next = start + Duration::from_millis(600);
        assert_eq!(track(Some(next), 600_000), 0);
        assert_eq!(track(Some(next), 60_000_000), 0);
        assert_eq!(track(Some(next), 60_100_000), 100);
        assert_eq!(duration(750_000), "12 min");
        assert_eq!(duration(3_660_000), "1 h 1 min");
    }

    #[test]
    fn stats_count_rewatches_and_separate_manual_completions_once() {
        let mut lib = Library::default();
        let anime = Anime {
            id: 21,
            episodes: 3,
            total_known: true,
            genres: vec!["Comedy".into(), "Fantasy".into()],
            ..Default::default()
        };
        let entry = lib.entry(&anime);
        for n in [2, 1, 3] {
            entry.complete_episode(n);
        }
        assert!(entry.start_rewatch());
        entry.complete_episode(3);
        entry.complete_episode(3);
        entry.complete_episode(1);
        lib.entry(&Anime {
            id: 22,
            genres: vec!["Fantasy".into()],
            ..Default::default()
        })
        .record_episode(1, 15., 120., false);
        lib.entry(&Anime {
            id: 23,
            genres: vec!["Drama".into()],
            ..Default::default()
        })
        .set_status("PLANNING");
        let result = stats(&lib);
        assert_eq!(result.episodes, 5);
        assert_eq!(result.finished, 1);
        assert_eq!(result.genres, [("Fantasy".into(), 2), ("Comedy".into(), 1)]);
    }

    #[test]
    fn smart_lists_follow_air_dates_progress_and_status() {
        let time = 1_800_000_000;
        let mut anime = Anime {
            episodes: 12,
            airing_status: "FINISHED".into(),
            ..Default::default()
        };
        let mut entry = Entry {
            status: "PLANNING".into(),
            ..Default::default()
        };
        assert!(matches_list(Smart::Finished, &entry, &anime, time));
        entry.status = "CURRENT".into();
        entry.progress = 8;
        assert!(!matches_list(Smart::Finished, &entry, &anime, time));
        assert!(!matches_list(Smart::NearlyDone, &entry, &anime, time));
        entry.watched.insert(10);
        assert!(matches_list(Smart::NearlyDone, &entry, &anime, time));
        entry
            .episode_updated
            .insert(10, (time - 30 * 86_400) * 1000);
        assert!(!matches_list(Smart::Stalled, &entry, &anime, time - 1));
        assert!(matches_list(Smart::Stalled, &entry, &anime, time));
        anime.airing_status = "RELEASING".into();
        anime.next_episode = 9;
        anime.next_airing = time + 1;
        assert!(matches_list(Smart::Waiting, &entry, &anime, time));
        assert!(!matches_list(Smart::Stalled, &entry, &anime, time));
        assert!(!matches_list(Smart::Waiting, &entry, &anime, time + 1));
        entry.status = "DROPPED".into();
        assert!(!matches_list(Smart::Stalled, &entry, &anime, time + 1));
    }

    #[test]
    fn notes_from_older_profiles_and_edited_episodes_keep_their_own_previews() {
        let (_root, mut app) = test_app();
        let old = r#"{"version":1,"notes":{
            "21:0":{"title":"ONE PIECE","text":"Series note","has_episodes":true},
            "21:5":{"title":"ONE PIECE","text":"Episode note"},
            "21:6":{"title":"ONE PIECE","text":"Partial episode"}
        }}"#;
        app.lib = serde_json::from_str(old).unwrap();
        assert_eq!(app.lib.notes["21:0"].text, "Series note");
        app.lib.spoiler_protection = true;
        let edit = &edits::catalog(21)[4];
        for name in [edit.note_key(21), "21:edit:unlisted".to_owned()] {
            app.lib.notes.insert(
                name,
                PersonalNote {
                    title: "ONE PIECE".into(),
                    text: "Edit note".into(),
                    ..Default::default()
                },
            );
        }
        let ctx = Context::default();
        chrome::fonts(&ctx);
        let page = |app: &mut App| {
            let frame = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notes_page(ui));
            });
            frame
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let labels = page(&mut app);
        assert!(labels.iter().any(|l| l == "Series note"));
        assert!(labels.iter().any(|l| l == "ONE PIECE · Episode 5"));
        assert!(
            labels
                .iter()
                .any(|l| l == "ONE PIECE · One Pace · Orange Town 01")
        );
        assert!(
            !labels
                .iter()
                .any(|l| l == "Episode note" || l == "Edit note" || l == "Partial episode")
        );
        let duration = f64::from(edit.seconds);
        let a = Anime {
            id: 21,
            ..Default::default()
        };
        app.lib
            .entry(&a)
            .record_edit(edit, duration, duration, true);
        let labels = page(&mut app);
        assert_eq!(labels.iter().filter(|l| *l == "Edit note").count(), 1);
        // Orange Town 01 completes TV episode 5 and covers only part of episode 6.
        assert!(labels.iter().any(|l| l == "Episode note"));
        assert!(!labels.iter().any(|l| l == "Partial episode"));
        app.lib.spoiler_protection = false;
        let labels = page(&mut app);
        assert_eq!(labels.iter().filter(|l| *l == "Edit note").count(), 2);
        assert!(labels.iter().any(|l| l == "Partial episode"));
    }

    #[test]
    fn old_profiles_default_to_unprotected_and_notes_survive_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.json");
        std::fs::write(&path, br#"{"version":1}"#).unwrap();
        let mut lib = Library::read(&path).unwrap();
        assert!(!lib.spoiler_protection);
        assert!(lib.notes.is_empty() && lib.watch_millis.is_empty());
        lib.spoiler_protection = true;
        lib.watch_millis.insert(202604, 43_210);
        lib.notes.insert(
            "21:2".into(),
            PersonalNote {
                title: "Example".into(),
                adult: false,
                text: "記録".into(),
            },
        );
        lib.delete_watch(21);
        lib.save(&path).unwrap();
        let saved = Library::read(&path).unwrap();
        assert!(saved.spoiler_protection);
        assert_eq!(saved.watch_millis[&202604], 43_210);
        assert_eq!(saved.notes["21:2"].text, "記録");
        assert!(saved.entries.is_empty());
    }
}
