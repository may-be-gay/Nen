use super::wire::{INVALID, valid_name};
use crate::{
    app::{
        personal::{Moment, Video},
        picks::Preferences,
        schedule::Reminder,
    },
    catalog::Result,
    edits::{Cuts, History},
    library::{Anime, Entry, Library, PersonalNote, ProfilePicture, WatchRun},
    options::{Choices, Options},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const DEFAULT_GROUPS: [bool; 5] = [true, true, true, true, false];

pub(crate) fn cover(raw: &str) -> String {
    if raw.starts_with("https://s4.anilist.co/file/")
        || raw.starts_with("https://cdn.myanimelist.net/images/")
    {
        raw.to_string()
    } else {
        String::new()
    }
}

pub(crate) fn portable_title(a: &Anime) -> Anime {
    Anime {
        id: a.id,
        catalog_only: true,
        title: a.title.clone(),
        adult: a.adult,
        original: a.original,
        year: a.year,
        format: a.format.clone(),
        episodes: a.episodes,
        total_known: a.episode_total().is_some(),
        cover: cover(&a.cover),
        ..Default::default()
    }
}

// Allow-list fields in both directions. A new library field never gets
// uploaded or applied as a setting until it has an explicit mapping.
macro_rules! portable {
    ($name:ident, $src:ty, $($field:ident:$ty:ty),+ $(,)?) => {
        #[derive(Clone,Serialize,Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $name { $( $field:$ty, )+ }
        impl $name {
            fn capture(src:&$src) -> Self { Self { $( $field:src.$field.clone(), )+ } }
            fn apply(&self, dst:&mut $src) { $( dst.$field.clone_from(&self.$field); )+ }
        }
    }
}

portable!(Progress, Entry,
    status:String, progress:u32, repeat:u32, count_updated:u64, episode:u32,
    started:u64, completed:Option<u64>, history:Vec<WatchRun>, manual:BTreeSet<u32>,
    episode_updated:BTreeMap<u32,u64>, watched_at:BTreeMap<u32,u64>,
    watched:BTreeSet<u32>, hidden_continue:bool, positions:BTreeMap<u32,f64>,
    durations:BTreeMap<u32,f64>, edits:History, updated:u64,
);
portable!(Playback, Library,
    audio:String, subtitle_language:String, subtitle_size:u8, subtitle_scale:Option<u16>,
    subtitle_delay:f64, subtitle_position:u8, subtitle_colour:[u8;3], subtitle_outline:[u8;3],
    subtitle_shadow:bool, episode_names:bool, blur_unwatched:bool, spoiler_protection:bool,
    auto_next:bool, skip_themes:bool, skip_recaps:bool, skip_filler:BTreeSet<u64>,
    preferred_edits:BTreeSet<u64>,
);
portable!(Player, Options,
    resume_seconds:u16, captions_mute:bool, captions_replay:bool, audio_description:bool,
    descriptive_captions:bool, pair_subtitles:bool, story_prompt:bool,
    per_anime:Option<bool>, global:Choices, one_pace:Cuts,
);
portable!(Layout, Library,
    shelves:Vec<String>, hidden:Vec<String>, list_order:Vec<String>,
    hidden_lists:Vec<String>, compact:bool, picks:Preferences,
);

// mpv can put the full path of an external subtitle in its track title.
// Keep the language, track type and index usable on the other computer.
fn portable_track(text: &str) -> Option<String> {
    if text.len() > 4096 {
        return None;
    }
    if let Ok(Value::Object(mut info)) = serde_json::from_str(text) {
        info.retain(|field, value| match field.as_str() {
            "index" => value.is_u64(),
            "lang" | "kind" | "title" => value
                .as_str()
                .is_some_and(|s| !s.contains(['/', '\\']) && !s.chars().any(char::is_control)),
            _ => false,
        });
        return (!info.is_empty()).then(|| Value::Object(info).to_string());
    }
    (text.len() <= 32 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .then(|| text.to_owned())
}

fn portable_choices(source: &Choices) -> Choices {
    let mut choices = source.clone();
    choices.audio = source.audio.as_deref().and_then(portable_track);
    choices.subtitle = source.subtitle.as_deref().and_then(portable_track);
    choices.audio_pairs.retain(|lang, choice| {
        if lang.is_empty() || lang.len() > 32 || lang.contains(['/', '\\']) {
            return false;
        }
        let Some(track) = portable_track(choice) else {
            return false;
        };
        *choice = track;
        true
    });
    choices
}

fn valid_choices(c: &Choices) -> bool {
    c.speed.is_none_or(|v| (0.25..=100.).contains(&v))
        && c.delay.is_none_or(|v| (-3600.0..=3600.0).contains(&v))
        && c.position.is_none_or(|v| v <= 100)
        && c.size.is_none_or(|v| (50..=250).contains(&v))
        && c.audio_pairs.len() <= 64
        && *c == portable_choices(c)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub name: String,
    pub avatar: ProfilePicture,
    pub groups: [bool; 5],
    // Display metadata is independent of the watch record. Refreshing a
    // poster on one device must never create a playback conflict.
    titles: BTreeMap<u64, Anime>,
    progress: BTreeMap<u64, Progress>,
    #[serde(default)]
    time: Time,
    notes: BTreeMap<String, PersonalNote>,
    moments: Vec<Moment>,
    lists: Vec<String>,
    memberships: BTreeMap<u64, Vec<String>>,
    favorites: BTreeMap<u64, bool>,
    queue: Vec<Video>,
    reminders: BTreeMap<u64, Reminder>,
    playback: Option<Playback>,
    player: Option<Player>,
    audio: BTreeMap<u64, String>,
    series: BTreeMap<u64, Choices>,
    layout: Option<Layout>,
}

// Month and title -> credited milliseconds per device. Only attributed
// playback is portable. Local videos and unassigned time stay on this PC.
type Time = BTreeMap<String, BTreeMap<String, u64>>;

fn time_key(key: &str) -> Option<(u32, u64)> {
    let (month, id) = key.split_once(':')?;
    let month: u32 = month.parse().ok()?;
    let id: u64 = id.parse().ok()?;
    ((197001..=999912).contains(&month)
        && (1..=12).contains(&(month % 100))
        && id > 0
        && key == format!("{month}:{id}"))
    .then_some((month, id))
}

fn total(amounts: &BTreeMap<impl Ord, u64>) -> u64 {
    amounts.values().copied().fold(0, u64::saturating_add)
}

fn capture_time(lib: &Library, base: Option<&Snapshot>, device: &str) -> Time {
    let mut time = Time::new();
    for (month, titles) in &lib.title_millis {
        for (&id, &millis) in titles {
            if millis == 0 || id == 0 {
                continue;
            }
            let key = format!("{month}:{id}");
            let mut parts = base
                .and_then(|b| b.time.get(&key))
                .cloned()
                .unwrap_or_default();
            let previous = total(&parts);
            if millis < previous {
                parts = BTreeMap::from([(device.to_owned(), millis)]);
            } else if millis > previous {
                *parts.entry(device.to_owned()).or_default() += millis - previous;
            }
            time.insert(key, parts);
        }
    }
    time
}

fn apply_time(lib: &mut Library, time: &Time) -> Result<()> {
    let mut months = BTreeMap::<u32, BTreeMap<u64, u64>>::new();
    for (key, parts) in time {
        let (month, id) = time_key(key).ok_or(INVALID)?;
        months.entry(month).or_default().insert(id, total(parts));
    }
    for (&month, titles) in &lib.title_millis {
        if let Some(ms) = lib.watch_millis.get_mut(&month) {
            *ms = ms.saturating_sub(total(titles));
        }
    }
    for (&month, titles) in &months {
        let ms = lib.watch_millis.entry(month).or_default();
        *ms = ms.saturating_add(total(titles));
    }
    lib.watch_millis.retain(|_, ms| *ms > 0);
    lib.title_millis = months;
    Ok(())
}

fn has_progress(e: &Entry) -> bool {
    // A tracker can supply a count without any local playback dates. Carry
    // that count as saved, without inventing individual watch sessions.
    e.progress != 0
        || e.repeat != 0
        || !e.status.is_empty()
        || e.started != 0
        || e.count_updated != 0
        || !e.episode_updated.is_empty()
        || !e.watched_at.is_empty()
        || !e.watched.is_empty()
        || !e.manual.is_empty()
        || !e.positions.is_empty()
        || !e.edits.empty()
        || !e.history.is_empty()
        || e.hidden_continue
}

fn sync_rows<T: Clone>(local: &mut Vec<T>, remote: &[T], portable: impl Fn(&T) -> bool) {
    // Local files keep their relative positions even if the queue changes.
    let mut incoming = remote.iter();
    local.retain_mut(|item| {
        if !portable(item) {
            return true;
        }
        if let Some(replacement) = incoming.next() {
            item.clone_from(replacement);
            true
        } else {
            false
        }
    });
    local.extend(incoming.cloned());
}

impl Snapshot {
    pub fn capture(
        lib: &Library,
        name: String,
        avatar: ProfilePicture,
        groups: [bool; 5],
        base: Option<&Self>,
        device: &str,
    ) -> Self {
        let [watch, notes, lists, playback, layout] = groups;
        let mut s = Self {
            name,
            avatar,
            groups,
            titles: BTreeMap::new(),
            progress: BTreeMap::new(),
            time: if watch {
                capture_time(lib, base, device)
            } else {
                Time::new()
            },
            notes: if notes {
                lib.notes.clone()
            } else {
                BTreeMap::new()
            },
            moments: if notes {
                lib.moments
                    .iter()
                    .filter(|m| m.portable())
                    .map(Moment::for_sync)
                    .collect()
            } else {
                vec![]
            },
            lists: if lists { lib.lists.clone() } else { vec![] },
            memberships: BTreeMap::new(),
            favorites: BTreeMap::new(),
            queue: if lists {
                lib.solo_queue
                    .iter()
                    .filter(|v| v.portable())
                    .map(Video::for_sync)
                    .collect()
            } else {
                vec![]
            },
            reminders: if lists {
                lib.reminders
                    .iter()
                    .map(|(&id, r)| (id, r.for_sync()))
                    .collect()
            } else {
                BTreeMap::new()
            },
            playback: playback.then(|| Playback::capture(lib)),
            player: playback.then(|| {
                let mut player = Player::capture(&lib.player);
                player.global = portable_choices(&lib.player.global);
                player
            }),
            audio: if playback {
                lib.series_audio.clone()
            } else {
                BTreeMap::new()
            },
            series: if playback {
                lib.player
                    .series
                    .iter()
                    .map(|(&id, c)| (id, portable_choices(c)))
                    .collect()
            } else {
                BTreeMap::new()
            },
            layout: layout.then(|| Layout::capture(lib)),
        };
        for (&id, e) in &lib.entries {
            if id == 0 || e.anime.id != id {
                continue;
            }
            if watch && has_progress(e) {
                s.progress.insert(id, Progress::capture(e));
            }
            if lists && e.favorite {
                s.favorites.insert(id, true);
            }
            if lists && !e.lists.is_empty() {
                s.memberships.insert(id, e.lists.clone());
            }
            if s.needs_title(id) {
                let a = base.and_then(|b| b.titles.get(&id)).unwrap_or(&e.anime);
                s.titles.insert(id, portable_title(a));
            }
        }
        s
    }
    fn needs_title(&self, id: u64) -> bool {
        self.progress.contains_key(&id)
            || self.favorites.contains_key(&id)
            || self.memberships.contains_key(&id)
    }
    pub fn blank() -> Self {
        Self::capture(
            &Library::default(),
            "Local".into(),
            ProfilePicture::Automatic,
            [false; 5],
            None,
            "",
        )
    }
    pub fn take_groups(&mut self, other: &Self, selected: [bool; 5]) {
        macro_rules! copy {
            ($n:literal,$($field:ident),+) => {
                if selected[$n] {
                    self.groups[$n]=other.groups[$n];
                    $( self.$field.clone_from(&other.$field); )+
                }
            }
        }
        copy!(0, progress, time);
        copy!(1, notes, moments);
        copy!(2, lists, memberships, favorites, queue, reminders);
        copy!(3, playback, player, audio, series);
        copy!(4, layout);
        if selected[0] || selected[2] {
            self.titles = self
                .titles
                .iter()
                .chain(other.titles.iter())
                .filter(|(id, _)| self.needs_title(**id))
                .map(|(&id, a)| (id, a.clone()))
                .collect();
        }
    }
    pub fn validate(&self) -> Result<()> {
        let [watch, notes, lists, playback, layout] = self.groups;
        if !valid_name(&self.name)
            || (!watch && !(self.progress.is_empty() && self.time.is_empty()))
            || self.time.iter().any(|(k, v)| {
                time_key(k).is_none()
                    || v.is_empty()
                    || v.iter().any(|(id, ms)| id.len() != 43 || *ms == 0)
            })
            || (!notes && !(self.notes.is_empty() && self.moments.is_empty()))
            || (!lists
                && !(self.lists.is_empty()
                    && self.memberships.is_empty()
                    && self.favorites.is_empty()
                    && self.queue.is_empty()
                    && self.reminders.is_empty()))
            || playback != self.playback.is_some()
            || playback != self.player.is_some()
            || self.playback.as_ref().is_some_and(|p| {
                !(-3600.0..=3600.0).contains(&p.subtitle_delay)
                    || p.subtitle_position > 100
                    || p.subtitle_scale.is_some_and(|n| !(50..=250).contains(&n))
            })
            || self
                .player
                .as_ref()
                .is_some_and(|p| p.resume_seconds > 60 || !valid_choices(&p.global))
            || self.series.values().any(|c| !valid_choices(c))
            || layout != self.layout.is_some()
            || (!playback && !(self.audio.is_empty() && self.series.is_empty()))
            || self.queue.iter().any(|v| !v.portable())
            || self.moments.iter().any(|m| !m.portable())
            || self
                .titles
                .iter()
                .any(|(&id, a)| id == 0 || a.id != id || !self.needs_title(id))
            || self
                .progress
                .keys()
                .chain(self.memberships.keys())
                .chain(self.favorites.keys())
                .any(|id| !self.titles.contains_key(id))
            || self.progress.values().any(|p| {
                p.progress > 100_000
                    || p.episode > 100_001
                    || !p.edits.pending.is_subset(&p.watched)
                    || p.watched
                        .iter()
                        .chain(&p.manual)
                        .chain(p.positions.keys())
                        .chain(p.durations.keys())
                        .chain(p.episode_updated.keys())
                        .chain(p.watched_at.keys())
                        .any(|&n| n > 100_000)
                    || p.positions
                        .values()
                        .chain(p.durations.values())
                        .any(|s| !s.is_finite() || *s < 0.)
            })
        {
            return Err(INVALID.into());
        }
        Ok(())
    }
    pub fn apply(
        &self,
        lib: &mut Library,
        before: Option<&Self>,
        enabled: [bool; 5],
    ) -> Result<()> {
        self.validate()?;
        if (0..5).any(|i| self.groups[i] && !enabled[i]) {
            let mut selected = self.clone();
            selected.take_groups(&Self::blank(), enabled.map(|b| !b));
            return selected.apply(lib, before, enabled);
        }
        let [watch, notes, lists, _, _] = self.groups;
        if watch {
            apply_time(lib, &self.time)?;
        }
        for (&id, a) in &self.titles {
            lib.entries.entry(id).or_insert_with(|| Entry {
                anime: portable_title(a),
                ..Default::default()
            });
        }
        for (&id, e) in &mut lib.entries {
            if watch
                && (self.progress.contains_key(&id)
                    || before.is_some_and(|b| b.progress.contains_key(&id)))
            {
                let previous = (e.status.clone(), e.progress, e.repeat);
                let incoming = self.progress.get(&id);
                // A device without a filler guide can send a new completion
                // without changing the count. Loading labels here must not
                // authorize that completion on this device's tracker.
                let pending = incoming.is_some_and(|p| !p.watched.is_subset(&e.watched));
                e.local_pending.retain(|n| {
                    incoming.is_some_and(|p| {
                        p.watched.contains(n) && p.watched_at.get(n) == e.watched_at.get(n)
                    })
                });
                if let Some(p) = incoming {
                    p.apply(e);
                    if e.edit_progress_protected() {
                        e.restore_edit_progress();
                    }
                } else {
                    Progress::capture(&Entry::default()).apply(e);
                }
                let new = (e.status.clone(), e.progress, e.repeat);
                if previous != new || pending {
                    e.device_progress = Some(new);
                }
            }
            if lists {
                let favorite = self.favorites.contains_key(&id);
                if e.favorite != favorite {
                    e.favorite = favorite;
                    e.device_favorite = true;
                }
                e.lists = self.memberships.get(&id).cloned().unwrap_or_default();
            }
        }
        if notes {
            lib.notes.clone_from(&self.notes);
            let rows: Vec<_> = self.moments.iter().map(Moment::for_sync).collect();
            sync_rows(&mut lib.moments, &rows, Moment::portable);
        }
        if lists {
            lib.lists.clone_from(&self.lists);
            let rows: Vec<_> = self.queue.iter().map(Video::for_sync).collect();
            sync_rows(&mut lib.solo_queue, &rows, Video::portable);
            lib.reminders
                .retain(|id, _| self.reminders.contains_key(id));
            for (&id, r) in &self.reminders {
                lib.reminders
                    .entry(id)
                    .or_default()
                    .apply_sync(r.clone(), id);
            }
        }
        if let (Some(playback), Some(player)) = (&self.playback, &self.player) {
            playback.apply(lib);
            let previous = std::mem::take(&mut lib.player.global);
            player.apply(&mut lib.player);
            if player.global == portable_choices(&previous) {
                lib.player.global = previous;
            }
            lib.series_audio.clone_from(&self.audio);
            lib.player
                .series
                .retain(|id, _| self.series.contains_key(id));
            for (&id, choice) in &self.series {
                if lib
                    .player
                    .series
                    .get(&id)
                    .is_none_or(|c| portable_choices(c) != *choice)
                {
                    lib.player.series.insert(id, choice.clone());
                }
            }
        }
        if let Some(layout) = &self.layout {
            layout.apply(lib);
        }
        Ok(())
    }
    pub fn same(&self, other: &Self) -> bool {
        // The portable maps have stable ordering. Avoid allocating a full
        // JSON object tree for every episode on routine saves.
        serde_json::to_vec(self).is_ok_and(|a| serde_json::to_vec(other).is_ok_and(|b| a == b))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Choice {
    Local,
    Remote,
    Both,
}

pub(super) struct Conflict {
    pub title: String,
    pub local: String,
    pub remote: String,
    pub both: bool,
    pub choice: Option<Choice>,
}

fn edit_label(id: u64, key: &str) -> String {
    crate::edits::lookup(id, key)
        .map(|edit| edit.label(false))
        .unwrap_or_else(|| key.replace('-', " "))
}

fn progress_detail(id: u64, v: &Value) -> String {
    let mut text =
        crate::app::accounts::status_label(v["status"].as_str().unwrap_or_default()).to_owned();
    let count = v["progress"].as_u64().unwrap_or_default();
    if count != 0 {
        text.push_str(&format!(" · {count} watched"));
    }
    if let Some(n) = v["repeat"].as_u64().filter(|n| *n > 0) {
        text.push_str(&format!(
            " · {n} {}",
            if n == 1 { "rewatch" } else { "rewatches" }
        ));
    }
    let n = v["episode"].as_u64().unwrap_or_default();
    let last = v["edits"]["last"].as_str().unwrap_or_default();
    let edit = &v["edits"]["records"][last];
    let from_edit = edit["updated"].as_u64().unwrap_or(0)
        > v["episode_updated"][n.to_string()].as_u64().unwrap_or(0);
    // Tracker imports can point at the next episode without a resume point.
    let (label, position) = if from_edit {
        (edit_label(id, last), edit["position"].as_f64())
    } else {
        (
            format!("Episode {n}"),
            v["positions"][n.to_string()].as_f64(),
        )
    };
    if let Some(seconds) = position.filter(|p| *p >= 1. && (from_edit || n > 0)) {
        text.push_str(&format!(" · {label} · {}", crate::app::stamp(seconds)));
    } else if from_edit && edit["watched"] == true {
        text.push_str(&format!(" · {label}"));
    } else if let Some(last) = v["watched"]
        .as_array()
        .and_then(|rows| rows.last())
        .and_then(Value::as_u64)
        && last > count
    {
        text.push_str(&format!(" · Episode {last} pending"));
    }
    text
}

fn video_detail(row: &Value) -> String {
    let video = row.get("video").unwrap_or(row);
    let mut text = video["title"].as_str().unwrap_or("Video").to_owned();
    let key = &video["key"];
    if let Some(n) = key["Episode"][1].as_u64() {
        text.push_str(&format!(" · Episode {n}"));
    } else if let (Some(id), Some(edit)) = (key["Edit"][0].as_u64(), key["Edit"][1].as_str()) {
        text.push_str(&format!(" · {}", edit_label(id, edit)));
    }
    for field in ["millis", "end_ms"] {
        if let Some(ms) = row[field].as_u64() {
            text.push_str(if field == "millis" { " · " } else { "–" });
            text.push_str(&crate::app::stamp(ms as f64 / 1000.));
        }
    }
    if let Some(note) = row["text"].as_str().filter(|s| !s.trim().is_empty()) {
        text.push_str(&format!(" · {note}"));
    }
    text
}

fn preview(group: &str, key: &str, value: Option<&Value>, other: Option<&Value>) -> String {
    if group == "progress"
        && let Some(row) = value
    {
        return progress_detail(key.parse().unwrap_or_default(), row);
    }
    // Show the first difference even when two long queues start the same way.
    if matches!(group, "queue" | "moments")
        && let Some(rows) = value.and_then(Value::as_array)
    {
        let before = other
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let index = rows.iter().zip(before).take_while(|(a, b)| a == b).count();
        return match rows.get(index) {
            Some(row) if rows.len() == 1 => video_detail(row),
            Some(row) => format!("{} of {} · {}", index + 1, rows.len(), video_detail(row)),
            None if rows.is_empty() => "Empty".into(),
            None => format!("Ends at {}", rows.len()),
        };
    }
    detail(group, value)
}

fn detail(group: &str, value: Option<&Value>) -> String {
    let Some(v) = value else {
        return "Removed".into();
    };
    match group {
        "notes" => v["text"].as_str().unwrap_or_default().to_string(),
        "avatar" => serde_json::from_value::<ProfilePicture>(v.clone())
            .map_or("Profile picture", ProfilePicture::label)
            .to_string(),
        "time" => {
            let ms = v
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(_, value)| value.as_u64())
                .fold(0, u64::saturating_add);
            format!(
                "{}:{:02}:{:02}",
                ms / 3600000,
                ms / 60000 % 60,
                ms / 1000 % 60
            )
        }
        _ => match v {
            Value::Null => "Default".into(),
            Value::Bool(value) => if *value { "On" } else { "Off" }.into(),
            Value::String(s) if s.is_empty() => "Default".into(),
            Value::String(s) => s.clone(),
            Value::Array(a) if a.is_empty() => "Empty".into(),
            Value::Array(a) => a
                .iter()
                .map(|v| {
                    if let Some(text) = v.as_str() {
                        return text.to_owned();
                    }
                    v.as_u64().map_or_else(|| "Item".into(), |n| n.to_string())
                })
                .collect::<Vec<_>>()
                .join(", "),
            Value::Object(_) if group == "reminders" => {
                v["kind"].as_str().unwrap_or("Reminder").into()
            }
            Value::Object(o) => o
                .iter()
                .filter(|(_, v)| !v.is_null() && **v != "" && !v.is_object())
                .map(|(k, v)| format!("{} · {}", k.replace('_', " "), detail("", Some(v))))
                .collect::<Vec<_>>()
                .join(", "),
            _ => v.to_string(),
        },
    }
}

fn conflict_title(group: &str, key: &str, v: &Value, here: &Snapshot, there: &Snapshot) -> String {
    // Edit IDs may contain a decimal episode number.
    if group == "notes" {
        let scope = match key.split_once(':') {
            None | Some((_, "0")) => "Personal note".to_string(),
            Some((id, part)) => match part.strip_prefix("edit:") {
                Some(edit) => edit_label(id.parse().unwrap_or_default(), edit),
                None => format!("Episode {part}"),
            },
        };
        return format!("{} · {scope}", v["title"].as_str().unwrap_or("Note"));
    }
    let (key, field) = key.split_once('.').unwrap_or((key, ""));
    let label = if field.is_empty() {
        group
    } else {
        field.rsplit('.').next().unwrap_or(field)
    };
    let label = match label {
        "speed" => "Playback speed".into(),
        "auto_next" => "Autoplay".into(),
        "time" => "Watch time".into(),
        "name" => "Profile name".into(),
        "avatar" => "Profile picture".into(),
        _ => {
            let mut text = label.replace('_', " ");
            if let Some(initial) = text.get_mut(..1) {
                initial.make_ascii_uppercase();
            }
            text
        }
    };
    let id = if group == "time" {
        time_key(key).map(|(_, id)| id)
    } else {
        key.parse().ok()
    };
    if let Some(id) = id {
        let title = here
            .titles
            .get(&id)
            .or_else(|| there.titles.get(&id))
            .map(|a| a.title.as_str())
            .or_else(|| v["anime"]["title"].as_str());
        let title = title
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Title {id}"));
        return format!("{title} · {label}");
    }
    label
}

// A setting on one PC should not undo a different preference on another.
// A whole group being enabled or removed is still an explicit decision.
fn preferences(
    key: &str,
    base: Option<&Value>,
    local: Option<&Value>,
    remote: Option<&Value>,
    choose: &mut impl FnMut(&str, Option<&Value>, Option<&Value>, Option<&Value>) -> Option<Value>,
) -> Option<Value> {
    if let (Some(Value::Object(b)), Some(Value::Object(h)), Some(Value::Object(t))) =
        (base, local, remote)
    {
        let mut values = serde_json::Map::new();
        for name in b
            .keys()
            .chain(h.keys())
            .chain(t.keys())
            .collect::<BTreeSet<_>>()
        {
            if let Some(v) = preferences(
                &format!("{key}.{name}"),
                b.get(name),
                h.get(name),
                t.get(name),
                choose,
            ) {
                values.insert(name.clone(), v);
            }
        }
        return Some(Value::Object(values));
    }
    choose(key, base, local, remote)
}

pub(super) struct Review {
    pub local: Snapshot,
    pub conflicts: Vec<Conflict>,
}

// Each note, title, list membership and per-show preference is independent.
// Keep all fields of a watch run together so a reset cannot inherit old times.
pub(super) fn merge(
    base: &Snapshot,
    here: &Snapshot,
    there: &Snapshot,
    choices: &[Conflict],
) -> Result<(Snapshot, Vec<Conflict>)> {
    if base.same(here) {
        return Ok((there.clone(), vec![]));
    }
    if base.same(there) || here.same(there) {
        return Ok((here.clone(), vec![]));
    }
    let (b, h, t) = (json!(base), json!(here), json!(there));
    let mut result = t.clone();
    let mut conflicts = Vec::new();
    let mut choose = |group: &str,
                      key: &str,
                      base: Option<&Value>,
                      local: Option<&Value>,
                      remote: Option<&Value>| {
        if local == base || local == remote {
            return remote.cloned();
        }
        if remote == base {
            return local.cloned();
        }
        let v = local.or(remote).unwrap_or(&Value::Null);
        let title = conflict_title(group, key, v, here, there);
        let both = group == "notes" && local.is_some() && remote.is_some();
        let choice = choices.get(conflicts.len()).and_then(|c| c.choice);
        conflicts.push(Conflict {
            title,
            local: preview(group, key, local, remote),
            remote: preview(group, key, remote, local),
            both,
            choice,
        });
        match choice {
            Some(Choice::Local) => local.cloned(),
            Some(Choice::Both) if both => {
                let mut note = v.clone();
                note["text"] = json!(format!(
                    "{}\n\n{}",
                    detail(group, local),
                    detail(group, remote)
                ));
                Some(note)
            }
            _ => remote.cloned(),
        }
    };
    for group in ["name", "avatar", "moments", "queue", "lists"] {
        result[group] =
            choose(group, "", b.get(group), h.get(group), t.get(group)).unwrap_or_default();
    }
    for group in ["playback", "player", "layout"] {
        result[group] = preferences(
            "",
            b.get(group),
            h.get(group),
            t.get(group),
            &mut |key, b, h, t| choose(group, key, b, h, t),
        )
        .unwrap_or_default();
    }
    for group in [
        "progress",
        "time",
        "notes",
        "memberships",
        "favorites",
        "reminders",
        "audio",
        "series",
    ] {
        let keys: BTreeSet<_> = [&b, &h, &t]
            .into_iter()
            .flat_map(|s| s[group].as_object().unwrap().keys())
            .collect();
        let mut values = serde_json::Map::new();
        for key in keys {
            // A retry of the same increment counts once. A reset on one side
            // and new playback on the other still require an explicit choice.
            if group == "time"
                && let (Some(left), Some(right)) = (here.time.get(key), there.time.get(key))
                && base.time.get(key).is_none_or(|old| {
                    old.iter().all(|(device, ms)| {
                        left.get(device) >= Some(ms) && right.get(device) >= Some(ms)
                    })
                })
            {
                let mut combined = left.clone();
                for (device, &ms) in right {
                    let value = combined.entry(device.clone()).or_default();
                    *value = (*value).max(ms);
                }
                values.insert(key.clone(), json!(combined));
                continue;
            }
            let (old, local, remote) = (b[group].get(key), h[group].get(key), t[group].get(key));
            let chosen = if group == "series" {
                preferences(key, old, local, remote, &mut |key, b, h, t| {
                    choose(group, key, b, h, t)
                })
            } else {
                choose(group, key, old, local, remote)
            };
            if let Some(value) = chosen {
                values.insert(key.clone(), value);
            }
        }
        result[group] = Value::Object(values);
    }
    let mut merged: Snapshot = serde_json::from_value(result).map_err(|_| INVALID)?;
    merged.groups = std::array::from_fn(|i| here.groups[i] || there.groups[i]);
    merged.titles = there
        .titles
        .iter()
        .chain(here.titles.iter())
        .filter(|(id, _)| merged.needs_title(**id))
        .map(|(&id, a)| (id, a.clone()))
        .collect();
    merged.validate()?;
    Ok((merged, conflicts))
}
