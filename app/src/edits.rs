//! Each edition keeps its own playhead and shares the TV list entry.
use crate::library::{Entry, EpisodeProgress};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

pub const ONE_PIECE: u64 = 21;
pub const BLEACH: u64 = 269;

// Inclusive TV ranges, reviewed against the edition guides, AnimeFillerList
// and AniFillerPedia. A gap alone does not identify filler.
// Leave anime canon, mixed episodes and gaps between unfinished arcs out.
fn omitted_filler(id: u64) -> &'static [(u32, u32)] {
    match id {
        ONE_PIECE => &[
            (54, 54),
            (56, 60),
            (99, 99),
            (102, 102),
            (131, 143),
            (196, 206),
            (220, 225),
            (279, 283),
            (291, 292),
            (303, 303),
            (317, 319),
            (326, 336),
            (382, 384),
            (406, 407),
            (426, 429),
            (457, 458),
            (492, 492),
            (542, 542),
            (575, 578),
            (590, 590),
            (627, 627),
            (747, 750),
            (780, 782),
            (895, 896),
            (907, 907),
            (1029, 1030),
        ],
        BLEACH => &[(33, 33), (50, 50), (64, 108), (128, 137), (147, 149)],
        _ => &[],
    }
}

// Return the first required episode after a verified gap. A future catalog
// that adds coverage inside the gap must stop automatic credit there.
fn after_filler(id: u64, next: u32) -> Option<u32> {
    let &(_, end) = omitted_filler(id)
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
    // An episode is complete only after ALL rows listing it have finished.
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
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub records: BTreeMap<String, EpisodeProgress>,
    pub last: Option<String>,
    pub protected: bool,
}
impl History {
    pub fn empty(&self) -> bool {
        self.records.is_empty() && !self.protected
    }
    pub fn finished(&self, edit: &Edit) -> bool {
        let watched = |key: &str| self.records.get(key).is_some_and(|row| row.watched);
        watched(&edit.id)
            || edit.extended.as_deref().is_some_and(|cut| watched(&cut.id))
            || (edit.standard_seconds.is_some() && watched(edit.episode_id()))
    }
    fn covers(&self, id: u64, episode: u32) -> bool {
        let mut parts = catalog(id)
            .iter()
            .filter(|row| row.episodes.contains(&episode))
            .peekable();
        parts.peek().is_some() && parts.all(|row| self.finished(row))
    }
}

impl Entry {
    pub fn required_tv_episode(&self) -> u32 {
        let next = self.progress.saturating_add(1);
        // If the viewer only watched the original after the gap, suggest
        // the first missing TV episode. Replaying the original cannot help.
        after_filler(self.anime.id, next)
            .filter(|target| !self.watched.contains(target))
            .unwrap_or(next)
    }

    // A TV-only viewer (even one who briefly opened an edit) must never
    // jump over anything. The far side must be complete in this edition.
    pub(crate) fn completed_after_filler(&self, next: u32) -> Option<u32> {
        if !self.edits.protected || self.watched.is_empty() {
            return None;
        }
        let id = self.anime.id;
        let target = after_filler(id, next)?;
        (self.watched.contains(&target) && self.edits.covers(id, target)).then_some(target)
    }

    pub(crate) fn restore_edit_progress(&mut self) {
        if !self.edits.protected {
            return;
        }
        // Older catalogs saved CB 0 as watched without credit for TV 109.
        if self.anime.id == BLEACH
            && self.progress < 109
            && self
                .edits
                .records
                .get("cb-0")
                .is_some_and(|row| row.updated >= self.count_updated)
            && self.edits.covers(BLEACH, 109)
        {
            self.watched.insert(109);
        }
        self.advance_pending();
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
    pub fn record_edit(&mut self, edit: &Edit, position: f64, duration: f64, ended: bool) {
        let id = self.anime.id;
        if !edit.matches_duration(duration) || !position.is_finite() || edit.index(id).is_none() {
            return;
        }
        let updated = self.touch(None);
        self.hidden_continue = false;
        if self.status.is_empty() || self.status == "PLANNING" {
            self.status = "CURRENT".into();
        }
        self.edits.last = Some(edit.id.clone());
        self.edits.protected = true;
        let state = self.edits.records.entry(edit.id.clone()).or_default();
        state.updated = updated;
        state.duration = duration;
        // An edit may contain material from another episode in its last
        // minutes. A paused seek or premature end of stream is not completion.
        let finished = ended && position >= duration - 5.;
        state.position = if finished {
            0.
        } else {
            position.clamp(0., duration)
        };
        if state.watched || !finished {
            return;
        }
        state.watched = true;
        for &n in &edit.episodes {
            if !self.is_watched(n) && !self.manual.contains(&n) && self.edits.covers(id, n) {
                self.watched.insert(n);
                self.watched_at.insert(n, updated);
            }
        }
        self.advance_pending();
        self.check_completion();
    }
}
