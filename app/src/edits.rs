//! Each edition keeps its own playhead and shares the TV list entry.
use crate::library::{Entry, EpisodeProgress, past_watch_threshold};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

pub const ONE_PIECE: u64 = 21;
pub const BLEACH: u64 = 269;

struct PaceEpisode {
    first: usize,
    last: usize,
    section_start: u32,
}

// One Pace sometimes moves part of a TV episode a few cuts later. A distant
// flashback is not another required part. Standard and extended share one row.
fn pace_guide() -> &'static BTreeMap<u32, PaceEpisode> {
    // Impel Down splits TV 446 across cuts 05, 08 and 09.
    const NEARBY_CUTS: usize = 3;
    static GUIDE: OnceLock<BTreeMap<u32, PaceEpisode>> = OnceLock::new();
    GUIDE.get_or_init(|| {
        let mut guide = BTreeMap::new();
        let mut start = None;
        for (i, row) in catalog(ONE_PIECE).iter().enumerate() {
            for &n in &row.episodes {
                let section_start = *start.get_or_insert(n);
                let tv = guide.entry(n).or_insert(PaceEpisode {
                    first: i,
                    last: i,
                    section_start,
                });
                if tv.section_start == section_start && i - tv.last <= NEARBY_CUTS {
                    tv.last = i;
                }
            }
            // A gap between unfinished arcs is not an editorial omission.
            if row.pause_after {
                start = None;
            }
        }
        guide
    })
}

fn after_gap(id: u64, next: u32) -> Option<u32> {
    if id == ONE_PIECE {
        let (&n, tv) = pace_guide().range(next..).next()?;
        return (tv.section_start <= next && n > next).then_some(n);
    }
    if id != BLEACH {
        return None;
    }
    // Concentrated Bleach skips only reviewed filler ranges. A future
    // catalog that adds coverage inside a gap must stop credit there.
    let &(_, end) = [(33, 33), (50, 50), (64, 108), (128, 137), (147, 149)]
        .iter()
        .find(|&&(a, b)| (a..=b).contains(&next))?;
    let gap = next..=end;
    if catalog(id)
        .iter()
        .any(|edit| edit.episodes.iter().any(|n| gap.contains(n)))
    {
        return None;
    }
    Some(end + 1)
}

pub fn name(id: u64) -> Option<&'static str> {
    match id {
        ONE_PIECE => Some("One Pace"),
        BLEACH => Some("Concentrated Bleach"),
        _ => None,
    }
}

#[derive(Clone, Deserialize, Debug)]
pub struct Edit {
    pub id: String,
    pub arc: String,
    pub number: String,
    pub title: String,
    pub seconds: u32,
    // TV footage in this cut, in ascending episode order.
    pub episodes: Vec<u32>,
    pub still: Option<String>,
    pub sources: Vec<String>,
    // Reviewed release hash and Nyaa ID. Only One Pace can supply
    // metadata directly when there is no Nyaa mirror.
    pub release: Option<(String, Option<u64>)>,
    #[serde(default)]
    pub pause_after: bool,
    #[serde(skip)]
    pub extended: Option<Box<Edit>>,
    #[serde(skip)]
    standard_seconds: Option<u32>,
}

// A release changes the media, never the episode's place in the guide.
#[derive(Deserialize)]
struct Listing {
    #[serde(flatten)]
    standard: Edit,
    extended: Option<Extended>,
}

#[derive(Deserialize)]
struct Extended {
    seconds: u32,
    sources: Vec<String>,
    release: (String, Option<u64>),
}

impl Listing {
    fn into_edit(self) -> Edit {
        let mut row = self.standard;
        if let Some(cut) = self.extended {
            row.extended = Some(Box::new(Edit {
                id: format!("{}-extended", row.id),
                standard_seconds: Some(row.seconds),
                seconds: cut.seconds,
                sources: cut.sources,
                release: Some(cut.release),
                ..row.clone()
            }));
        }
        row
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cuts {
    pub extended: bool,
    overrides: BTreeSet<String>,
}

impl Cuts {
    pub fn is_default(&self) -> bool {
        !self.extended && self.overrides.is_empty()
    }

    pub fn set_default(&mut self, extended: bool) {
        self.extended = extended;
        self.overrides.clear();
    }

    pub fn select(&mut self, row: &Edit, extended: bool) {
        if row.extended.is_some() && extended != self.extended {
            self.overrides.insert(row.id.clone());
        } else {
            self.overrides.remove(&row.id);
        }
    }

    pub fn pick(&self, row: &'static Edit) -> &'static Edit {
        if let Some(cut) = row.extended.as_deref()
            && self.extended != self.overrides.contains(&row.id)
        {
            return cut;
        }
        row
    }
}

pub fn catalog(id: u64) -> &'static [Edit] {
    static PACE: OnceLock<Vec<Edit>> = OnceLock::new();
    static CONCENTRATED: OnceLock<Vec<Edit>> = OnceLock::new();
    let (cell, data) = match id {
        ONE_PIECE => (&PACE, include_str!("one_pace.json")),
        BLEACH => (&CONCENTRATED, include_str!("concentrated_bleach.json")),
        _ => return &[],
    };
    cell.get_or_init(|| {
        serde_json::from_str::<Vec<Listing>>(data)
            .expect("embedded edition catalog")
            .into_iter()
            .map(Listing::into_edit)
            .collect()
    })
}

// Restore the exact file in a queue, download or unfinished session, even
// when the viewer has since changed their preferred cut.
pub fn lookup(id: u64, key: &str) -> Option<&'static Edit> {
    catalog(id).iter().find_map(|row| row.version(key))
}

// Keep the editor's sequence, including prologues and interludes. TV
// numbers and the numeric part of a release name are not viewing order.
pub fn arcs(id: u64) -> impl Iterator<Item = &'static str> {
    let all = catalog(id);
    all.iter()
        .enumerate()
        .filter(move |(i, edit)| *i == 0 || all[i - 1].arc != edit.arc)
        .map(|(_, edit)| edit.arc.as_str())
}

pub fn arc_rows(id: u64, arc: Option<&str>) -> &'static [Edit] {
    arc_with_offset(id, arc).1
}

/// Keep each edit's position in the complete edition when filtering by arc.
pub fn arc_with_offset(id: u64, arc: Option<&str>) -> (usize, &'static [Edit]) {
    let all = catalog(id);
    let Some(arc) = arc else { return (0, all) };
    let Some(start) = all.iter().position(|edit| edit.arc == arc) else {
        return (0, &[]);
    };
    let rows = &all[start..];
    (start, &rows[..rows.partition_point(|edit| edit.arc == arc)])
}

impl Edit {
    fn version(&self, key: &str) -> Option<&Self> {
        if self.id == key {
            return Some(self);
        }
        self.extended.as_deref().filter(|cut| cut.id == key)
    }

    pub fn episode_id(&self) -> &str {
        self.id.strip_suffix("-extended").unwrap_or(&self.id)
    }

    fn cut_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.id.as_str())
            .chain(self.extended.as_ref().map(|cut| cut.id.as_str()))
            .chain(self.standard_seconds.map(|_| self.episode_id()))
    }

    pub fn note_key(&self, id: u64) -> String {
        format!("{id}:edit:{}", self.episode_id())
    }

    pub fn index(&self, id: u64) -> Option<usize> {
        catalog(id)
            .iter()
            .position(|e| e.version(&self.id).is_some())
    }
    pub fn next(&self, id: u64) -> Option<&'static Self> {
        if self.pause_after {
            return None;
        }
        catalog(id).get(self.index(id)? + 1)
    }
    pub fn release_number(&self) -> &str {
        // The editor publishes #0 between 35 and 36 as 35.5 (0).
        if self.id == "cb-0" {
            "35.5 (0)"
        } else {
            &self.number
        }
    }
    pub fn cut_suffix(&self) -> &'static str {
        if self.standard_seconds.is_some() {
            " · Extended cut"
        } else {
            ""
        }
    }
    pub fn label(&self, titles: bool) -> String {
        if matches!(
            self.id.as_str(),
            "one-piece-fan-letter-01" | "warship-island-01-april-fools-2025-01"
        ) {
            return self.arc.clone();
        }
        let number = self.release_number();
        let mut label = format!("{} {number}", self.arc);
        let title = self
            .title
            .strip_prefix("ROMANCE DAWN, ")
            .map_or(self.title.as_str(), |subtitle| subtitle.trim_matches('~'));
        if titles && !title.is_empty() && title != self.arc {
            label.push_str(" · ");
            label.push_str(title);
        }
        label.push_str(self.cut_suffix());
        label
    }
    pub fn coverage(&self) -> String {
        if self.episodes.is_empty() {
            return match self.id.as_str() {
                "romance-dawn-01" => "Prologue · Chapter 1",
                "long-ring-long-land-00" => "Intro · Chapter 303",
                "cb-27.5" => "Bonus scenes",
                _ => "Special",
            }
            .into();
        }
        let mut parts = vec![];
        let mut remaining = self.episodes.as_slice();
        while let Some(&first) = remaining.first() {
            let mut last = first;
            remaining = &remaining[1..];
            while remaining.first() == Some(&(last + 1)) {
                last += 1;
                remaining = &remaining[1..];
            }
            parts.push(if first == last {
                first.to_string()
            } else {
                format!("{first}–{last}")
            });
        }
        format!("TV {}", parts.join(", "))
    }
    // A preview may show an excerpt. It never grants tracking credit.
    pub fn preview_episode(&self) -> Option<u32> {
        match self.episode_id() {
            "romance-dawn-01" => Some(4),
            "long-ring-long-land-00" => Some(207),
            "warship-island-01-april-fools-2025-01" => Some(54),
            "cb-27.5" => Some(33),
            // Adjacent edits share footage. Use a different still for each.
            "loguetown-03" | "cb-27" | "cb-54" => self.episodes.get(1).copied(),
            _ => self.episodes.first().copied(),
        }
    }
    // Some project guides round to the nearest minute. Never credit a
    // different-length file just because a provider returned video data.
    pub fn matches_duration(&self, duration: f64) -> bool {
        let expected = f64::from(self.seconds);
        // Some cuts differ by less than a minute. Reject ambiguous runtimes.
        let other = self
            .standard_seconds
            .or_else(|| self.extended.as_ref().map(|e| e.seconds));
        let delta = (expected - duration).abs();
        duration.is_finite()
            && expected > 0.
            && duration > 0.
            && delta <= 65_f64.min(expected * 0.1)
            && other.is_none_or(|seconds| delta * 2. < f64::from(self.seconds.abs_diff(seconds)))
    }
    // mpv can close its pipe after the last frame, before sending end-file.
    pub fn at_last_frame(&self, position: f64, duration: f64) -> bool {
        self.matches_duration(duration) && (duration - position).abs() <= 0.05
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub records: BTreeMap<String, EpisodeProgress>,
    // Watched past the playback threshold. Keep the playhead and distinguish
    // this from reaching the end of the file for resume and downloads.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    seen: BTreeSet<String>,
    // TV credits waiting for a gap, backed by an edit alone.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) pending: BTreeSet<u32>,
    pub last: Option<String>,
    pub protected: bool,
}
impl History {
    pub fn empty(&self) -> bool {
        self.records.is_empty() && self.seen.is_empty() && !self.protected
    }
    pub fn watched_cut(&self, key: &str) -> bool {
        self.seen.contains(key) || self.records.get(key).is_some_and(|row| row.watched)
    }
    pub fn watched(&self, edit: &Edit) -> bool {
        edit.cut_ids().any(|key| self.watched_cut(key))
    }
    fn finished_at(&self, edit: &Edit) -> Option<u64> {
        edit.cut_ids()
            .filter_map(|key| self.records.get(key))
            .filter(|row| row.watched)
            .map(|row| row.updated)
            .max()
    }
    pub fn finished(&self, edit: &Edit) -> bool {
        self.finished_at(edit).is_some()
    }
    // A One Pace badge can be earned before the credits end. Check the
    // actual cut's saved position so a replay or an invalid file can't
    // restore a count that the viewer has reset.
    fn credit_at(&self, id: u64, edit: &Edit) -> Option<u64> {
        edit.cut_ids()
            .filter_map(|key| {
                let row = self.records.get(key)?;
                let complete = row.watched && row.position == 0.;
                let seen = id == ONE_PIECE
                    && self.watched_cut(key)
                    && row.position <= row.duration
                    && past_watch_threshold(row.position, row.duration)
                    && edit.version(key)?.matches_duration(row.duration);
                (complete || seen).then_some(row.updated)
            })
            .max()
    }

    fn covered_at(&self, id: u64, episode: u32) -> Option<u64> {
        let range = if id == ONE_PIECE {
            let tv = pace_guide().get(&episode)?;
            &catalog(id)[tv.first..=tv.last]
        } else {
            catalog(id)
        };
        let mut at = None;
        for part in range.iter().filter(|e| e.episodes.contains(&episode)) {
            let time = self
                .credit_at(id, part)
                .or_else(|| self.finished_at(part))?;
            at = Some(time.max(at.unwrap_or_default()));
        }
        at
    }
    fn covers(&self, id: u64, episode: u32) -> bool {
        self.covered_at(id, episode).is_some()
    }
}

impl Entry {
    pub fn required_tv_episode(&self) -> u32 {
        let next = self.progress.saturating_add(1);
        // If the viewer only watched the original after the gap, suggest
        // the first missing TV episode. Replaying the original cannot help.
        after_gap(self.anime.id, next)
            .filter(|target| !self.watched.contains(target))
            .unwrap_or(next)
    }

    pub(crate) fn completed_after_gap(&self, next: u32) -> Option<u32> {
        if !self.edits.protected || self.watched.is_empty() {
            return None;
        }
        let id = self.anime.id;
        if id == ONE_PIECE {
            // A finished cut establishes a TV story position. Backfill
            // earlier episodes without inventing playback times. Wait for
            // reordered material (e.g. TV 45 follows 46–47 in One Pace).
            let guide = pace_guide();
            // Older libraries have watched rows without a pending marker.
            // Require the actual cut records even when a TV badge exists.
            return self.watched.range(next..).rev().copied().find(|&n| {
                let Some(tv) = guide.get(&n) else {
                    return false;
                };
                tv.section_start <= next
                    && self
                        .edits
                        .covered_at(id, n)
                        .is_some_and(|at| self.count_updated == 0 || at > self.count_updated)
                    && !guide.range(next..n).any(|(&earlier, part)| {
                        part.last > tv.last && !self.watched.contains(&earlier)
                    })
            });
        }
        let target = after_gap(id, next)?;
        (self.watched.contains(&target) && self.edits.covers(id, target)).then_some(target)
    }

    pub(crate) fn restore_edit_progress(&mut self) -> bool {
        let id = self.anime.id;
        let mut changed = false;
        for (key, row) in &mut self.edits.records {
            if row.watched || row.manual || self.edits.seen.contains(key) {
                continue;
            }
            let Some(edit) = lookup(id, key) else {
                continue;
            };
            if !edit.matches_duration(row.duration) || !(0. ..=row.duration).contains(&row.position)
            {
                continue;
            }
            // Old records lack exit details. Allow only the rounding error
            // between the final timestamp and the stored millisecond duration.
            if row.duration - row.position < 0.001 {
                row.position = 0.;
                row.watched = true;
                changed = true;
            } else if past_watch_threshold(row.position, row.duration) {
                changed |= self.edits.seen.insert(key.clone());
            }
        }
        let imported = self.has_synced_progress();
        let before = (self.progress, self.watched.len());
        self.reconcile_edit_credits();
        if imported {
            self.device_progress = Some((self.status.clone(), self.progress, self.repeat));
        }
        changed || before != (self.progress, self.watched.len())
    }

    // Saved edit completions and TV credits can get out of step. A later
    // edit need not include the missing episode, so check all its parts.
    fn reconcile_edit_credits(&mut self) {
        if !self.edits.protected {
            return;
        }
        let previous = self.progress;
        let id = self.anime.id;
        for edit in catalog(id) {
            if !self
                .edits
                .credit_at(id, edit)
                .is_some_and(|at| self.count_updated == 0 || at > self.count_updated)
            {
                continue;
            }
            for &n in &edit.episodes {
                if self.is_watched(n) || self.manual.contains(&n) {
                    continue;
                }
                if let Some(at) = self.edits.covered_at(id, n)
                    && (self.count_updated == 0 || at > self.count_updated)
                {
                    self.watched.insert(n);
                    self.edits.pending.insert(n);
                    self.watched_at.insert(n, at);
                }
            }
        }
        self.advance_pending();
        if self.progress != previous {
            self.check_completion();
        }
    }

    pub fn edit_progress_protected(&self) -> bool {
        self.edits.protected
    }
    pub fn last_edit(&self) -> Option<&'static Edit> {
        let key = self.edits.last.as_deref()?;
        self.edits.records.get(key)?;
        lookup(self.anime.id, key)
    }
    pub fn resume_edit(&self, cuts: &Cuts) -> Option<&'static Edit> {
        let last = self.last_edit()?;
        let record = self.edits.records.get(&last.id)?;
        if record.watched && record.position == 0. {
            return last
                .next(self.anime.id)
                .map(|row| cuts.pick(row))
                .or(Some(last));
        }
        Some(last)
    }
    fn touch_edit(&mut self, edit: &Edit) -> &mut EpisodeProgress {
        let updated = self.touch(None);
        self.hidden_continue = false;
        if self.status.is_empty() || self.status == "PLANNING" {
            self.status = "CURRENT".into();
        }
        self.edits.protected = true;
        let state = self.edits.records.entry(edit.id.clone()).or_default();
        state.updated = updated;
        state
    }
    pub fn set_edit_watched(&mut self, edit: &Edit, watched: bool) {
        let Some(index) = edit.index(self.anime.id) else {
            return;
        };
        if self.edits.watched(edit) == watched {
            return;
        }
        if watched {
            // Mark the selected cut. Keep a different episode's resume point.
            if self.last_edit().map_or_else(
                || self.last_played().is_none(),
                |last| {
                    let record = &self.edits.records[&last.id];
                    last.episode_id() == edit.episode_id()
                        || record.watched
                            && record.position == 0.
                            && last.index(self.anime.id).is_some_and(|i| i < index)
                },
            ) {
                self.edits.last = Some(edit.id.clone());
            }
            let state = self.touch_edit(edit);
            state.watched = true;
            state.manual = true;
            state.position = 0.;
            self.reconcile_edit_credits();
            return;
        }

        // Unmarking a row must never rewind the TV list. Withdraw only
        // outstanding credits that depend on this edit.
        self.touch(None);
        for &n in &edit.episodes {
            // Older clients omit the marker. Keep an independent TV watch
            // when its timestamp is at or after the credited completion.
            let from_edit = self.edits.pending.contains(&n)
                || self.watched_at.get(&n).is_some_and(|at| {
                    *at > 0 && self.episode_updated.get(&n).is_none_or(|tv| tv < at)
                });
            if n > self.progress
                && self.watched.contains(&n)
                && !self.manual.contains(&n)
                && from_edit
                && self.edits.covers(self.anime.id, n)
            {
                self.edits.pending.remove(&n);
                self.watched.remove(&n);
                self.watched_at.remove(&n);
                self.local_pending.remove(&n);
            }
        }
        // The row badge reflects either cut. Preserve partial playback of
        // the other cut if it did not contribute to the badge.
        for key in edit.cut_ids() {
            if self.edits.watched_cut(key) {
                self.edits.seen.remove(key);
                self.edits.records.remove(key);
                if self.edits.last.as_deref() == Some(key) {
                    self.edits.last = self
                        .edits
                        .records
                        .iter()
                        .max_by_key(|(_, row)| row.updated)
                        .map(|(id, _)| id.clone());
                }
            }
        }
    }
    pub fn record_edit(&mut self, edit: &Edit, position: f64, duration: f64, ended: bool) {
        let id = self.anime.id;
        // Opening a previously watched cut at zero must not undo a manual progress reset.
        if !edit.matches_duration(duration)
            || !position.is_finite()
            || position <= 0.
            || edit.index(id).is_none()
        {
            return;
        }
        self.edits.last = Some(edit.id.clone());
        let state = self.touch_edit(edit);
        let was_past = past_watch_threshold(state.position, state.duration);
        state.duration = duration;
        // Keep the resume point unless playback reached the end of the file.
        let finished = ended && position >= duration - 5.;
        state.position = if finished {
            0.
        } else {
            position.clamp(0., duration)
        };
        if !finished {
            if past_watch_threshold(state.position, duration) {
                let new_badge = !state.watched && self.edits.seen.insert(edit.id.clone());
                if id == ONE_PIECE && (new_badge || !was_past) {
                    self.reconcile_edit_credits();
                }
            }
            return;
        }
        state.manual = false;
        state.watched = true;
        self.edits.seen.remove(&edit.id);
        self.reconcile_edit_credits();
    }
}
