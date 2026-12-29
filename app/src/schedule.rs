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
const MAX_AGE: u64 = 42 * DAY;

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

#[derive(Clone, Copy)]
struct Alert {
    id: u64,
    ep: u32,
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
    pub(super) fn view_kind(&self) -> (bool, bool) {
        (self.annual, self.reminders)
    }

    pub(super) fn invalidate(&mut self) {
        self.display = None;
    }

    pub(super) fn today(&mut self) {
        self.anchor = None;
        self.selected = None;
        self.annual = false;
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
        if row.usable(&lib.qualities) && row.advertises_episode(airing.episode) {
            available = true;
            // Rank 1 includes "dual audio", which does not specify the languages.
            if row.audio.rank("eng") == 0 {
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
        let (available, dubbed) = rows
            .map(|r| confirmed(&self.lib, airing, r))
            .unwrap_or_default();
        let episode = reminder.kind != Kind::Dub && available && !item.episode;
        let dub = reminder.kind != Kind::Episode && dubbed && !item.dub;
        self.lib.reminders.get_mut(&id).unwrap().recent.insert(
            ep,
            Observation {
                checked: time,
                episode: item.episode || available,
                dub: item.dub || dubbed,
                ..item
            },
        );
        self.dirty = true;
        if episode || dub {
            self.schedule.alerts.push_back(Alert { id, ep, dub });
            if self.in_tray() && self.schedule.alerts.len() == 1 {
                crate::tray::episode_alert(self.parent);
            }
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
            if let Some(r) = self.lib.reminders.get(&alert.id)
                && public(&self.lib, &r.anime)
                && !self
                    .lib
                    .entries
                    .get(&alert.id)
                    .is_some_and(|e| e.is_watched(alert.ep))
            {
                let message = if alert.dub {
                    "English dub available"
                } else {
                    "New release"
                };
                self.notice = format!("{} · Episode {} · {message}", r.anime.title, alert.ep);
                break;
            }
        }
    }
}
