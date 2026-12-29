use super::*;
use egui::{FontId, Rect, RichText, Sense, vec2};
use panels::{caption, choice, heading};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

const REASONS: &str = "For you";
const FOLLOWING: &str = "From creators you follow";
const PIN: &str = "Pinned · ";

// Plain rows have one action at the right. Clicking the title must never
// unfollow a creator or remove a rerun.
fn listing(ui: &mut Ui, title: &str, detail: &str, portrait: bool) -> Rect {
    let width = ui.available_width() - if portrait { 74. } else { 38. };
    let (r, response) = ui.allocate_exact_size(vec2(width.max(1.), 55.), Sense::hover());
    let size = if portrait {
        vec2(38., 38.)
    } else {
        vec2(30., 45.)
    };
    let image = Rect::from_center_size(r.left_center() + vec2(25., 0.), size);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{title} · {detail}"))
    });
    if ui.is_rect_visible(r) {
        let body = Rect::from_min_size(
            r.left_center() + vec2(53., -18.),
            vec2((r.width() - 56.).max(1.), 18.),
        );
        let clipped = chrome::text_line(
            ui,
            body,
            title,
            chrome::bold(13.),
            ui.visuals().text_color(),
        );
        let short = chrome::text_line(
            ui,
            body.translate(vec2(0., 19.)),
            detail,
            FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        );
        if clipped || short {
            response.on_hover_text(format!("{title}\n{detail}"));
        }
    }
    image
}

fn title_area(ui: &mut Ui, reserve: f32, draw: impl FnOnce(&mut Ui) -> bool) -> bool {
    let width = (ui.available_width() - reserve).max(1.);
    ui.allocate_ui_with_layout(
        vec2(width, 42.),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            draw(ui)
        },
    )
    .inner
}

#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Search {
    name: String,
    query: String,
    filters: catalog::Filters,
    limit: u32,
    tracks: usize,
    language: String,
    pinned: bool,
}
impl Search {
    fn matches(&self, lib: &Library, a: &Anime) -> bool {
        visible(lib, a)
            && (self.limit == 0 || a.episode_total().is_some_and(|n| n <= self.limit))
            && (self.tracks == 0 || lib.availability.matches(a, self.tracks, &self.language))
    }
    fn summary(&self) -> String {
        let f = &self.filters;
        let mut rules = [&self.query, &f.genre, &f.tag, &f.year]
            .into_iter()
            .map(String::as_str)
            .chain(
                [&f.season, &f.format, &f.status]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .map(|s| discover::format_name(s)),
            )
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if f.this_season {
            rules.push("This season".into())
        }
        if self.limit == 1 {
            rules.push("1 episode".into());
        } else if self.limit > 0 {
            rules.push(format!("Up to {} episodes", self.limit));
        }
        if self.tracks > 0
            && let Some(mode) = availability::MODES.get(self.tracks)
        {
            rules.push((*mode).to_owned());
            if !self.language.is_empty() {
                rules.push(self.language.clone());
            }
        }
        if rules.is_empty() {
            "Trending".into()
        } else {
            rules.join(" · ")
        }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    suggestions: bool,
    searches: Vec<Search>,
    hide_feed: bool,
}
#[derive(Default)]
pub(super) struct State {
    tab: usize,
    budget: u32,
    strict: bool,
    tonight: Option<Tonight>,
    filter: String,
    lineup: Vec<(u64, u32)>,
    pub(super) playing: Option<(u64, u32)>,
    next: VecDeque<(u64, u32)>,
    name: String,
    pub(super) limit: u32,
    public: HashMap<String, Arc<Vec<Anime>>>,
    feed: BTreeMap<String, Vec<(Anime, String)>>,
    checked: HashMap<String, u64>,
    pending: Option<u64>,
    refresh_at: u64,
    rows: Vec<(String, Arc<Vec<Anime>>)>,
    reasons: HashMap<(String, u64), String>,
    previous: Option<(u64, String)>,
    fingerprint: Option<(u64, usize, usize, bool)>,
}
pub(super) enum Reply {
    Search(Box<Search>, Result<Vec<Anime>>),
    Creator(String, Result<Vec<(Anime, String)>>),
}
fn visible(lib: &Library, a: &Anime) -> bool {
    !lib.private
        && a.id > 0
        && !a.adult
        && !lib.entries.get(&a.id).is_some_and(|e| e.anime.adult)
        && (lib.show_adult || !a.genres.iter().any(|g| g == "Ecchi"))
}
fn suggest(lib: &Library, a: &Anime) -> bool {
    visible(lib, a)
        && !lib.interests.exclude.contains_key(&a.id)
        && !lib.entries.get(&a.id).is_some_and(|e| {
            e.status == "COMPLETED"
                || e.status == "DROPPED"
                || e.completed.is_some()
                || a.episode_total().is_some_and(|n| e.progress >= n)
        })
}
fn reason(a: &Anime, favorites: &[&Anime]) -> Option<(usize, String)> {
    favorites
        .iter()
        .filter(|f| f.id != a.id)
        .filter_map(|f| {
            let mut shared = a.genres.iter().filter(|g| f.genres.contains(g));
            let tag = shared.next()?;
            Some((1 + shared.count(), tag, f))
        })
        .max_by_key(|(score, _, _)| *score)
        .map(|(score, tag, f)| (score, format!("Similar to {} · {tag}", f.title)))
}
struct Tonight {
    minutes: u32,
    strict: bool,
    checked: u64,
    rows: Arc<Vec<(Anime, Fit)>>,
}
struct Fit {
    first: u32,
    last: u32,
    seconds: f64,
    estimate: bool,
    speed: f64,
}
fn fits(lib: &Library, a: &Anime, minutes: u32, strict: bool, time: u64) -> Option<Fit> {
    let entry = lib.entries.get(&a.id);
    if !suggest(lib, a)
        || a.airing_status == "NOT_YET_RELEASED"
        || entry.is_some_and(|e| e.last_edit().is_some())
    {
        return None;
    }
    // Starting a sequel is a poor fit when a known prequel is still in progress.
    if a.related.iter().any(|(k, b)| {
        k == "PREQUEL"
            && b.is_series()
            && !lib.entries.get(&b.id).is_some_and(|e| {
                e.status == "COMPLETED" || b.episode_total().is_some_and(|n| e.progress >= n)
            })
    }) {
        return None;
    }
    let max = a
        .episode_total()
        .unwrap_or_else(|| a.row_count())
        .min(10000);
    let first = (1..=max).find(|n| !entry.is_some_and(|e| e.is_watched(*n)))?;
    let mut fit = Fit {
        first,
        last: 0,
        seconds: 0.,
        estimate: false,
        speed: lib.playback_speed(Some(a.id)),
    };
    for n in first..=max {
        if a.upcoming(n, time) || entry.is_some_and(|e| e.is_watched(n)) {
            break;
        }
        let known = entry
            .and_then(|e| e.durations.get(&n).copied())
            .filter(|s| s.is_finite() && *s > 0.);
        if known.is_none() && (strict || a.minutes == 0) {
            break;
        }
        let duration = known.unwrap_or(a.minutes as f64 * 60.);
        let pos = entry
            .and_then(|e| e.positions.get(&n))
            .copied()
            .filter(|t| *t > 0. && *t < duration)
            .unwrap_or(0.);
        let seconds = (duration - lib.player.resume(pos)) / fit.speed;
        if fit.seconds + seconds > minutes as f64 * 60. {
            break;
        }
        fit.seconds += seconds;
        fit.estimate |= known.is_none();
        fit.last = n;
        if watch_order::intermission(a.id, n) {
            break;
        }
    }
    (fit.last > 0).then_some(fit)
}
impl State {
    pub(super) fn invalidate(&mut self) {
        self.fingerprint = None;
        self.tonight = None
    }
    pub(super) fn special(&self, s: &str) -> bool {
        s == REASONS || s == FOLLOWING || s.starts_with(PIN)
    }
    pub(super) fn caption(&self, s: &str, id: u64) -> Option<String> {
        self.reasons.get(&(s.to_owned(), id)).cloned()
    }
    pub(super) fn matches(&self, a: &Anime) -> bool {
        self.limit == 0 || a.episode_total().is_some_and(|n| n <= self.limit)
    }
    pub(super) fn clear_session(&mut self) {
        self.playing = None;
        self.next.clear();
    }
}

impl App {
    fn current_search(&self) -> Search {
        let mut filters = self.discover.filters.clone();
        filters.adult = false;
        Search {
            name: self.picks.name.trim().to_owned(),
            query: discover::parse_query(&self.search).0,
            filters,
            limit: self.picks.limit,
            tracks: self.access.browse,
            language: self.access.language.clone(),
            pinned: true,
        }
    }
    fn use_search(&mut self, s: &Search, ctx: &Context) {
        self.page = "Browse".into();
        self.selected = None;
        self.from_shelf = false;
        self.discover.filters = s.filters.clone();
        self.access.browse = s.tracks.min(availability::MODES.len() - 1);
        self.access.language = s.language.clone();
        self.picks.limit = s.limit;
        self.search = s.filters.query(&s.query);
        self.query.clone_from(&self.search);
        self.pageno = 1;
        self.load_catalog(ctx);
    }
    pub(super) fn open_picks(&mut self, tab: usize) {
        self.picks.tab = tab;
        self.picks.tonight = None;
        if self.picks.budget == 0 {
            self.picks.budget = 30;
        }
        if tab == 1 && self.picks.lineup.is_empty() {
            self.reshuffle();
        }
        self.open_dialog(Dialog::Panel(Panel::Picks));
    }
    pub(super) fn manage_shelf(&mut self, ctx: &Context, s: &str) {
        if let Some(name) = s.strip_prefix(PIN)
            && let Some(rule) = self
                .lib
                .picks
                .searches
                .iter()
                .find(|p| p.name == name)
                .cloned()
        {
            self.use_search(&rule, ctx)
        } else {
            self.open_picks(if s == FOLLOWING { 4 } else { 3 });
        }
    }
    pub(super) fn hide_suggestion(&mut self, a: &Anime) {
        if !visible(&self.lib, a) {
            return;
        }
        self.lib.interests.exclude.insert(a.id, a.title.clone());
        self.picks.previous = Some((a.id, a.title.clone()));
        self.picks.invalidate();
        self.dirty = true;
        self.notice = "Hidden from suggestions · Undo".into();
    }
    pub(super) fn undo_hide(&mut self) {
        if let Some((id, _)) = self.picks.previous.take() {
            self.lib.interests.exclude.remove(&id);
            self.picks.invalidate();
            self.dirty = true;
        }
    }
    fn update_picks(&mut self, ctx: &Context) {
        let time = now();
        if self.lib.private
            || self.picks.pending.is_some()
            || self.picks.refresh_at > time
            || crate::network::status().is_err()
        {
            return;
        }
        let due = |key: &str| {
            self.picks
                .checked
                .get(key)
                .is_none_or(|&t| time.saturating_sub(t) > 3600)
        };
        if let Some(s) = self
            .lib
            .picks
            .searches
            .iter()
            .find(|s| s.pinned && due(&format!("{PIN}{}", s.name)))
            .cloned()
        {
            let request = next_request_id();
            self.picks.pending = Some(request);
            let offline = self.offline.clone();
            let library = self.search_library(&s.query);
            self.work(ctx, move || {
                let rows = catalog::page_data(&s.filters, &s.query, 1, 45)
                    .or_else(|_| offline.page(s.filters.clone(), &s.query, 1, 45, &library))
                    .map(|p| p.into_parts(1).0);
                Msg::Picks(request, Reply::Search(Box::new(s), rows))
            });
        } else if !self.lib.picks.hide_feed
            && let Some((key, (studio, id, _))) = self
                .lib
                .interests
                .follows()
                .into_iter()
                .find(|(key, _)| due(key))
        {
            let request = next_request_id();
            self.picks.pending = Some(request);
            let root = self.root.clone();
            self.work(ctx, move || {
                let rows = if key.starts_with("voice:") {
                    catalog::credits::new_roles(&root, id).map(|data| {
                        catalog::credits::array(&data["edges"])
                            .iter()
                            .filter_map(|e| {
                                if e["node"]["isAdult"] != false {
                                    return None;
                                }
                                Some((catalog::parse(&e["node"])?, "Voice actor".to_owned()))
                            })
                            .collect()
                    })
                } else {
                    catalog::credits::works(&root, studio, id, 1).map(|page| page.titles)
                };
                Msg::Picks(request, Reply::Creator(key, rows))
            });
        }
    }
    pub(super) fn receive_picks(&mut self, request: u64, reply: Reply) {
        if self.picks.pending != Some(request) {
            return;
        }
        self.picks.pending = None;
        if self.lib.private {
            return;
        }
        // A saved search may have been replaced under the same name.
        let key = match &reply {
            Reply::Search(s, _) if self.lib.picks.searches.contains(s) => {
                format!("{PIN}{}", s.name)
            }
            Reply::Creator(key, _)
                if self.lib.interests.follows().iter().any(|(k, _)| k == key) =>
            {
                key.clone()
            }
            _ => return,
        };
        self.picks.refresh_at = now() + 4;
        // Retry transient failures sooner. A failed refresh must not
        // evict the previous set of titles or suppress the feed for an hour.
        if matches!(&reply, Reply::Search(_, Err(_)) | Reply::Creator(_, Err(_))) {
            self.picks.checked.insert(key, now().saturating_sub(3300));
        } else {
            self.picks.checked.insert(key, now());
        }
        match reply {
            Reply::Search(s, Ok(rows)) => {
                self.picks.public.insert(s.name, Arc::new(rows));
            }
            Reply::Creator(key, Ok(rows)) => {
                self.picks.feed.insert(key, rows);
            }
            _ => {}
        }
        self.picks.invalidate();
    }

    fn candidates(&self) -> impl Iterator<Item = &Anime> {
        self.trending
            .iter()
            .chain(self.results.iter())
            .chain(self.shelves.values().flat_map(|v| v.iter()))
            .chain(self.picks.public.values().flat_map(|v| v.iter()))
    }
    fn rebuild_picks(&mut self) {
        let fingerprint = (
            self.shelf_revision,
            self.shelves.len(),
            self.trending.len(),
            self.lib.show_adult,
        );
        if self.picks.fingerprint == Some(fingerprint) {
            return;
        }
        let mut rows = vec![];
        let mut reasons = HashMap::new();
        if self.lib.picks.suggestions {
            let mut favorites = self
                .lib
                .entries
                .values()
                .filter(|e| e.favorite && visible(&self.lib, &e.anime))
                .map(|e| &e.anime)
                .collect::<Vec<_>>();
            if favorites.is_empty() {
                favorites.extend(
                    self.lib
                        .entries
                        .values()
                        .filter(|e| {
                            e.progress > 0 && e.status != "DROPPED" && visible(&self.lib, &e.anime)
                        })
                        .take(25)
                        .map(|e| &e.anime),
                );
            }
            let mut used = HashSet::new();
            let mut candidates = self
                .candidates()
                .filter(|a| {
                    suggest(&self.lib, a)
                        && used.insert(a.id)
                        && !self
                            .lib
                            .entries
                            .get(&a.id)
                            .is_some_and(|e| e.favorite || e.progress > 0)
                })
                .filter_map(|a| reason(a, &favorites).map(|(n, r)| (n, a, r)))
                .collect::<Vec<_>>();
            candidates.sort_by_key(|(n, a, _)| (std::cmp::Reverse((*n, a.score)), a.id));
            let titles = candidates
                .into_iter()
                .take(36)
                .map(|(_, a, r)| {
                    reasons.insert((REASONS.to_owned(), a.id), r);
                    a.clone()
                })
                .collect::<Vec<_>>();
            if !titles.is_empty() {
                rows.push((REASONS.into(), Arc::new(titles)))
            }
        }
        if !self.lib.picks.hide_feed {
            let mut items = vec![];
            for (key, (_, _, name)) in self.lib.interests.follows() {
                if let Some(credits) = self.picks.feed.get(&key) {
                    for (a, role) in credits {
                        if !suggest(&self.lib, a) || items.iter().any(|v: &Anime| v.id == a.id) {
                            continue;
                        }
                        reasons.insert((FOLLOWING.into(), a.id), format!("{name} · {role}"));
                        items.push(a.clone());
                    }
                }
            }
            items.sort_by_key(|a| std::cmp::Reverse((a.year, a.id)));
            if !items.is_empty() {
                rows.push((FOLLOWING.into(), Arc::new(items)))
            }
        }
        for s in &self.lib.picks.searches {
            if s.pinned
                && let Some(found) = self.picks.public.get(&s.name)
            {
                let matches = found
                    .iter()
                    .filter(|a| s.matches(&self.lib, a))
                    .cloned()
                    .collect::<Vec<_>>();
                if !matches.is_empty() {
                    rows.push((format!("{PIN}{}", s.name), Arc::new(matches)))
                }
            }
        }
        self.picks.rows = rows;
        self.picks.reasons = reasons;
        self.picks.fingerprint = Some(fingerprint);
    }
    pub(super) fn personal_shelves(&mut self, ui: &mut Ui) -> bool {
        if self.lib.private {
            return false;
        }
        self.update_picks(ui.ctx());
        self.rebuild_picks();
        if self.picks.refresh_at > now() {
            ui.ctx().request_repaint_after(Duration::from_secs(5));
        }
        for (name, items) in self.picks.rows.clone() {
            self.cards(ui, &items, &name, false);
        }
        !self.picks.rows.is_empty()
    }

    fn tonight(&mut self) -> Arc<Vec<(Anime, Fit)>> {
        let time = now();
        let minutes = self.picks.budget;
        let strict = self.picks.strict;
        if let Some(cache) = &self.picks.tonight
            && cache.minutes == minutes
            && cache.strict == strict
            && time.saturating_sub(cache.checked) < 60
        {
            return cache.rows.clone();
        }
        let mut seen = HashSet::new();
        let mut results = self
            .lib
            .entries
            .values()
            .filter(|e| !e.status.is_empty() || e.favorite || e.updated > 0)
            .map(|e| &e.anime)
            .chain(self.candidates())
            .filter(|a| seen.insert(a.id))
            .filter_map(|a| fits(&self.lib, a, minutes, strict, time).map(|fit| (a, fit)))
            .collect::<Vec<_>>();
        results.sort_by_key(|(a, fit)| {
            (
                !self.lib.entries.contains_key(&a.id),
                fit.estimate,
                std::cmp::Reverse(fit.seconds as u32),
                a.id,
            )
        });
        let rows = Arc::new(
            results
                .into_iter()
                .take(40)
                .map(|(a, f)| (a.clone(), f))
                .collect::<Vec<_>>(),
        );
        self.picks.tonight = Some(Tonight {
            minutes,
            strict,
            checked: time,
            rows: rows.clone(),
        });
        rows
    }

    pub(super) fn picks_panel(&mut self, ui: &mut Ui) -> bool {
        if self.lib.private {
            return true;
        }
        if panels::tabs(
            ui,
            &mut self.picks.tab,
            &["Tonight", "Reruns", "Searches", "Suggestions", "Following"],
        ) && self.picks.tab == 1
            && self.picks.lineup.is_empty()
        {
            self.reshuffle();
        }
        let tab = self.picks.tab;
        match tab {
            0 => {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    for m in [15, 30, 60, 90, 120] {
                        if library_tools::filter(
                            ui,
                            &format!("{m} min"),
                            None,
                            m == self.picks.budget,
                        )
                        .clicked()
                        {
                            self.picks.budget = m;
                        }
                    }
                    dialogs::switch_response(ui, "Exact times only", &mut self.picks.strict)
                        .on_hover_text("Exclude estimated run times.");
                });
            }
            1 => {
                if !self.can_use_queue() {
                    caption(ui, "Leave Watch together to play reruns.");
                    return false;
                }
                if self.rerun_controls(ui) {
                    return true;
                }
            }
            2 if self.page == "Browse" => self.save_search_controls(ui),
            2 => {}
            3 => {
                if dialogs::switch(
                    ui,
                    "Show suggestions on Home",
                    &mut self.lib.picks.suggestions,
                ) {
                    self.picks.invalidate();
                    self.dirty = true;
                }
            }
            _ => {
                let mut show = !self.lib.picks.hide_feed;
                if dialogs::switch(ui, "Show new credits on Home", &mut show) {
                    self.lib.picks.hide_feed = !show;
                    self.dirty = true;
                    self.picks.invalidate();
                }
            }
        }
        let key = (
            tab,
            self.picks.budget,
            self.picks.strict,
            egui::Id::new(&self.picks.filter),
        );
        panels::body(ui, key, |ui| {
            ui.spacing_mut().item_spacing = vec2(8., 3.);
            match tab {
                0 => self.tonight_rows(ui),
                1 => {
                    self.rerun_rows(ui);
                    false
                }
                2 => self.saved_rows(ui),
                3 => self.suggestion_rows(ui),
                _ => {
                    self.following_rows(ui);
                    false
                }
            }
        })
    }

    fn tonight_rows(&mut self, ui: &mut Ui) -> bool {
        let visible = self.tonight();
        for (a, fit) in visible.iter() {
            let label = if a.format == "MOVIE" {
                "Film".to_owned()
            } else if fit.last == fit.first {
                format!("Episode {}", fit.first)
            } else {
                format!("Episodes {}–{}", fit.first, fit.last)
            };
            let prefix = if fit.estimate { "About " } else { "" };
            let speed = if fit.speed == 1. {
                String::new()
            } else {
                format!(" · {}×", fit.speed)
            };
            let minutes = (fit.seconds / 60.).ceil() as u32;
            let time = format!("{prefix}{minutes} min");
            if self.poster_choice(
                ui,
                a,
                &format!("{label}{speed}"),
                false,
                panels::RowEnd::Time {
                    text: &time,
                    estimate: fit.estimate,
                },
            ) {
                self.select(a.clone());
                self.from_shelf = false;
                self.jump_to_story(fit.first);
                return true;
            }
        }
        if visible.is_empty() {
            library_tools::empty(
                ui,
                "Changelog",
                "No titles fit",
                if self.picks.strict {
                    "Turn off Exact times only to include estimates."
                } else {
                    "Try a longer time."
                },
            );
        }
        false
    }

    fn rerun_controls(&mut self, ui: &mut Ui) -> bool {
        let lib = &self.lib;
        self.picks.lineup.retain(|(id, n)| {
            lib.entries
                .get(id)
                .is_some_and(|e| visible(lib, &e.anime) && e.is_watched(*n))
        });
        let width = ui.available_width();
        let field_width = if width >= 418. { width - 225. } else { width };
        let play = ui
            .horizontal_wrapped(|ui| {
                let edited =
                    panels::filter(ui, &mut self.picks.filter, "Title or genre", field_width)
                        .changed();
                let shuffle = if width >= 240. {
                    panels::action(ui, "Dice", "Reshuffle", false)
                } else {
                    chrome::square_sized(ui, "Dice", "Reshuffle", true, 32.)
                };
                if shuffle.clicked() || edited {
                    self.reshuffle();
                }
                ui.add_enabled_ui(!self.picks.lineup.is_empty(), |ui| {
                    panels::action(ui, "Player", "Play reruns", true)
                        .on_hover_text("Reruns keep your progress and watch time.")
                        .clicked()
                })
                .inner
            })
            .inner;
        if play {
            self.picks.next = self.picks.lineup.clone().into();
            self.dialog = None;
            self.play_rerun(ui.ctx());
        }
        play
    }

    fn rerun_rows(&mut self, ui: &mut Ui) {
        if self.picks.lineup.is_empty() {
            library_tools::empty(
                ui,
                "Dice",
                "No reruns found",
                if self.picks.filter.is_empty() {
                    "Reruns use episodes you have watched."
                } else {
                    "Try another title or genre."
                },
            );
        }
        let mut remove = None;
        for (i, (id, n)) in self.picks.lineup.clone().into_iter().enumerate() {
            let Some(e) = self.lib.entries.get(&id) else {
                continue;
            };
            let anime = e.anime.clone();
            let detail = if e.anime.format == "MOVIE" {
                if e.anime.year > 0 {
                    format!("Film · {}", e.anime.year)
                } else {
                    "Film".into()
                }
            } else if self.lib.episode_names
                && let Some(name) = self.episode_title(id, n)
            {
                format!("Episode {n} · {name}")
            } else {
                format!("Episode {n}")
            };
            ui.push_id((id, n), |ui| {
                ui.horizontal(|ui| {
                    let poster = listing(ui, &anime.title, &detail, false);
                    if ui.is_rect_visible(poster) {
                        ui.painter()
                            .rect_filled(poster, 3., ui.visuals().panel_fill);
                        self.poster(ui, &anime, poster, 1.);
                    }
                    if chrome::square_sized(ui, "Close", "Remove from lineup", true, 30.).clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            self.picks.lineup.remove(i);
        }
    }

    fn save_search_controls(&mut self, ui: &mut Ui) {
        heading(ui, "Save this search");
        caption(ui, self.current_search().summary());
        ui.horizontal_wrapped(|ui| {
            let width = ui.available_width();
            let field = ui.add(chrome::input(
                egui::TextEdit::singleline(&mut self.picks.name)
                    .char_limit(40)
                    .hint_text(RichText::new("Search name").weak())
                    .margin(egui::Margin::symmetric(10, 8))
                    .desired_width(if width >= 275. { width - 150. } else { width }),
            ));
            field.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search name")
            });
            let s = self.current_search();
            let duplicate = self
                .lib
                .picks
                .searches
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&s.name));
            let full = self.lib.picks.searches.len() >= 20;
            let allowed = !s.name.is_empty() && !full && !duplicate;
            let pin = ui
                .add_enabled_ui(allowed, |ui| {
                    panels::action(ui, "Home", "Pin to Home", true).clicked()
                })
                .inner;
            if allowed
                && (pin || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                self.picks
                    .public
                    .insert(s.name.clone(), self.results.clone());
                self.picks.checked.remove(&format!("{PIN}{}", s.name));
                self.lib.picks.searches.push(s);
                self.picks.name.clear();
                self.picks.invalidate();
                self.dirty = true;
            } else if full || duplicate {
                ui.end_row();
                caption(
                    ui,
                    if full {
                        "Remove a saved search to add another."
                    } else {
                        "This name is in use."
                    },
                );
            }
        });
        if !self.lib.picks.searches.is_empty() {
            ui.separator();
        }
    }

    fn saved_rows(&mut self, ui: &mut Ui) -> bool {
        let mut selected = None;
        let mut remove = None;
        if self.lib.picks.searches.is_empty() && self.page != "Browse" {
            library_tools::empty(
                ui,
                "Search",
                "No saved searches",
                "Save a search from Browse to see it here.",
            );
        }
        for (i, s) in self.lib.picks.searches.iter_mut().enumerate() {
            ui.push_id(egui::Id::new(&s.name), |ui| {
                ui.horizontal(|ui| {
                    if title_area(ui, 121., |ui| choice(ui, &s.name, &s.summary())) {
                        selected = Some(s.clone());
                    }
                    if dialogs::switch_response(ui, "Home", &mut s.pinned)
                        .on_hover_text("Show on Home")
                        .changed()
                    {
                        self.dirty = true;
                        self.picks.invalidate();
                    }
                    if chrome::square_sized(ui, "Close", "Remove search", true, 30.).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            let removed = self.lib.picks.searches.remove(i);
            self.picks.public.remove(&removed.name);
            self.picks.checked.remove(&format!("{PIN}{}", removed.name));
            self.picks.invalidate();
            self.dirty = true;
        }
        if let Some(s) = selected {
            self.use_search(&s, ui.ctx());
            return true;
        }
        false
    }

    fn suggestion_rows(&mut self, ui: &mut Ui) -> bool {
        if self.lib.picks.suggestions {
            self.rebuild_picks();
            if let Some((_, items)) = self
                .picks
                .rows
                .iter()
                .find(|(name, _)| name == REASONS)
                .cloned()
            {
                let shared = items
                    .first()
                    .and_then(|a| self.picks.caption(REASONS, a.id))
                    .filter(|reason| {
                        items.len() > 1
                            && items
                                .iter()
                                .skip(1)
                                .all(|a| self.picks.caption(REASONS, a.id).as_ref() == Some(reason))
                    });
                if let Some(label) = &shared {
                    ui.add_space(5.);
                    heading(ui, label);
                }
                for a in items.iter() {
                    let detail = if shared.is_some() {
                        discover::title_details(a)
                    } else {
                        self.picks.caption(REASONS, a.id).unwrap_or_default()
                    };
                    let open = ui
                        .push_id(a.id, |ui| {
                            ui.horizontal(|ui| {
                                let open =
                                    title_area(ui, 38., |ui| self.title_choice(ui, a, &detail));
                                if chrome::square_sized(ui, "Close", "Not interested", true, 30.)
                                    .clicked()
                                {
                                    self.hide_suggestion(a);
                                }
                                open
                            })
                            .inner
                        })
                        .inner;
                    if open {
                        self.select(a.clone());
                        self.from_shelf = false;
                        return true;
                    }
                }
            } else {
                library_tools::empty(
                    ui,
                    "Favorite",
                    "No suggestions yet",
                    "Watch a title or add a favorite.",
                );
            }
        }
        if !self.lib.interests.exclude.is_empty() {
            if self.lib.picks.suggestions {
                ui.add_space(8.);
                ui.separator();
            }
            heading(ui, "Hidden titles");
            let mut remove = None;
            for (&id, name) in &self.lib.interests.exclude {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 62.).max(1.);
                    ui.add_sized(vec2(width, 32.), egui::Label::new(name).truncate())
                        .on_hover_text(name);
                    if chrome::quiet_button(ui, "Restore", false) {
                        remove = Some(id);
                    }
                });
            }
            if let Some(id) = remove {
                self.lib.interests.exclude.remove(&id);
                self.picks.invalidate();
                self.dirty = true;
            }
        }
        false
    }

    fn following_rows(&mut self, ui: &mut Ui) {
        let follows = self.lib.interests.follows();
        if follows.is_empty() {
            library_tools::empty(
                ui,
                "Account",
                "No creators followed",
                "Follow people and studios in Cast and extras.",
            );
        }
        for (key, (studio, _, name)) in follows {
            ui.push_id(&key, |ui| {
                ui.horizontal(|ui| {
                    let role = self
                        .lib
                        .interests
                        .follow_role(&key)
                        .filter(|r| !r.is_empty())
                        .unwrap_or(if studio { "Studio" } else { "Staff" });
                    let portrait = listing(ui, &name, role, true);
                    if ui.is_rect_visible(portrait) {
                        self.follow_portrait(ui, &key, portrait);
                    }
                    if chrome::quiet_button(ui, "Unfollow", false) {
                        self.lib.interests.unfollow(&key);
                        self.picks.feed.remove(&key);
                        self.picks.invalidate();
                        self.dirty = true;
                    }
                });
            });
        }
    }
    fn reshuffle(&mut self) {
        let query = self.picks.filter.trim().to_lowercase();
        let time = now();
        let mut titles = self
            .lib
            .entries
            .values()
            .filter(|e| {
                let a = &e.anime;
                (e.progress > 0 || !e.watched.is_empty())
                    && visible(&self.lib, a)
                    && (query.is_empty()
                        || a.title.to_lowercase().contains(&query)
                        || a.aliases
                            .iter()
                            .chain(&a.genres)
                            .any(|g| g.to_lowercase().contains(&query)))
            })
            .collect::<Vec<_>>();
        const LIMIT: usize = 8;
        let pick = |len: usize| {
            let mut bytes = [0; 4];
            let _ = getrandom::fill(&mut bytes);
            u32::from_le_bytes(bytes) as usize % len
        };
        // Draw titles before episodes so a long series cannot dominate the lineup.
        let mut shows = Vec::new();
        while !titles.is_empty() && shows.len() < LIMIT {
            let e = titles.swap_remove(pick(titles.len()));
            let a = &e.anime;
            let max = a.episode_total().unwrap_or(10000).min(10000);
            let episodes = (1..=e.progress.min(max))
                .chain(
                    e.watched
                        .iter()
                        .copied()
                        .filter(|&n| n > e.progress && n <= max),
                )
                .filter(|&n| !a.upcoming(n, time))
                .collect::<Vec<_>>();
            if !episodes.is_empty() {
                shows.push((a.id, episodes));
            }
        }
        let lineup = &mut self.picks.lineup;
        lineup.clear();
        while !shows.is_empty() && lineup.len() < LIMIT {
            for (id, eps) in &mut shows {
                let n = eps.swap_remove(pick(eps.len()));
                lineup.push((*id, n));
                if lineup.len() == LIMIT {
                    break;
                }
            }
            shows.retain(|(_, eps)| !eps.is_empty());
        }
    }
    pub(super) fn rerun_next(&self, item: &Item) -> Option<bool> {
        if let Item::Series(a, n) = item
            && self.picks.playing == Some((a.id, *n))
            && self.personal.replaying_episode(a.id, *n)
        {
            Some(!self.picks.next.is_empty())
        } else {
            None
        }
    }
    pub(super) fn play_rerun(&mut self, ctx: &Context) {
        if self.can_use_queue() {
            while let Some((id, n)) = self.picks.next.pop_front() {
                if let Some(e) = self.lib.entries.get(&id)
                    && visible(&self.lib, &e.anime)
                    && e.is_watched(n)
                {
                    let a = e.anime.clone();
                    self.picks.playing = Some((id, n));
                    self.replay_episode(ctx, &a, n, 0);
                    return;
                }
            }
        }
        self.picks.clear_session();
        self.stop();
        self.torrent = None;
    }
}
