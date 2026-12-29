use super::*;
use crate::library::FileStamp;
use availability::Tracks;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) type Saved = (PathBuf, u64, Option<(u64, u32, String)>);

#[derive(Default)]
pub(super) struct Check {
    job: Option<Reply<Report>>,
    report: Report,
    page: usize,
    run: Arc<AtomicUsize>,
    total: usize,
    complete: bool,
}

impl Check {
    pub(super) fn invalidate(&mut self) {
        // Keep verified headers for the next scan. A file must still match
        // its original size and modification time before we can reuse it.
        self.run = Arc::default();
        self.total = 0;
        self.job = None;
        self.report.issues.clear();
        self.report.ready = 0;
        self.page = 0;
        self.complete = false;
    }
}
#[derive(Default)]
struct Report {
    records: BTreeMap<PathBuf, (FileStamp, Tracks)>,
    issues: Vec<(String, String)>,
    known: Vec<(u64, u32, String, Tracks)>,
    ready: usize,
}
fn inspect(path: &Path, expected: u64, cache: &Report) -> Result<(FileStamp, Tracks)> {
    if !path.is_absolute() || !is_video(path) {
        return Err("Invalid video path".into());
    }
    let dir = path.parent().ok_or("Invalid folder")?;
    if !dir.is_dir() {
        return Err("Folder or drive unavailable".into());
    }
    let meta = path.symlink_metadata().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            "File missing"
        } else {
            "Cannot access file"
        }
    })?;
    if !meta.is_file() || crate::library::is_link(&meta) {
        return Err("Not a local video file".into());
    }
    let stamp = FileStamp::read(path).ok_or("Cannot read the file size")?;
    if stamp.size == 0 || expected != 0 && stamp.size != expected {
        return Err("File size changed".into());
    }
    if let Some((old, tracks)) = cache.records.get(path).filter(|(s, _)| s == &stamp) {
        return Ok((*old, tracks.clone()));
    }
    let mut found = Tracks::default();
    let streams = tracks::inspect(path)?.streams;
    let mut video = false;
    let mut audio = false;
    for stream in streams {
        let t = &stream["tags"];
        let d = &stream["disposition"];
        let title = t["title"].as_str().unwrap_or("").to_lowercase();
        let sub = match stream["codec_type"].as_str() {
            Some("video") => {
                video |= d["attached_pic"] != 1 && stream["width"].as_u64().unwrap_or_default() > 0;
                continue;
            }
            Some("audio") => {
                audio = true;
                false
            }
            Some("subtitle") => true,
            _ => continue,
        };
        let Some((_, lang)) = tracks::language(t["language"].as_str().unwrap_or(""), &title) else {
            continue;
        };
        let kind = tracks::purpose(&stream);
        found.add(sub, lang, kind);
    }
    if !video {
        return Err("No readable video track".into());
    }
    if !audio {
        return Err("No audio track".into());
    }
    if FileStamp::read(path) != Some(stamp) {
        return Err("File changed during check".into());
    }
    Ok((stamp, found))
}
type Preference = (String, String, u32, String);

fn track_choice(value: &str) -> (Option<&'static str>, String) {
    let track = value
        .starts_with('{')
        .then(|| serde_json::from_str::<serde_json::Value>(value).ok())
        .flatten()
        .unwrap_or_default();
    let code = track["lang"].as_str().unwrap_or(value);
    (
        tracks::language(code, "").map(|(_, lang)| lang),
        track["kind"].as_str().unwrap_or("").to_owned(),
    )
}

fn preference(lib: &Library, id: Option<u64>, anime: Option<&Anime>) -> Preference {
    let mut player = crate::playback::Session::default();
    player.restore(lib, id);
    let choice = lib.choices(id);
    let audio = player.audio.unwrap_or_else(|| {
        id.map_or(lib.audio.as_str(), |id| lib.audio_for(id))
            .to_owned()
    });
    let pair = track_choice(&audio)
        .0
        .filter(|_| lib.player.pair_subtitles)
        .and_then(|lang| choice.audio_pairs.get(lang));
    let sub = pair
        .or(player.subtitle.as_ref())
        .or(choice.subtitle_language.as_ref())
        .unwrap_or(&lib.subtitle_language);
    (
        audio,
        sub.clone(),
        anime.map_or(0, batch::aired_count),
        anime.map_or_else(String::new, |a| a.title.clone()),
    )
}

fn missing_track(tracks: &Tracks, value: &str, sub: bool, accessible: bool) -> Option<String> {
    if value == "off" {
        return None;
    }
    let (lang, kind) = track_choice(value);
    let (set, label) = match (sub, kind.as_str()) {
        (true, "forced") => (&tracks.signs, "signs"),
        (true, k) if k == "sdh" || accessible => (&tracks.captions, "captions"),
        (true, _) => (&tracks.sub, "subtitles"),
        (false, k) if k == "description" || accessible => (&tracks.ad, "audio description"),
        (false, _) => (&tracks.audio, "audio"),
    };
    if let Some(lang) = lang {
        (!set.contains(lang)).then(|| format!("{lang} {label} unverified"))
    } else {
        (accessible && set.is_empty()).then(|| format!("No verified {label}"))
    }
}

fn scan(
    files: impl IntoIterator<Item = Saved>,
    pref: BTreeMap<u64, Preference>,
    cache: Report,
    ad: bool,
    sdh: bool,
) -> Report {
    let mut result = Report::default();
    let mut seen = BTreeMap::<u64, HashSet<u32>>::new();
    for (path, length, key) in files {
        // An inaccessible file has its own issue. Avoid listing the same
        // episode as both unavailable and never saved.
        if let Some((id, n, _)) = &key
            && *n > 0
        {
            seen.entry(*id).or_default().insert(*n);
        }
        let file = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let id = key.as_ref().map_or(0, |k| k.0);
        let (stamp, tracks) = match inspect(&path, length, &cache) {
            Ok(row) => row,
            Err(e) => {
                result.issues.push((file, e));
                continue;
            }
        };
        let mut missing = vec![];
        if let Some((audio, sub, _, _)) = pref.get(&id).or_else(|| pref.get(&0)) {
            missing.extend(missing_track(&tracks, audio, false, ad));
            missing.extend(missing_track(&tracks, sub, true, sdh));
        }
        if let Some((id, n, edit)) = key {
            result.known.push((id, n, edit, tracks.clone()));
        }
        if missing.is_empty() {
            result.ready += 1
        } else {
            result.issues.push((file, missing.join(" · ")))
        }
        result.records.insert(path, (stamp, tracks));
    }
    for (id, eps) in seen {
        if let Some((_, _, end, title)) = pref.get(&id) {
            let missing = (1..=(*end).min(100000))
                .filter(|n| !eps.contains(n))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                result.issues.push((
                    title.clone(),
                    format!("Not saved · {}", availability::ranges(missing)),
                ))
            }
        }
    }
    result
}
impl App {
    fn start_offline_check(&mut self, ctx: &Context) {
        self.load_smart();
        let smart = self.downloads.smart.check_files(self.root.clone());
        let mut files = Vec::with_capacity(self.lib.saved_downloads.len());
        let mut pref = BTreeMap::new();
        pref.insert(0, preference(&self.lib, None, None));
        // Older saved files know only the filename. Build the index once
        // and skip ambiguous names, including truncated and localized titles.
        let mut titles = BTreeMap::<String, Option<&Anime>>::new();
        if self
            .lib
            .saved_downloads
            .keys()
            .any(|path| !self.lib.availability.downloads.contains_key(path))
        {
            for entry in self.lib.entries.values() {
                titles
                    .entry(safe_stem(&entry.anime.title))
                    .and_modify(|a| *a = None)
                    .or_insert(Some(&entry.anime));
            }
        }
        for (path, bytes) in &self.lib.saved_downloads {
            let key = self
                .lib
                .availability
                .downloads
                .get(path)
                .cloned()
                .or_else(|| {
                    let (title, n) = path.file_stem()?.to_str()?.rsplit_once(" - ")?;
                    let ep = n.parse::<u32>().ok().filter(|n| *n > 0)?;
                    let anime = titles.get(title)?.as_ref()?;
                    (ep <= anime.row_count()).then_some((anime.id, ep, String::new()))
                });
            files.push((path.clone(), *bytes, key));
        }
        for (_, _, key) in &files {
            if let Some((id, _, _)) = key {
                pref.entry(*id).or_insert_with(|| {
                    preference(
                        &self.lib,
                        Some(*id),
                        self.lib.entries.get(id).map(|e| &e.anime),
                    )
                });
            }
        }
        let mut total = files.len();
        for (anime, count) in self.downloads.smart.check_titles() {
            total += count;
            // Rolling downloads deliberately keep just a few episodes.
            pref.entry(anime.id)
                .or_insert_with(|| preference(&self.lib, Some(anime.id), None));
        }
        let cache = std::mem::take(&mut self.downloads.check.report);
        let (ad, sdh) = (
            self.lib.player.audio_description,
            self.lib.player.descriptive_captions,
        );
        self.downloads.check.invalidate();
        self.downloads.check.total = total;
        let alive = Arc::downgrade(&self.downloads.check.run);
        self.downloads.check.job = Some(request(ctx, move || {
            let issues = smart(&mut files);
            let files = files.into_iter().take_while(|_| {
                let Some(checked) = alive.upgrade() else {
                    return false;
                };
                checked.fetch_add(1, Ordering::Relaxed);
                true
            });
            let mut report = scan(files, pref, cache, ad, sdh);
            report.issues.extend(issues);
            Ok(report)
        }));
    }
    pub(super) fn check_status(&mut self, ui: &mut Ui) {
        if self.lib.private {
            return;
        }
        let data = &mut self.downloads.check;
        if let Some(rx) = &data.job {
            match reply(rx) {
                Ok(None) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.set_row_height(32.);
                        settings::section(ui, "Offline check");
                        let checked = data.run.load(Ordering::Relaxed);
                        settings::hint(
                            ui,
                            format!(
                                "{} {checked} of {}",
                                dialogs::loading_marker(ui.ctx()),
                                data.total
                            ),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if chrome::quiet_button(ui, "Cancel", false) {
                                data.invalidate();
                            }
                        });
                    });
                    return;
                }
                Ok(Some(report)) => {
                    data.report = report;
                    for (id, n, edit, tracks) in data.report.known.drain(..) {
                        if n > 0 {
                            self.dirty |= self.lib.availability.note(id, n, "saved".into(), tracks);
                        } else {
                            self.lib.availability.note_edit(id, edit, tracks);
                            self.dirty = true;
                        }
                    }
                    self.access.pending = true;
                }
                Err(e) => data.report.issues.push(("Check stopped".into(), e)),
            }
            data.job = None;
            data.complete = true;
        }
        let report = &data.report;
        let issues = report.issues.len();
        let status = if !data.complete {
            None
        } else if issues == 0 && report.ready == 0 {
            Some("No saved videos".to_owned())
        } else if issues == 0 {
            Some(format!("{} ready", report.ready))
        } else {
            let label = if issues == 1 { "issue" } else { "issues" };
            Some(format!("{} ready · {issues} {label}", report.ready))
        };
        let inline = ui.available_width() >= 395.;
        let start = ui
            .horizontal_wrapped(|ui| {
                ui.set_row_height(32.);
                settings::section(ui, "Offline check");
                if inline && let Some(status) = &status {
                    settings::hint(ui, status);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if data.complete {
                        "Check again"
                    } else {
                        "Check files"
                    };
                    panels::action(ui, "Refresh", label, false)
                        .on_hover_text("Check saved videos, missing episodes and preferred tracks.")
                        .clicked()
                })
                .inner
            })
            .inner;
        if !inline && let Some(status) = status {
            settings::hint(ui, status);
        }
        let offset = settings::page(ui, &mut data.page, issues, "offline check");
        for (name, reason) in report.issues.iter().skip(offset).take(settings::PAGE) {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add(
                    egui::Label::new(egui::RichText::new(name).font(chrome::bold(12.5))).truncate(),
                )
                .on_hover_text(name);
                settings::hint(ui, reason);
            });
        }
        if start {
            self.start_offline_check(ui.ctx())
        }
    }
}
