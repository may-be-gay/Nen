//! Profile settings. Store media choices by language and title, never a track ID.
use crate::{catalog::Release, library::Library};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub resume_seconds: u16,
    pub night_mode: bool,
    pub captions_mute: bool,
    pub captions_replay: bool,
    pub audio_description: bool,
    pub descriptive_captions: bool,
    pub pair_subtitles: bool,
    pub story_prompt: bool,
    pub per_anime: Option<bool>,
    pub global: Choices,
    pub series: BTreeMap<u64, Choices>,
    #[serde(skip_serializing_if = "crate::edits::Cuts::is_default")]
    pub one_pace: crate::edits::Cuts,
    pub shortcuts: BTreeMap<String, u16>,
    pub recovery: bool,
    pub stall_seconds: u16,
    pub blocked_groups: String,
    pub reported: BTreeMap<u64, BTreeMap<u32, BTreeSet<String>>>,
    pub release_names: BTreeMap<String, String>,
    pub release_providers: BTreeMap<String, String>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    // An explicit choice on the title page stays local even in Global mode.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    pub speed: Option<f64>,
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub audio_pairs: BTreeMap<String, String>,
    pub audio: Option<String>,
    pub subtitle_language: Option<String>,
    pub delay: Option<f64>,
    pub size: Option<u16>,
    pub position: Option<u8>,
    pub colour: Option<[u8; 3]>,
    pub outline: Option<[u8; 3]>,
    pub shadow: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_style: Option<bool>,
    // Existing profiles can have a single override for both themes.
    pub skip_themes: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_intros: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_outros: Option<bool>,
    pub skip_recaps: Option<bool>,
    pub groups: String,
    pub provider: Option<String>,
}

#[derive(Clone, Copy)]
pub struct AutoSkip {
    pub intros: bool,
    pub outros: bool,
    pub recaps: bool,
}

impl Choices {
    pub fn intros(&self) -> Option<bool> {
        self.skip_intros.or(self.skip_themes)
    }
    pub fn outros(&self) -> Option<bool> {
        self.skip_outros.or(self.skip_themes)
    }
    pub fn adjust(&mut self, key: &str, value: f64) -> bool {
        match key {
            "delay" if (-3600.0..=3600.0).contains(&value) => {
                self.delay = Some((value * 10.).round() / 10.)
            }
            "size" if (50.0..=250.0).contains(&value) => self.size = Some(value.round() as u16),
            "position" if (0.0..=100.0).contains(&value) => {
                self.position = Some(value.round() as u8)
            }
            _ => return false,
        }
        true
    }
}

impl Library {
    pub fn auto_skip(&self, id: Option<u64>) -> AutoSkip {
        let global = &self.player.global;
        let title = id.and_then(|id| self.anime_choices(id));
        AutoSkip {
            intros: title
                .and_then(Choices::intros)
                .or(global.intros())
                .unwrap_or(self.skip_themes),
            outros: title
                .and_then(Choices::outros)
                .or(global.outros())
                .unwrap_or(self.skip_themes),
            recaps: title
                .and_then(|c| c.skip_recaps)
                .or(global.skip_recaps)
                .unwrap_or(self.skip_recaps),
        }
    }
    pub fn scoped(&self) -> bool {
        self.player
            .per_anime
            .unwrap_or(!self.series_audio.is_empty())
    }
    pub fn scoped_for(&self, id: u64) -> bool {
        self.scoped() || self.player.series.get(&id).is_some_and(|c| c.custom)
    }
    pub fn anime_choices(&self, id: u64) -> Option<&Choices> {
        self.player
            .series
            .get(&id)
            .filter(|c| c.custom || self.scoped())
    }
    pub fn anime_audio(&self, id: u64) -> Option<&str> {
        self.series_audio
            .get(&id)
            .filter(|_| self.scoped_for(id))
            .map(String::as_str)
    }
    // A previously selected pack can predate a change of audio language.
    // Search again on a known mismatch, without deleting the saved source
    // or excluding it as a fallback if the dub is unavailable.
    pub fn saved_audio_matches(&self, id: u64, hash: &str) -> bool {
        let Some(language) = self.anime_audio(id).filter(|s| !s.is_empty()) else {
            return true;
        };
        self.player
            .release_names
            .get(&hash.to_ascii_lowercase())
            .is_none_or(|name| {
                let audio = crate::catalog::sources::Audio::parse(name);
                audio.names.is_empty() || audio.rank(language) < 2
            })
    }
    pub fn set_anime_choices(&mut self, id: u64, mut settings: Choices, audio: Option<String>) {
        self.set_anime_audio(id, audio);
        settings.custom = false;
        if !self.series_audio.contains_key(&id) && settings == Choices::default() {
            self.player.series.remove(&id);
        } else {
            settings.custom = true;
            self.player.series.insert(id, settings);
        }
    }
    fn set_anime_audio(&mut self, id: u64, audio: Option<String>) {
        if self.series_audio.get(&id) == audio.as_ref() {
            return;
        }
        // Old profiles infer the default from series_audio. Changing a single
        // language must not change how other titles remember tracks.
        let scoped = self.scoped();
        self.player.per_anime.get_or_insert(scoped);
        if let Some(language) = audio {
            self.series_audio.insert(id, language);
        } else {
            self.series_audio.remove(&id);
        }
    }
    pub fn reset_anime_choices(&mut self, id: u64) {
        self.set_anime_audio(id, None);
        self.player.series.remove(&id);
        self.skip_filler.remove(&id);
        self.hide_comments_by_anime.remove(&id);
        if id == crate::edits::ONE_PIECE {
            self.player.one_pace = Default::default();
        }
    }
    pub fn playback_speed(&self, id: Option<u64>) -> f64 {
        id.and_then(|id| self.anime_choices(id))
            .and_then(|c| c.speed)
            .or(self.player.global.speed)
            .filter(|n| (0.25..=100.).contains(n))
            .unwrap_or(1.)
    }
    pub fn choices(&self, id: Option<u64>) -> &Choices {
        id.and_then(|id| self.anime_choices(id))
            .unwrap_or(&self.player.global)
    }
    pub fn choices_mut(&mut self, id: Option<u64>) -> &mut Choices {
        if let Some(id) = id.filter(|&id| self.scoped_for(id)) {
            self.player.series.entry(id).or_default()
        } else {
            &mut self.player.global
        }
    }
    pub fn source_policy(&self, id: u64, episode: u32) -> Policy {
        let options = self.choices(Some(id));
        let mut blocked = self
            .player
            .reported
            .get(&id)
            .and_then(|episodes| episodes.get(&episode))
            .cloned()
            .unwrap_or_default();
        let exclude = groups(&self.player.blocked_groups);
        if !exclude.is_empty() {
            for (hash, title) in &self.player.release_names {
                if group_rank(&exclude, title).is_some() {
                    blocked.insert(hash.clone());
                }
            }
        }
        let provider = options
            .provider
            .as_ref()
            .unwrap_or(&self.source_provider)
            .clone();
        let mut other_provider = BTreeSet::new();
        if matches!(provider.as_str(), "Nyaa" | "Bangumi Moe") {
            for (hash, name) in &self.player.release_providers {
                if name != &provider {
                    other_provider.insert(hash.clone());
                }
            }
        }
        let preferred = if options.groups.trim().is_empty() {
            groups(&self.player.global.groups)
        } else {
            groups(&options.groups)
        };
        Policy {
            blocked,
            other_provider,
            exclude,
            preferred,
            provider,
            audio: self.anime_audio(id).map(str::to_owned),
        }
    }
    pub fn reported(&self, id: u64, episode: u32, hash: &str) -> bool {
        self.player
            .reported
            .get(&id)
            .and_then(|r| r.get(&episode))
            .is_some_and(|set| set.contains(&hash.to_ascii_lowercase()))
    }
    pub fn report_wrong(&mut self, id: u64, episode: u32, hash: &str) {
        self.player
            .reported
            .entry(id)
            .or_default()
            .entry(episode)
            .or_default()
            .insert(hash.to_ascii_lowercase());
        self.availability.forget_source(id, episode, hash);
        if let Some(e) = self.entries.get_mut(&id)
            && e.sources
                .get(&episode)
                .is_some_and(|s| s.0.eq_ignore_ascii_case(hash))
        {
            e.sources.remove(&episode);
            e.positions.remove(&episode);
            e.durations.remove(&episode);
        }
    }
}

#[derive(Default, Clone)]
pub struct Policy {
    pub provider: String,
    audio: Option<String>,
    blocked: BTreeSet<String>,
    other_provider: BTreeSet<String>,
    exclude: Vec<String>,
    preferred: Vec<String>,
}
fn groups(text: &str) -> Vec<String> {
    text.split(',')
        .map(|s| s.trim().trim_matches(['[', ']']).trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .take(50)
        .collect()
}
fn group_rank(names: &[String], title: &str) -> Option<usize> {
    if names.is_empty() {
        return None;
    }
    let title = title.trim().to_lowercase();
    // Only match group labels, not an incidental word in the anime name.
    let prefix = title
        .strip_prefix('[')
        .and_then(|s| s.split_once(']'))
        .map(|(g, _)| g.trim());
    let suffix = title
        .strip_suffix(".mkv")
        .or_else(|| title.strip_suffix(".mp4"))
        .unwrap_or(&title);
    names.iter().position(|n| {
        Some(n.as_str()) == prefix
            || suffix
                .strip_suffix(n.as_str())
                .is_some_and(|s| s.ends_with('-'))
    })
}
impl Policy {
    pub fn allows(&self, hash: &str) -> bool {
        let hash = hash.to_ascii_lowercase();
        !self.blocked.contains(&hash) && !self.other_provider.contains(&hash)
    }
    pub fn rank(&self, r: &Release) -> (u8, usize) {
        (
            self.audio.as_deref().map_or(0, |lang| r.audio.rank(lang)),
            group_rank(&self.preferred, &r.title).unwrap_or(usize::MAX),
        )
    }
    pub fn accepts(&self, r: &Release) -> bool {
        (!matches!(self.provider.as_str(), "Nyaa" | "Bangumi Moe") || r.provider == self.provider)
            && !self.blocked.contains(&r.hash.to_ascii_lowercase())
            && group_rank(&self.exclude, &r.title).is_none()
    }
    pub fn filter(&self, rows: &mut Vec<Release>) {
        rows.retain(|r| self.accepts(r));
        if !self.preferred.is_empty() {
            // Never promote an unrelated search result into the exact matches.
            rows.sort_by_cached_key(|r| (r.target.is_none(), self.rank(r)));
        }
    }
}

// Each value is a Windows virtual key. Esc and F11 always remain available.
pub const ACTIONS: &[(&str, &str, u16)] = &[
    ("pause", "Play or pause", 32),
    ("left", "Seek backward", 37),
    ("right", "Seek forward", 39),
    ("up", "Volume up", 38),
    ("down", "Volume down", 40),
    ("mute", "Mute", 77),
    ("fullscreen", "Fullscreen", 70),
    ("episodes", "Episode selector", 69),
    ("next", "Next episode", 78),
    ("replay", "Replay last line", 82),
    ("boost", "Hold for 2× speed", 71),
    ("sleep", "Sleep timer", 84),
    ("bookmark", "Save this moment", 66),
    ("sub", "Subtitle menu", 83),
    ("audio", "Audio menu", 65),
    ("speed", "Playback speed", 80),
    ("sources", "Change source", 0),
    ("copy-screenshot", "Copy screenshot", 0),
    ("screenshot", "Save screenshot", 0),
    ("mini", "Mini player", 0),
];
pub fn key_name(key: u16) -> String {
    match key {
        32 => "Space".into(),
        37 => "Left".into(),
        38 => "Up".into(),
        39 => "Right".into(),
        40 => "Down".into(),
        65..=90 => char::from(key as u8).to_string(),
        112..=121 => format!("F{}", key - 111),
        _ => "Unassigned".into(),
    }
}
impl Options {
    pub fn save_release(&mut self, row: &Release) {
        let hash = row.hash.to_ascii_lowercase();
        self.release_names
            .entry(hash.clone())
            .or_insert_with(|| row.title.clone());
        self.release_providers.insert(hash, row.provider.into());
    }

    pub fn binding(&self, action: &str) -> u16 {
        self.shortcuts
            .get(action)
            .copied()
            .or_else(|| {
                ACTIONS
                    .iter()
                    .find(|(name, _, _)| *name == action)
                    .map(|(_, _, k)| *k)
                    // A new default must never override an existing custom binding.
                    .filter(|k| !self.shortcuts.values().any(|v| v == k))
            })
            .unwrap_or(0)
    }
    pub fn bind(&mut self, action: &str, key: u16) {
        if key != 0 {
            for &(id, _, _) in ACTIONS {
                if self.binding(id) == key {
                    self.shortcuts.insert(id.into(), 0);
                }
            }
        }
        self.shortcuts.insert(action.into(), key);
    }
    pub fn keymap(&self) -> BTreeMap<u16, &'static str> {
        ACTIONS
            .iter()
            .filter_map(|&(name, _, _)| {
                let key = self.binding(name);
                matches!(key,32|37..=40|65..=90|112..=121).then_some((key, name))
            })
            .collect()
    }
    pub fn resume(&self, position: f64) -> f64 {
        (position - f64::from(self.resume_seconds.min(60))).max(0.)
    }
    pub fn stall_interval(&self) -> u16 {
        if self.stall_seconds == 0 {
            20
        } else {
            self.stall_seconds.clamp(10, 120)
        }
    }
}
