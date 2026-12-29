//! Track evidence is per cut and per source. A release name or a scheduled
//! dub is not proof that the embedded audio is present.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Tracks {
    pub audio: BTreeSet<String>,
    pub sub: BTreeSet<String>,
    pub ad: BTreeSet<String>,
    pub captions: BTreeSet<String>,
    pub signs: BTreeSet<String>,
}
impl Tracks {
    pub(super) fn add(&mut self, sub: bool, lang: &str, kind: &str) {
        let Some((_, language)) = catalog::sources::LANGUAGES.iter().find(|(code, name)| {
            lang.eq_ignore_ascii_case(code) || lang.eq_ignore_ascii_case(name)
        }) else {
            return;
        };
        let insert = |set: &mut BTreeSet<String>| {
            set.insert(language.to_string());
        };
        match (sub, kind) {
            (false, "full") => insert(&mut self.audio),
            (false, "description") => insert(&mut self.ad),
            (true, "full") => insert(&mut self.sub),
            (true, "sdh") => {
                insert(&mut self.sub);
                insert(&mut self.captions)
            }
            (true, "forced") => insert(&mut self.signs),
            _ => {}
        }
    }
    pub(super) fn summary(&self) -> String {
        let mut labels = Vec::new();
        for (set, kind) in [
            (&self.audio, "audio"),
            (&self.ad, "description"),
            (&self.sub, "subtitles"),
            (&self.captions, "SDH"),
            (&self.signs, "signs"),
        ] {
            if !set.is_empty() {
                labels.push(format!(
                    "{} {kind}",
                    set.iter().cloned().collect::<Vec<_>>().join(", ")
                ))
            }
        }
        if labels.is_empty() {
            "Track languages unknown".into()
        } else {
            labels.join(" · ")
        }
    }
}

type Evidence = BTreeMap<String, Tracks>;
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Availability {
    tv: BTreeMap<u64, BTreeMap<u32, Evidence>>,
    edits: BTreeMap<u64, BTreeMap<String, Tracks>>,
    pub(super) seasons: BTreeMap<u64, (Anime, String)>,
    pub(super) ready: BTreeMap<u64, (Anime, String, bool)>,
    pub(super) downloads: BTreeMap<PathBuf, (u64, u32, String)>,
}
#[derive(Default)]
pub(super) struct Controls {
    pub browse: usize,
    pub language: String,
    pub source: usize,
    coverage: String,
    pub pending: bool,
    requested: Option<(u64, String)>,
    checking: Option<(u64, String, u64)>,
    next: u64,
    checked: BTreeMap<u64, Listed>,
}

struct Listed {
    language: String,
    episodes: BTreeMap<u32, BTreeSet<Arc<str>>>,
    time: u64,
    failed: bool,
}
impl Listed {
    // A wrong episode report or a later track check can invalidate just one
    // hash in a batch. Keep another matching release for the same episode.
    fn current(&self, lib: &Library, id: u64) -> Vec<u32> {
        self.episodes
            .iter()
            .filter_map(|(&n, hashes)| {
                hashes
                    .iter()
                    .any(|hash| {
                        !lib.reported(id, n, hash)
                            && lib
                                .availability
                                .compatible_audio(id, n, hash, &self.language)
                    })
                    .then_some(n)
            })
            .collect()
    }
}
const CHECK_TIMEOUT: u64 = 180;
pub(super) struct Check {
    id: u64,
    language: String,
    provider: String,
    probe: u32,
    manual: bool,
    started: u64,
}
impl Check {
    pub(super) fn fetch(&self) -> Result<(Anime, Vec<Release>)> {
        let a = catalog::by_id(self.id, false)?;
        if a.id != self.id || a.adult || a.catalog_only {
            return Err("Could not check the season.".into());
        }
        if !self.manual && a.airing_status != "FINISHED" {
            return Ok((a, vec![]));
        }
        let code = language_code(&self.language).ok_or("Unknown audio language")?;
        let n = self.probe.clamp(1, a.episodes.max(1));
        let rows = catalog::sources::audio_listings(a.clone(), n, code, &self.provider)?;
        Ok((a, rows))
    }
}
fn language_code(language: &str) -> Option<&'static str> {
    catalog::sources::LANGUAGES
        .iter()
        .find_map(|&(code, name)| (name == language).then_some(code))
}

impl Controls {
    pub(super) fn stop_checks(&mut self) {
        self.requested = None;
        self.checking = None;
        self.checked.clear();
        self.next = 0;
    }
}

pub(super) const MODES: [&str; 7] = [
    "Any tracks",
    "Complete audio",
    "Partial audio",
    "Unknown audio",
    "Subtitles",
    "Audio description",
    "Descriptive captions",
];
fn span(first: u32, last: u32) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}–{last}")
    }
}

pub(super) fn ranges(mut eps: Vec<u32>) -> String {
    range_preview(&mut eps, usize::MAX).0
}

// Stop at a whole range, and count the episodes that are still hidden.
pub(super) fn range_preview(eps: &mut Vec<u32>, max_ranges: usize) -> (String, usize) {
    eps.sort_unstable();
    eps.dedup();
    let mut remaining = eps.len();
    let text = eps
        .chunk_by(|a, b| a.checked_add(1) == Some(*b))
        .take(max_ranges)
        .map(|r| {
            remaining -= r.len();
            span(r[0], r[r.len() - 1])
        })
        .collect::<Vec<_>>()
        .join(", ");
    (text, remaining)
}

#[derive(Default)]
struct AudioCoverage {
    verified: Vec<u32>,
    missing: Vec<u32>,
    unverified: Vec<String>,
}

impl Availability {
    pub(super) fn note_edit(&mut self, id: u64, edit: String, t: Tracks) {
        self.edits.entry(id).or_default().insert(edit, t);
    }
    pub(super) fn note(&mut self, id: u64, n: u32, key: String, tracks: Tracks) -> bool {
        if n == 0 || id == 0 {
            return false;
        }
        let key = key.to_ascii_lowercase();
        let rows = self.tv.entry(id).or_default().entry(n).or_default();
        if rows.get(&key) == Some(&tracks) {
            return false;
        }
        rows.retain(|old, _| !old.eq_ignore_ascii_case(&key));
        if rows.len() >= 12 && !rows.contains_key(&key) {
            rows.pop_first();
        }
        rows.insert(key, tracks);
        true
    }
    pub(crate) fn forget_source(&mut self, id: u64, n: u32, hash: &str) {
        if let Some(episodes) = self.tv.get_mut(&id)
            && let Some(versions) = episodes.get_mut(&n)
        {
            versions.retain(|key, _| !key.eq_ignore_ascii_case(hash));
            if versions.is_empty() {
                episodes.remove(&n);
            }
            if episodes.is_empty() {
                self.tv.remove(&id);
            }
        }
    }
    // The release name can suggest an audio language until this exact
    // file has known full audio tracks that contradict it.
    pub(super) fn compatible_audio(&self, id: u64, n: u32, hash: &str, language: &str) -> bool {
        self.source_tracks(id, n, hash)
            .is_none_or(|t| t.audio.is_empty() || t.audio.contains(language))
    }
    // Gaps in the checked files do not mean a dub is unavailable. Walk
    // the records in episode order, without expanding gaps in long series.
    fn audio_coverage(&self, id: u64, lang: &str) -> AudioCoverage {
        let mut result = AudioCoverage::default();
        let Some(files) = self.tv.get(&id) else {
            return result;
        };
        let mut next = 1;
        let mut last = 0;
        for (&n, versions) in files.range(1..=100_000) {
            last = n;
            if versions.values().any(|v| v.audio.contains(lang)) {
                result.verified.push(n);
            } else if !versions.is_empty() && versions.values().all(|v| !v.audio.is_empty()) {
                result.missing.push(n);
            } else {
                continue;
            }
            if n > next {
                result.unverified.push(span(next, n - 1));
            }
            next = n + 1;
        }
        if next <= last {
            result.unverified.push(span(next, last));
        }
        result
    }

    fn known(&self, id: u64, lang: &str, mode: usize) -> Vec<u32> {
        self.tv
            .get(&id)
            .into_iter()
            .flat_map(|r| r.iter())
            .filter_map(|(&n, versions)| {
                versions
                    .values()
                    .any(|v| match mode {
                        4 => v.sub.contains(lang),
                        5 => v.ad.contains(lang),
                        6 => v.captions.contains(lang),
                        _ => v.audio.contains(lang),
                    })
                    .then_some(n)
            })
            .collect()
    }
    pub(super) fn complete(a: &Anime, eps: &[u32]) -> bool {
        !a.catalog_only
            && a.airing_status == "FINISHED"
            && a.episodes > 0
            && eps.len() == a.episodes as usize
            && eps.iter().enumerate().all(|(i, n)| i + 1 == *n as usize)
    }
    pub(super) fn matches(&self, a: &Anime, mode: usize, lang: &str) -> bool {
        if mode == 0 {
            return true;
        }
        let eps = self.known(a.id, lang, mode);
        match mode {
            1 => Self::complete(a, &eps),
            2 => !eps.is_empty() && !Self::complete(a, &eps),
            3 => eps.is_empty(),
            _ => !eps.is_empty(),
        }
    }
    pub(super) fn allowed(&self, id: u64, n: u32, hash: &str, mode: usize, lang: &str) -> bool {
        if mode == 0 {
            return true;
        }
        let Some(tracks) = self.source_tracks(id, n, hash) else {
            return false;
        };
        let lang_ok = |tracks: &BTreeSet<String>| {
            if lang.is_empty() {
                !tracks.is_empty()
            } else {
                tracks.contains(lang)
            }
        };
        match mode {
            1 => lang_ok(&tracks.audio),
            2 => lang_ok(&tracks.ad),
            3 => {
                !tracks.captions.is_empty()
                    && (lang.is_empty() || lang_ok(&tracks.audio) || lang_ok(&tracks.ad))
            }
            _ => false,
        }
    }
    pub(super) fn source_tracks(&self, id: u64, n: u32, hash: &str) -> Option<&Tracks> {
        let versions = self.tv.get(&id)?.get(&n)?;
        versions.get(hash).or_else(|| {
            versions
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(hash))
                .map(|(_, t)| t)
        })
    }
    pub(super) fn summary(&self, id: u64, n: u32) -> Option<String> {
        let mut labels = self
            .tv
            .get(&id)?
            .get(&n)?
            .values()
            .map(Tracks::summary)
            .collect::<BTreeSet<_>>();
        if labels.len() == 1 {
            labels.pop_first()
        } else {
            Some(format!("{} track combinations", labels.len()))
        }
    }
    pub(super) fn edit_summary(&self, id: u64, key: &str) -> Option<String> {
        self.edits.get(&id)?.get(key).map(Tracks::summary)
    }
}
pub(super) fn language_picker(ui: &mut Ui, lang: &mut String) {
    if lang.is_empty() {
        *lang = "English".into()
    }
    let names = catalog::sources::LANGUAGES
        .iter()
        .map(|&(_, name)| name)
        .collect::<Vec<_>>();
    if let Some(value) = panels::select(ui, "Track language", lang, &names, 140.) {
        *lang = value;
    }
}
impl App {
    pub(super) fn receive_tracks(&mut self, data: &str) {
        let Some(p) = &self.playing else { return };
        if p.private || self.lib.private || data.len() > 32768 {
            return;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
            return;
        };
        let mut tracks = Tracks::default();
        for key in ["audio", "sub"] {
            for t in catalog::credits::array(&v[key]) {
                tracks.add(
                    key == "sub",
                    catalog::credits::s(&t["lang"]),
                    catalog::credits::s(&t["kind"]),
                );
            }
        }
        match &p.item {
            Item::Series(a, n) => {
                let key = self
                    .torrent
                    .as_ref()
                    .map(|t| t.hash.clone())
                    .unwrap_or_else(|| "local".into());
                if self.lib.reported(a.id, *n, &key) {
                    return;
                }
                self.dirty |= self.lib.availability.note(a.id, *n, key, tracks)
            }
            Item::Edit(a, row, _) => {
                self.lib
                    .availability
                    .edits
                    .entry(a.id)
                    .or_default()
                    .insert(row.id.clone(), tracks);
                self.dirty = true;
            }
            _ => return,
        }
        self.access.pending = true;
    }
    pub(super) fn has_season_checks(&self) -> bool {
        !self.lib.availability.seasons.is_empty() || self.access.requested.is_some()
    }
    pub(super) fn next_season_check(&mut self, time: u64) -> Option<Check> {
        if self.lib.private
            || self
                .access
                .checking
                .as_ref()
                .is_some_and(|(_, _, t)| time.saturating_sub(*t) < CHECK_TIMEOUT)
        {
            return None;
        }
        let manual = self.access.requested.is_some();
        let (id, language) = if let Some(pair) = self.access.requested.take() {
            pair
        } else {
            if time < self.access.next {
                return None;
            }
            let (&id, (_, lang)) =
                self.lib
                    .availability
                    .seasons
                    .iter()
                    .find(|(id, (a, lang))| {
                        !a.adult
                            && !a.catalog_only
                            && a.is_series()
                            && a.episodes != 1
                            && language_code(lang).is_some()
                            && self.access.checked.get(id).is_none_or(|row| {
                                row.language != *lang
                                    || time.saturating_sub(row.time)
                                        >= if row.failed { 3600 } else { 6 * 3600 }
                            })
                    })?;
            (id, lang.clone())
        };
        if self.lib.entries.get(&id).is_some_and(|e| e.anime.adult) {
            return None;
        }
        let probe = self
            .access
            .checked
            .get(&id)
            .filter(|r| r.language == language)
            .map_or(1, |r| {
                r.current(&self.lib, id)
                    .iter()
                    .enumerate()
                    .take_while(|(i, n)| *i + 1 == **n as usize)
                    .count() as u32
                    + 1
            });
        let provider = self.lib.source_policy(id, probe).provider;
        self.access.next = time + 60;
        self.access.checking = Some((id, language.clone(), time));
        Some(Check {
            id,
            language,
            provider,
            probe,
            manual,
            started: time,
        })
    }

    pub(super) fn receive_season_check(
        &mut self,
        check: Check,
        result: Result<(Anime, Vec<Release>)>,
        time: u64,
    ) {
        let Check {
            id,
            language,
            manual,
            started,
            ..
        } = check;
        if self
            .access
            .checking
            .as_ref()
            .is_none_or(|(i, l, t)| *i != id || l != &language || *t != started)
        {
            return;
        }
        self.access.checking = None;
        if self.lib.private {
            return;
        }
        let subscribed = self
            .lib
            .availability
            .seasons
            .get(&id)
            .is_some_and(|(_, l)| l == &language);
        if !subscribed && !manual {
            return;
        }
        let Some((a, rows)) = result
            .ok()
            .filter(|_| time.saturating_sub(started) < CHECK_TIMEOUT)
        else {
            self.access.checked.insert(
                id,
                Listed {
                    language,
                    time,
                    failed: true,
                    episodes: BTreeMap::new(),
                },
            );
            return;
        };
        if a.id != id || a.adult || a.catalog_only {
            return;
        }
        let Some(code) = language_code(&language) else {
            return;
        };
        let mut episodes = BTreeMap::<u32, BTreeSet<Arc<str>>>::new();
        let mut policies = BTreeMap::new();
        for row in &rows {
            if !row.usable(&self.lib.qualities) || row.audio.rank(code) != 0 {
                continue;
            }
            let Some(range) = row.listed_range() else {
                continue;
            };
            if *range.end() > a.episodes || *range.start() == 0 {
                continue;
            }
            let hash: Arc<str> = row.hash.to_ascii_lowercase().into();
            for n in range {
                let policy = policies
                    .entry(n)
                    .or_insert_with(|| self.lib.source_policy(id, n));
                if policy.accepts(row)
                    && policy.allows(&row.hash)
                    && self
                        .lib
                        .availability
                        .compatible_audio(id, n, &row.hash, &language)
                {
                    episodes.entry(n).or_default().insert(hash.clone());
                }
            }
        }
        let listed = Listed {
            language: language.clone(),
            time,
            failed: false,
            episodes,
        };
        if subscribed {
            let verified = self.lib.availability.matches(&a, 1, &language);
            if verified || Availability::complete(&a, &listed.current(&self.lib, id)) {
                self.lib.availability.seasons.remove(&id);
                self.lib
                    .availability
                    .ready
                    .insert(id, (a, language.clone(), verified));
                if self.in_tray() {
                    crate::tray::episode_alert(self.parent);
                }
            } else {
                self.lib
                    .availability
                    .seasons
                    .insert(id, (a, language.clone()));
            }
            self.dirty = true;
        }
        self.access.checked.insert(id, listed);
    }
    pub(super) fn check_season_alerts(&mut self) {
        if !self.lib.private
            && self.playing.is_none()
            && self.dialog.is_none()
            && !self.in_tray()
            && self.toast.is_none()
            && self.notice.is_empty()
            && let Some((id, (a, language, _))) = self.lib.availability.ready.pop_first()
        {
            // A queued notice may wait in the tray while the viewer changes
            // sources. Require valid evidence again before delivering it.
            let verified = self.lib.availability.matches(&a, 1, &language);
            let listed = self.access.checked.get(&id).is_some_and(|row| {
                !row.failed
                    && row.language == language
                    && Availability::complete(&a, &row.current(&self.lib, id))
            });
            if verified || listed {
                let status = if verified {
                    "audio verified"
                } else {
                    "releases listed"
                };
                self.notice = format!(
                    "{} · {language} {status} for all {} episodes",
                    a.title, a.episodes
                );
            } else {
                self.lib
                    .availability
                    .seasons
                    .entry(id)
                    .or_insert((a, language));
                self.access.checked.remove(&id);
                self.access.next = 0;
                self.refresh_season();
            }
            self.dirty = true;
        }

        if self.lib.private || self.lib.availability.seasons.is_empty() || !self.access.pending {
            return;
        }
        self.access.pending = false;
        let mut ready = vec![];
        for (&id, (old, lang)) in &self.lib.availability.seasons {
            let a = self
                .selected
                .as_deref()
                .filter(|a| a.id == id)
                .or_else(|| self.lib.entries.get(&id).map(|e| &e.anime))
                .unwrap_or(old);
            if self.lib.availability.matches(a, 1, lang) {
                ready.push((a.clone(), lang.clone()));
            }
        }
        for (a, lang) in ready {
            self.lib.availability.seasons.remove(&a.id);
            self.lib.availability.ready.insert(a.id, (a, lang, true));
            self.dirty = true;
        }
    }
    pub(super) fn tracks_tab(&mut self, ui: &mut Ui, a: &Anime) {
        let mut refresh = false;
        let access = &mut self.access;
        let avail = &mut self.lib.availability;
        let can_check = !self.lib.private
            && !a.adult
            && !a.catalog_only
            && a.id != 0
            && a.is_series()
            && a.episodes != 1;
        let mut checking = false;
        ui.horizontal_wrapped(|ui| {
            language_picker(ui, &mut access.coverage);
            let lang = &access.coverage;
            checking = access.requested.is_some()
                || access.checking.as_ref().is_some_and(|(id, l, t)| {
                    *id == a.id && lang == l && now().saturating_sub(*t) < CHECK_TIMEOUT
                });
            if can_check {
                if ui
                    .add_enabled_ui(!checking, |ui| {
                        panels::action(
                            ui,
                            "Search",
                            if checking {
                                "Checking listings"
                            } else {
                                "Check listings"
                            },
                            false,
                        )
                    })
                    .inner
                    .on_hover_text("Check release names without starting a stream.")
                    .clicked()
                {
                    access.requested = Some((a.id, lang.clone()));
                    refresh = true;
                }
                let active = avail.seasons.get(&a.id).is_some_and(|(_, l)| l == lang);
                let already = avail.seasons.contains_key(&a.id);
                let label = if active {
                    "Remove reminder".into()
                } else if already {
                    format!("Switch reminder to {lang}")
                } else {
                    "Notify when complete".into()
                };
                if (active || !avail.matches(a, 1, lang))
                    && panels::action(ui, if active { "Mute bell" } else { "Bell" }, &label, false)
                        .clicked()
                {
                    if access
                        .checking
                        .as_ref()
                        .is_some_and(|(id, _, _)| *id == a.id)
                    {
                        access.checking = None;
                    }
                    if access.requested.as_ref().is_some_and(|(id, _)| *id == a.id) {
                        access.requested = None;
                    }
                    avail.ready.remove(&a.id);
                    if active {
                        avail.seasons.remove(&a.id);
                    } else {
                        avail.seasons.insert(a.id, (a.clone(), lang.clone()));
                        access.checked.remove(&a.id);
                        access.next = 0;
                        access.pending = true;
                        refresh = true;
                    }
                    self.dirty = true;
                }
            }
        });
        ui.add_space(4.);
        let lang = access.coverage.as_str();
        let series = a.is_series() && a.episodes != 1;
        let audio = avail.audio_coverage(a.id, lang);
        let mut any_tracks = false;
        let mut line = |icon: &str, label: &str, value: String| {
            if any_tracks {
                ui.separator();
            } else {
                ui.add_space(8.);
            }
            any_tracks = true;
            track_line(ui, icon, label, &value)
        };
        if !audio.verified.is_empty() {
            line(
                "Audio",
                "Verified audio",
                if series {
                    ranges(audio.verified)
                } else {
                    lang.into()
                },
            );
        }
        if !audio.unverified.is_empty() && series {
            line("Help", "Unverified audio", audio.unverified.join(", "))
                .on_hover_text("Nen has not confirmed the audio language for these episodes.");
        }
        if !audio.missing.is_empty() {
            line(
                "Audio",
                "Missing in checked files",
                if series {
                    ranges(audio.missing)
                } else {
                    lang.into()
                },
            )
            .on_hover_text(format!(
                "No {lang} audio in the files Nen checked. Other sources may differ."
            ));
        }
        for (icon, label, mode) in [
            ("Subtitles", "Verified subtitles", 4),
            ("Audio", "Audio description", 5),
            ("Subtitles", "Descriptive captions", 6),
        ] {
            let n = avail.known(a.id, lang, mode);
            if !n.is_empty() {
                line(icon, label, if series { ranges(n) } else { lang.into() });
            }
        }
        let listed = access
            .checked
            .get(&a.id)
            .filter(|r| can_check && r.language == lang);
        if can_check && (checking || listed.is_some()) {
            ui.add_space(8.);
            if any_tracks {
                ui.separator();
            }
            panels::heading(ui, format!("{lang} release listings"));
            if checking {
                panels::caption(
                    ui,
                    format!("{} Checking listings", dialogs::loading_marker(ui.ctx())),
                );
            } else if let Some(value) = listed {
                let episodes = value.current(&self.lib, a.id);
                if value.failed {
                    panels::caption(ui, "Could not check releases.");
                } else if episodes.is_empty() {
                    panels::caption(ui, "No matching listings.");
                } else {
                    track_line(ui, "Lists", "Episodes", &ranges(episodes));
                }
            }
        } else if !any_tracks {
            library_tools::empty(
                ui,
                "Audio",
                &format!("No verified {lang} tracks"),
                "Nen checks tracks during playback and offline scans.",
            );
        }
        if can_check
            && let Some((_, l)) = self.lib.availability.seasons.get(&a.id)
            && l != lang
        {
            ui.add_space(6.);
            panels::caption(ui, format!("Reminder set for {l} audio"));
        }
        if refresh {
            self.refresh_season();
            ui.ctx().request_repaint();
        }
    }
}

fn track_line(ui: &mut Ui, icon: &str, label: &str, value: &str) -> egui::Response {
    ui.horizontal_top(|ui| {
        let color = ui.visuals().weak_text_color();
        let (area, _) = ui.allocate_exact_size(egui::vec2(177., 19.), egui::Sense::hover());
        chrome::icon(ui, icon, area.left_center() + egui::vec2(9., 0.), color);
        ui.painter().text(
            area.left_center() + egui::vec2(26., 0.),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.),
            color,
        );
        ui.add(egui::Label::new(value).wrap());
    })
    .response
}
