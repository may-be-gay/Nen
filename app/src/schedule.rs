//! Local airing calendar. Only an explicit reminder can start a release check.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

#[path = "schedule/calendar.rs"]
mod calendar;
#[path = "schedule/view.rs"]
mod view;
pub(super) use view::year_of;

const DAY: u64 = 86_400;
const MAX_AGE: u64 = 180 * DAY;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Airing {
    media_id: u64,
    episode: u32,
    airing_at: u64,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    #[default]
    Episode,
    Dub,
    Both,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Episode => "New episodes",
            Self::Dub => "English dubs",
            Self::Both => "Episodes and English dubs",
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
struct Observation {
    aired: u64,
    checked: u64,
    episode: bool,
    dub: bool,
    dub_at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Reminder {
    anime: Anime,
    since: u64,
    kind: Kind,
    // Retain recent air times through restarts and across slow dub releases.
    recent: BTreeMap<u32, Observation>,
}

impl Reminder {
    pub(super) fn for_sync(&self) -> Self {
        Self {
            anime: super::profile_sync::portable_title(&self.anime),
            since: self.since,
            kind: self.kind,
            recent: BTreeMap::new(),
        }
    }

    pub(super) fn apply_sync(&mut self, other: Self, id: u64) {
        if self.anime.id != id {
            self.anime = super::profile_sync::portable_title(&other.anime);
            self.anime.id = id;
        }
        self.kind = other.kind;
        self.since = other.since;
    }

    fn pending(&self, item: Observation) -> bool {
        (self.kind != Kind::Dub && !item.episode) || (self.kind != Kind::Episode && !item.dub)
    }

    fn track(&mut self, rows: &[Airing], time: u64) -> bool {
        let before = self.recent.len();
        self.recent
            .retain(|_, item| time.saturating_sub(item.aired) < MAX_AGE);
        let mut changed = before != self.recent.len();
        for row in rows {
            if row.media_id != self.anime.id
                || row.episode == 0
                || row.airing_at < self.since
                || time.saturating_sub(row.airing_at) >= MAX_AGE
            {
                continue;
            }
            let item = self.recent.entry(row.episode).or_default();
            if row.airing_at != item.aired {
                item.aired = row.airing_at;
                changed = true;
            }
        }
        changed
    }

    fn due(&self, lib: &Library, ep: u32, item: Observation, time: u64) -> bool {
        let Some(age) = time.checked_sub(item.aired) else {
            return false;
        };
        // A newly aired episode can arrive minutes late. If we already found a
        // release and only the dub is missing, slow down the listing checks.
        let retry = if age < 3 * 3600 && !item.episode {
            30 * 60
        } else if age < DAY {
            6 * 3600
        } else if age > 42 * DAY {
            7 * DAY
        } else {
            DAY
        };
        age < MAX_AGE
            && item.aired >= self.since
            && self.pending(item)
            && !lib
                .entries
                .get(&self.anime.id)
                .is_some_and(|e| e.is_watched(ep))
            && (item.checked == 0 || time.saturating_sub(item.checked) >= retry)
    }
}

#[derive(Default)]
struct Cached {
    attempted: u64,
    failed: bool,
    rows: Vec<Airing>,
}

#[derive(Clone)]
struct Alert {
    id: u64,
    episodes: Vec<u32>,
    dub: bool,
}

// Half-open interval of local days. Calendar queries and background
// reminders use separate caches so browsing last year cannot trigger an alert.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    first: u64,
    end: u64,
}

impl Span {
    fn contains(self, day: u64) -> bool {
        (self.first..self.end).contains(&day)
    }
}

enum Reply {
    Calendar(Vec<u64>, Result<Vec<Airing>>),
    Browse(Span, Vec<u64>, Result<Vec<Airing>>),
    Release(Airing, Result<Vec<Release>>),
    Sequel(FollowCheck, Result<Anime>),
    Season(availability::Check, Result<(Anime, Vec<Release>)>),
}

struct Worker {
    browse: Option<Span>,
    receive: mpsc::Receiver<Reply>,
    canceled: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct State {
    cache: BTreeMap<u64, Cached>,
    pages: BTreeMap<Span, BTreeMap<u64, Cached>>,
    visible_span: Option<Span>,
    display: Option<Arc<view::CalendarData>>,
    anchor: Option<u64>,
    annual: bool,
    weekly: bool,
    export: HashSet<(u64, u32, bool)>,
    follows_loaded: bool,
    pending_follow: Option<FollowCheck>,
    next_follow: u64,
    last_follow: BTreeMap<(u64, u64), u64>,
    pub(super) notice_target: Option<(String, u64, u32)>,
    selected: Option<u64>,
    reminders: bool,
    alerts: VecDeque<Alert>,
    worker: Option<Worker>,
    next_poll: u64,
    next_check: u64,
    refresh_at: u64,
    visible: bool,
    last_frame: Option<u64>,
}

impl State {
    pub(super) fn view_kind(&self) -> (bool, bool, bool) {
        (self.annual, self.weekly, self.reminders)
    }

    pub(super) fn invalidate(&mut self) {
        self.display = None;
    }

    pub(super) fn today(&mut self) {
        self.anchor = None;
        self.selected = None;
        self.annual = false;
        self.weekly = false;
        self.reminders = false;
    }

    fn covering(&self, span: Span, id: u64) -> impl Iterator<Item = &Cached> {
        self.pages
            .iter()
            .filter(move |(s, _)| s.first <= span.first && s.end >= span.end)
            .filter_map(move |(_, page)| page.get(&id))
    }

    fn for_span(&self, span: Span, id: u64) -> Option<&Cached> {
        self.covering(span, id)
            .max_by_key(|c| (!c.failed, c.attempted, !c.rows.is_empty()))
    }
}

fn public(lib: &Library, a: &Anime) -> bool {
    (1..=i32::MAX as u64).contains(&a.id)
        && (lib.show_adult || (!a.adult && !lib.entries.get(&a.id).is_some_and(|e| e.anime.adult)))
}

fn airings(a: &Anime, cache: Option<&Cached>, reminder: Option<&Reminder>) -> Vec<Airing> {
    let mut rows = cache.map(|cached| cached.rows.clone()).unwrap_or_default();
    if let Some(reminder) = reminder
        && cache.is_none_or(|c| c.failed)
    {
        for (&episode, item) in &reminder.recent {
            if !rows.iter().any(|r| r.episode == episode) {
                rows.push(Airing {
                    media_id: a.id,
                    episode,
                    airing_at: item.aired,
                });
            }
        }
    }
    let fallback = [
        (a.next_episode, a.next_airing),
        a.last_airing.unwrap_or_default(),
    ];
    for (episode, airing_at) in fallback {
        if episode > 0 && airing_at > 0 && !rows.iter().any(|r| r.episode == episode) {
            rows.push(Airing {
                media_id: a.id,
                episode,
                airing_at,
            });
        }
    }
    rows
}

fn confirmed(lib: &Library, airing: Airing, mut rows: Vec<Release>) -> (bool, bool) {
    let policy = lib.source_policy(airing.media_id, airing.episode);
    policy.filter(&mut rows);
    let mut available = false;
    for row in rows {
        if row.usable(&lib.qualities)
            && policy.allows(&row.hash)
            && row.advertises_episode(airing.episode)
        {
            available = true;
            // Rank 1 includes "dual audio", which does not specify the languages.
            if row.audio.rank("eng") == 0
                && lib.availability.compatible_audio(
                    airing.media_id,
                    airing.episode,
                    &row.hash,
                    "English",
                )
            {
                return (true, true);
            }
        }
    }
    (available, false)
}

impl App {
    pub(super) fn can_remind(&self, a: &Anime) -> bool {
        !self.lib.private
            && public(&self.lib, a)
            && (self.lib.reminders.contains_key(&a.id)
                || matches!(a.airing_status.as_str(), "RELEASING" | "NOT_YET_RELEASED")
                || a.next_airing > now()
                || self
                    .schedule
                    .cache
                    .get(&a.id)
                    .is_some_and(|cache| cache.rows.iter().any(|r| r.airing_at > now())))
    }

    pub(super) fn reminder_label(&self, a: &Anime) -> &'static str {
        if self.lib.reminders.contains_key(&a.id) {
            "Turn off reminders"
        } else {
            "Remind me"
        }
    }

    pub(super) fn toggle_reminder(&mut self, a: &Anime) {
        let kind = if self.lib.audio_for(a.id) == "eng" {
            Kind::Dub
        } else {
            Kind::Episode
        };
        self.set_reminder(a, (!self.lib.reminders.contains_key(&a.id)).then_some(kind));
    }

    fn set_reminder(&mut self, a: &Anime, kind: Option<Kind>) {
        if !self.can_remind(a) {
            return;
        }
        self.schedule.alerts.retain(|alert| alert.id != a.id);
        if let Some(kind) = kind {
            let reminder = self.lib.reminders.entry(a.id).or_insert_with(|| {
                let mut anime = a.clone();
                anime.description.clear();
                // Keep the season information that release matching needs.
                for (_, related) in &mut anime.related {
                    related.description.clear();
                    related.related.clear();
                }
                Reminder {
                    anime,
                    kind,
                    since: now(),
                    ..Default::default()
                }
            });
            reminder.kind = kind;
            self.notice = format!("{} · Manage reminders in Lists > Calendar.", kind.label());
        } else {
            self.lib.reminders.remove(&a.id);
            self.notice = "Reminders off.".into();
        }
        self.schedule.next_poll = 0;
        self.dirty = true;
    }

    fn followed(&self, include_lists: bool) -> BTreeMap<u64, &Anime> {
        let mut shows = BTreeMap::new();
        if include_lists {
            for entry in self.lib.entries.values() {
                if public(&self.lib, &entry.anime)
                    && (matches!(entry.status.as_str(), "CURRENT" | "REPEATING" | "PLANNING")
                        || entry.favorite)
                {
                    shows.insert(entry.anime.id, &entry.anime);
                }
            }
        }
        if !self.lib.private {
            for reminder in self.lib.reminders.values() {
                if public(&self.lib, &reminder.anime) {
                    shows.entry(reminder.anime.id).or_insert(&reminder.anime);
                }
            }
        }
        if !self.lib.private && include_lists {
            for a in self.lib.interests.announcements.values() {
                if public(&self.lib, a) {
                    shows.entry(a.id).or_insert(a);
                }
            }
        }
        for a in self.trending.iter() {
            if let std::collections::btree_map::Entry::Occupied(mut show) = shows.entry(a.id) {
                if !public(&self.lib, a) {
                    show.remove();
                } else if !a.airing_status.is_empty() {
                    show.insert(a);
                }
            }
        }
        shows
    }

    pub(super) fn refresh_season(&mut self) {
        self.schedule.next_poll = 0;
    }

    fn accept_release(&mut self, airing: Airing, rows: Result<Vec<Release>>, time: u64) {
        let id = airing.media_id;
        let ep = airing.episode;
        let Some(reminder) = self.lib.reminders.get(&id) else {
            return;
        };
        let Some(&item) = reminder.recent.get(&ep) else {
            return;
        };
        if self.lib.private
            || !public(&self.lib, &reminder.anime)
            || item.aired != airing.airing_at
            || !reminder.due(&self.lib, ep, item, time)
        {
            return;
        }
        let rows = rows.unwrap_or_default();
        let mut released = vec![];
        let mut dubs = vec![];
        let mut changed = vec![];
        for (&n, &old) in &reminder.recent {
            if n != ep
                && (old.aired > time
                    || old.aired < reminder.since
                    || self.lib.entries.get(&id).is_some_and(|e| e.is_watched(n)))
            {
                continue;
            }
            let (episode, dub) = if n == ep {
                confirmed(&self.lib, airing, rows.clone())
            } else {
                (false, false)
            };
            let mut listing = episode;
            let mut english = dub;
            let policy = self.lib.source_policy(id, n);
            for r in &rows {
                if r.usable(&self.lib.qualities)
                    && policy.accepts(r)
                    && policy.allows(&r.hash)
                    && r.advertised_pack().is_some_and(|range| range.contains(&n))
                {
                    listing = true;
                    english |= r.audio.rank("eng") == 0
                        && self
                            .lib
                            .availability
                            .compatible_audio(id, n, &r.hash, "English");
                }
            }
            if n != ep && !listing {
                continue;
            }
            if reminder.kind != Kind::Episode && english && !old.dub {
                dubs.push(n)
            } else if reminder.kind != Kind::Dub && listing && !old.episode {
                released.push(n)
            }
            changed.push((
                n,
                Observation {
                    checked: if n == ep { time } else { old.checked },
                    episode: old.episode || listing,
                    dub: old.dub || english,
                    dub_at: if english && !old.dub {
                        time
                    } else {
                        old.dub_at
                    },
                    ..old
                },
            ));
        }
        if let Some(r) = self.lib.reminders.get_mut(&id) {
            r.recent.extend(changed);
        }
        self.dirty = true;
        self.schedule.invalidate();
        for (episodes, dub) in [(released, false), (dubs, true)] {
            if episodes.is_empty() {
                continue;
            }
            self.schedule.alerts.push_back(Alert { id, episodes, dub });
            if self.in_tray() && self.schedule.alerts.len() == 1 {
                crate::tray::episode_alert(self.parent);
            }
        }
    }

    pub(super) fn open_alert(&mut self) {
        if let Some((_, id, n)) = self.schedule.notice_target.take()
            && !self.lib.private
            && let Some(r) = self.lib.reminders.get(&id)
            && public(&self.lib, &r.anime)
        {
            self.select(r.anime.clone());
            self.from_shelf = false;
            self.jump_to_story(n);
        }
    }

    fn deliver_alert(&mut self) {
        if self.playing.is_some()
            || self.in_tray()
            || self.dialog.is_some()
            || !self.notice.is_empty()
            || self.toast.is_some()
        {
            return;
        }
        while let Some(alert) = self.schedule.alerts.pop_front() {
            let Some(r) = self
                .lib
                .reminders
                .get(&alert.id)
                .filter(|r| public(&self.lib, &r.anime))
            else {
                continue;
            };
            let eps = alert
                .episodes
                .into_iter()
                .filter(|n| {
                    !self
                        .lib
                        .entries
                        .get(&alert.id)
                        .is_some_and(|e| e.is_watched(*n))
                })
                .collect::<Vec<_>>();
            let Some(&first) = eps.first() else { continue };
            let kind = if alert.dub {
                "English dub listed"
            } else {
                "New release"
            };
            let label = if eps.len() == 1 {
                "Episode"
            } else {
                "Episodes"
            };
            self.notice = format!(
                "{} · {label} {} · {kind}",
                r.anime.title,
                availability::ranges(eps)
            );
            self.schedule.notice_target = Some((self.notice.clone(), alert.id, first));
            break;
        }
    }

    pub(super) fn follow_action(&self, a: &Anime) -> Option<(&'static str, &'static str, bool)> {
        if self.lib.private || !followable(&self.lib, a) {
            return None;
        }
        if self.lib.interests.sequels.contains_key(&a.id) {
            Some(("Mute bell", "Unfollow sequels", false))
        } else {
            Some(("Bell", "Follow sequels", true))
        }
    }

    pub(super) fn set_following(&mut self, a: &Anime, enabled: bool) {
        if self.lib.private || enabled && !followable(&self.lib, a) {
            return;
        }
        if self
            .schedule
            .pending_follow
            .is_some_and(|check| check.root == a.id)
        {
            self.schedule.pending_follow = None;
        }
        self.schedule
            .last_follow
            .retain(|&(root, _), _| root != a.id);
        if enabled {
            let mut series = a.clone();
            series.related.retain(|(k, _)| k != FOLLOW_LINK);
            update_chain(&mut series, None);
            if chain(&series).next().is_some() {
                self.schedule.last_follow.insert((a.id, a.id), now());
            }
            self.lib.interests.sequels.insert(a.id, series);
        } else {
            self.lib.interests.sequels.remove(&a.id);
        }
        self.rebuild_announcements();
        self.dirty = true;
        self.schedule.next_poll = 0;
    }

    // Older profiles mixed direct AniList relations and later seasons under
    // SEQUEL. Multiple such links are ambiguous. Verify the root again before
    // following any of them. Never remove the user's follow preference.
    fn restore_follows(&mut self, time: u64) {
        if self.schedule.follows_loaded || self.lib.private {
            return;
        }
        self.schedule.follows_loaded = true;
        for (&root, series) in &mut self.lib.interests.sequels {
            if root != series.id {
                continue;
            }
            self.dirty |= update_chain(series, None);
            // A stored path needs only its latest season checked on startup.
            if let Some(last) = chain(series).next_back() {
                for id in std::iter::once(root).chain(chain(series).map(|a| a.id)) {
                    if id != last.id {
                        self.schedule.last_follow.insert((root, id), time);
                    }
                }
            }
        }
        self.rebuild_announcements();
    }

    fn rebuild_announcements(&mut self) {
        let mut titles = BTreeMap::new();
        for (&root, series) in &self.lib.interests.sequels {
            if root != series.id || !followable(&self.lib, series) {
                continue;
            }
            for a in chain(series).take_while(|a| followable(&self.lib, a)) {
                if matches!(
                    a.airing_status.as_str(),
                    "RELEASING" | "NOT_YET_RELEASED" | "HIATUS"
                ) {
                    titles.entry(a.id).or_insert_with(|| a.clone());
                }
            }
        }
        self.dirty |= self.lib.interests.announcements.keys().ne(titles.keys());
        self.lib.interests.announcements = titles;
        self.schedule.invalidate();
    }

    fn next_follow(&mut self, time: u64) -> Option<FollowCheck> {
        if self.lib.private || time < self.schedule.next_follow {
            return None;
        }
        for (&root, series) in &self.lib.interests.sequels {
            if root != series.id || !followable(&self.lib, series) {
                continue;
            }
            // Check the newest season first. Older links only need an
            // occasional refresh in case AniList corrected a relation.
            let last = chain(series)
                .take_while(|a| followable(&self.lib, a))
                .last()
                .unwrap_or(series);
            let candidates = std::iter::once(last)
                .chain(std::iter::once(series))
                .chain(chain(series).take_while(|a| followable(&self.lib, a)));
            for a in candidates {
                let key = (root, a.id);
                let ttl = if a.id == last.id || a.airing_status != "FINISHED" {
                    6 * 3600
                } else {
                    DAY
                };
                if self
                    .schedule
                    .last_follow
                    .get(&key)
                    .is_some_and(|&t| time.saturating_sub(t) < ttl)
                {
                    continue;
                }
                self.schedule.last_follow.insert(key, time);
                self.schedule.next_follow = time.saturating_add(60);
                let check = FollowCheck {
                    root,
                    id: a.id,
                    started: time,
                };
                self.schedule.pending_follow = Some(check);
                return Some(check);
            }
        }
        None
    }

    fn receive_sequel(&mut self, check: FollowCheck, result: Result<Anime>) {
        if self.schedule.pending_follow != Some(check) {
            return;
        }
        self.schedule.pending_follow = None;
        if let Ok(title) = result
            && title.id == check.id
        {
            self.accept_sequel(check.root, title);
        }
    }

    fn accept_sequel(&mut self, root: u64, title: Anime) {
        if self.lib.private || !followable(&self.lib, &title) {
            return;
        }
        let contains = |series: &Anime| {
            std::iter::once(series)
                .chain(chain(series))
                .any(|a| a.id == title.id && (a.mal == 0 || title.mal == 0 || a.mal == title.mal))
        };
        let Some(series) = self.lib.interests.sequels.get(&root) else {
            return;
        };
        if series.id != root || !contains(series) {
            return;
        }
        // A season can belong to several followed paths. Apply corrections to
        // all of them together so a stale path cannot restore an old notice.
        let checked = self.schedule.last_follow.get(&(root, title.id)).copied();
        for (&other, series) in &mut self.lib.interests.sequels {
            if other != series.id || !contains(series) {
                continue;
            }
            update_chain(series, Some(title.clone()));
            if let Some(time) = checked {
                self.schedule.last_follow.insert((other, title.id), time);
            }
        }
        self.rebuild_announcements();
        self.dirty = true;
    }
}

// Only the follow preference holds these links. Catalog titles and the
// calendar keep their ordinary AniList relationships.
const FOLLOW_LINK: &str = "NEN_SEASON";
const MAX_SEASONS: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FollowCheck {
    root: u64,
    id: u64,
    started: u64,
}

fn followable(lib: &Library, a: &Anime) -> bool {
    (1..=i32::MAX as u64).contains(&a.id)
        && !a.adult
        && !a.catalog_only
        && !lib.entries.get(&a.id).is_some_and(|e| e.anime.adult)
}

fn chain(series: &Anime) -> impl DoubleEndedIterator<Item = &Anime> {
    series
        .related
        .iter()
        .filter(|(k, _)| k == FOLLOW_LINK)
        .map(|(_, a)| a)
}

fn valid_season(a: &Anime) -> bool {
    (1..=i32::MAX as u64).contains(&a.id)
        && !a.adult
        && !a.catalog_only
        && matches!(a.format.as_str(), "TV" | "ONA" | "TV_SHORT")
}

fn unique_sequel(a: &Anime) -> Option<&Anime> {
    let mut choices = a
        .related
        .iter()
        .filter(|(kind, b)| kind == "SEQUEL" && valid_season(b))
        .map(|(_, b)| b);
    let next = choices.next()?;
    (next.id != a.id && choices.all(|b| b.id == next.id)).then_some(next)
}

fn season_snapshot(a: &Anime) -> Anime {
    let mut title = a.clone();
    title.related.clear();
    title.description.clear();
    title
}

// Retain a verified suffix only while its previous link still points to
// the same title. An absent, ambiguous or circular link ends the path.
fn update_chain(series: &mut Anime, fresh: Option<Anime>) -> bool {
    let mut path: Vec<_> = series
        .related
        .extract_if(.., |(k, _)| k == FOLLOW_LINK)
        .map(|(_, a)| a)
        .collect();
    let old_ids = path.iter().map(|a| a.id).collect::<Vec<_>>();
    let mut prefix = 0;
    let next = unique_sequel(fresh.as_ref().unwrap_or(series)).map(season_snapshot);
    let refreshed = fresh.is_some();
    if let Some(mut a) = fresh {
        if a.id == series.id {
            a.related.retain(|(k, _)| k != FOLLOW_LINK);
            *series = a;
        } else if let Some(i) = path.iter().position(|old| old.id == a.id) {
            a.related.clear();
            a.description.clear();
            path[i] = a;
            prefix = i + 1;
        }
    }
    if path.get(prefix).map(|a| a.id) != next.as_ref().map(|a| a.id) {
        path.truncate(prefix);
        path.extend(next);
    } else if refreshed
        && let Some(next) = next
        && !next.airing_status.is_empty()
    {
        // A relation has status but lacks a full season's release dates.
        path[prefix].airing_status = next.airing_status;
    }
    let mut seen = HashSet::from([series.id]);
    let links = path
        .into_iter()
        .take(MAX_SEASONS)
        .take_while(|a| valid_season(a) && seen.insert(a.id))
        .map(|a| (FOLLOW_LINK.to_owned(), a));
    series.related.extend(links);
    old_ids.into_iter().ne(chain(series).map(|a| a.id))
}
