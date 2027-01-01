//! Plan an explicit download in catalog order, independent of the visible rows.
//! A plan owns no network workers. Only a confirmed queue can start a transfer.
use super::*;
use egui::{RichText, vec2};

enum Selection {
    Season {
        first: String,
        last: String,
        aired: u32,
        skip_filler: bool,
        automatic: bool,
    },
    Arc {
        arc: Option<&'static str>,
        source: usize,
    },
}

pub(super) struct Batch {
    anime: Arc<Anime>,
    selection: Selection,
    options: tracks::Selection,
    smart: bool,
    ahead: u8,
    minutes: u32,
    limit_gb: u32,
    folder: Option<PathBuf>,
    remember: bool,
    scan: Option<Reply<FolderInfo>>,
    existing: Result<FolderInfo>,
    preview: Option<Result<Preview>>,
}

enum Episode {
    Regular(u32),
    Edit(EditFile),
}

impl Episode {
    fn number(&self) -> u32 {
        match self {
            Self::Regular(n) => *n,
            // EditFile::new verifies that this exact cut has a catalog row.
            Self::Edit(file) => file.edit.index(file.series).map_or(0, |i| i as u32 + 1),
        }
    }
}

#[derive(Default)]
struct FolderInfo {
    videos: HashSet<String>,
    free: Option<u64>,
}

#[derive(Default)]
struct Preview {
    files: Vec<(String, Episode)>,
    queued: usize,
    saved: usize,
    missing: usize,
    filler: usize,
    watched: usize,
    seconds: u64,
    source_seconds: u64,
    past_size: Option<u64>,
    skipped: Vec<u32>,
    estimate: bool,
    unknown: usize,
}

impl Preview {
    fn duration(&mut self, seconds: f64, position: f64, settings: &Library, id: u64, timed: bool) {
        self.source_seconds = self.source_seconds.saturating_add(seconds.ceil() as u64);
        let start = if timed && position.is_finite() && position > 0. && position < seconds {
            settings.player.resume(position)
        } else {
            0.
        };
        let rate = if timed {
            settings.playback_speed(Some(id))
        } else {
            1.
        };
        self.seconds = self
            .seconds
            .saturating_add(((seconds - start) / rate).ceil() as u64);
    }
}

pub(super) fn aired_count(a: &Anime) -> u32 {
    let count = a.row_count().min(100_000);
    if a.airing_status == "NOT_YET_RELEASED" {
        return 0;
    }
    if a.next_episode > 0 {
        return count.min(a.next_episode - u32::from(a.upcoming(a.next_episode, now())));
    }
    if a.airing_status == "RELEASING" {
        if let Some((last, _)) = a.last_airing {
            return count.min(last);
        }
        // A planned season length alone doesn't tell us what has aired.
        if a.total_known {
            return 0;
        }
    }
    count
}

// Scan the directory once, off the UI thread. A TV file's extension is
// unknown until a source is matched. Check the stem for all supported formats.
fn existing_videos(dir: &Path, root: &Path) -> Result<FolderInfo> {
    if !safe_folder(dir, root) {
        return Err(folder::INVALID.into());
    }
    let mut names = HashSet::new();
    for entry in fs::read_dir(dir).map_err(|_| "Cannot read this folder. Choose another folder.")? {
        let path = entry
            .map_err(|_| "Cannot read a file in this folder.")?
            .path();
        if is_video(&path)
            && let Some(stem) = path.file_stem()
        {
            names.insert(stem.to_string_lossy().to_lowercase());
        }
    }
    Ok(FolderInfo {
        videos: names,
        free: stream_cache::free_bytes(dir),
    })
}

fn pending_episodes(app: &App, id: u64) -> (HashSet<u32>, HashSet<(&'static str, usize)>) {
    let mut pending = HashSet::new();
    let mut edits = HashSet::new();
    for t in app.transfer.iter().chain(&app.downloads.queue) {
        if let Some((series, n)) = &t.episode
            && series.id == id
        {
            pending.insert(*n);
        }
        if let Some(file) = t.edit
            && file.series == id
        {
            edits.insert((file.edit.id.as_str(), file.source));
        }
    }
    (pending, edits)
}

impl Batch {
    fn start(&mut self, ctx: &Context, dir: PathBuf, root: &Path) {
        self.folder = Some(dir.clone());
        self.preview = None;
        self.remember = false;
        let root = root.to_owned();
        self.scan = Some(request(ctx, move || existing_videos(&dir, &root)));
    }

    fn check_folder(&mut self) {
        if let Some(scan) = &self.scan {
            match reply(scan) {
                Ok(None) => {}
                result => {
                    self.existing = result.map(Option::unwrap);
                    self.scan = None;
                    self.preview = None;
                }
            }
        }
    }

    fn plan(&self, app: &App) -> Result<Preview> {
        let existing = &self.existing.as_ref().map_err(Clone::clone)?.videos;
        let a = &self.anime;
        let (pending, edits) = pending_episodes(app, a.id);
        let mut preview = Preview::default();
        match &self.selection {
            Selection::Season {
                first,
                last,
                aired,
                skip_filler,
                automatic,
            } => {
                if *aired == 0 {
                    return Err("No aired episodes are available.".into());
                }
                let first = first.parse::<u32>().unwrap_or_default();
                let last = last.parse::<u32>().unwrap_or_default();
                if first == 0 || first > last || last > *aired {
                    return Err(format!("Choose an episode range between 1 and {aired}."));
                }
                let offset = app.lib.episode_offsets.get(&a.id).copied();
                let entry = app.lib.entries.get(&a.id);
                for n in first..=last {
                    if self.minutes > 0 {
                        if preview.seconds >= self.minutes as u64 * 60 {
                            break;
                        }
                        if entry.is_some_and(|e| e.is_watched(n)) {
                            preview.watched += 1;
                            preview.skipped.push(n);
                            continue;
                        }
                    }
                    if *skip_filler && app.episode_data.badge(n, offset, a.original) == "Filler" {
                        preview.skipped.push(n);
                        preview.filler += 1;
                        continue;
                    }
                    let name = clean_name(&a.title, n);
                    if pending.contains(&n) {
                        preview.skipped.push(n);
                        preview.queued += 1;
                    } else if existing.contains(&name.to_lowercase()) {
                        preview.skipped.push(n);
                        preview.saved += 1;
                    } else if !automatic && !app.has_download_source(a.id, n) {
                        preview.skipped.push(n);
                        preview.missing += 1;
                    } else {
                        let duration = entry
                            .and_then(|e| e.durations.get(&n))
                            .copied()
                            .filter(|t| t.is_finite() && *t > 0.);
                        let seconds = duration.unwrap_or(a.minutes as f64 * 60.);
                        if seconds <= 0. {
                            if self.minutes > 0 && preview.files.is_empty() {
                                return Err(
                                    "No runtimes available. Choose an episode range.".into()
                                );
                            }
                            preview.unknown += 1;
                            if self.minutes > 0 {
                                break;
                            }
                        }
                        let start = entry
                            .and_then(|e| e.positions.get(&n))
                            .copied()
                            .unwrap_or_default();
                        preview.duration(seconds, start, &app.lib, a.id, self.minutes > 0);
                        preview.estimate |= duration.is_none();
                        preview.files.push((name, Episode::Regular(n)));
                    }
                }
            }
            Selection::Arc { arc, source } => {
                let Some(arc) = *arc else { return Ok(preview) };
                let (offset, rows) = edits::arc_with_offset(a.id, Some(arc));
                for (index, edit) in rows.iter().enumerate() {
                    let n = (offset + index + 1) as u32;
                    let edit = app.pace_cuts().pick(edit);
                    if self.minutes > 0 {
                        if preview.seconds >= self.minutes as u64 * 60 {
                            break;
                        }
                        if app
                            .lib
                            .entries
                            .get(&a.id)
                            .is_some_and(|e| e.edits.finished(edit))
                        {
                            preview.watched += 1;
                            preview.skipped.push(n);
                            continue;
                        }
                        if edit.seconds == 0 {
                            return Err("Unknown runtime. Choose the full arc.".into());
                        }
                    }
                    let Some(file) = EditFile::new(a.id, edit, *source) else {
                        preview.skipped.push(n);
                        preview.missing += 1;
                        continue;
                    };
                    let name = file.name();
                    if edits.contains(&(edit.id.as_str(), *source)) {
                        preview.skipped.push(n);
                        preview.queued += 1;
                    } else if existing.contains(
                        &Path::new(&name)
                            .file_stem()
                            .unwrap()
                            .to_string_lossy()
                            .to_lowercase(),
                    ) {
                        preview.skipped.push(n);
                        preview.saved += 1;
                    } else {
                        let progress = app
                            .lib
                            .entries
                            .get(&a.id)
                            .and_then(|e| e.edits.records.get(&edit.id));
                        let seconds = progress
                            .map(|e| e.duration)
                            .filter(|t| edit.matches_duration(*t))
                            .unwrap_or(f64::from(edit.seconds));
                        preview.duration(
                            seconds,
                            progress.map_or(0., |e| e.position),
                            &app.lib,
                            a.id,
                            self.minutes > 0,
                        );
                        preview.files.push((name, Episode::Edit(file)));
                    }
                }
            }
        }
        if !preview.files.is_empty() && !app.lib.private {
            let edited = matches!(self.selection, Selection::Arc { .. });
            let (sum, count) = app
                .lib
                .availability
                .downloads
                .iter()
                .filter(|(_, key)| key.0 == a.id && key.2.is_empty() != edited)
                .filter_map(|(path, _)| app.lib.saved_downloads.get(path))
                .fold((0u64, 0u64), |(sum, count), size| {
                    (sum.saturating_add(*size), count + 1)
                });
            preview.past_size = sum
                .checked_div(count)
                .map(|avg| avg.saturating_mul(preview.files.len() as u64));
        }
        Ok(preview)
    }

    fn queue(self, app: &mut App) {
        if self.smart {
            if let Some(dir) = self
                .folder
                .filter(|_| self.scan.is_none() && self.existing.is_ok())
            {
                let edited = matches!(self.selection, Selection::Arc { .. });
                app.enable_smart(&self.anime, edited, &dir, self.ahead, self.limit_gb);
                if self.remember
                    && !app.lib.private
                    && app.smart_options(self.anime.id, edited).0.is_some()
                {
                    app.lib.download_folder = Some(dir);
                    app.dirty = true;
                }
            }
            return;
        }
        let (Some(dir), Some(Ok(preview))) = (self.folder, self.preview) else {
            return;
        };
        if preview.files.is_empty() || self.scan.is_some() {
            return;
        }
        if self.remember && !app.lib.private {
            app.lib.download_folder = Some(dir.clone());
            app.dirty = true;
        }
        let private = app.lib.private;
        let automatic = matches!(
            self.selection,
            Selection::Season {
                automatic: true,
                ..
            }
        );
        // The queue can change while the confirmation dialog is open.
        // Keep the approved items only and never append new matches here.
        let mut preview = preview;
        let (pending, edits) = pending_episodes(app, self.anime.id);
        preview.files.retain(|(_, item)| {
            let duplicate = match item {
                Episode::Regular(n) => pending.contains(n),
                Episode::Edit(file) => edits.contains(&(file.edit.id.as_str(), file.source)),
            };
            if duplicate {
                preview.skipped.push(item.number());
            }
            !duplicate
        });
        let batch = if private {
            None
        } else {
            let name = match self.selection {
                Selection::Arc { arc: Some(arc), .. } => format!(
                    "{} · {arc}",
                    edits::name(self.anime.id).unwrap_or(&self.anime.title)
                ),
                _ => self.anime.title.clone(),
            };
            Some(
                app.begin_batch(
                    self.anime.clone(),
                    name,
                    preview
                        .files
                        .iter()
                        .map(|(_, item)| item.number())
                        .collect(),
                    preview.skipped,
                ),
            )
        };
        let jobs = preview.files.into_iter().map(|(name, item)| {
            let key = batch.map(|id| (id, item.number()));
            let path = dir.join(name);
            let mut job = match item {
                Episode::Regular(n) => {
                    let mut job = Transfer::queued(path, Some((self.anime.clone(), n)), private);
                    job.allow_search = Some(automatic);
                    job
                }
                Episode::Edit(file) => Transfer::edited(file, path, private, None),
            };
            job.options = self.options;
            job.batch = key;
            job
        });
        app.queue_downloads(jobs);
    }
}

impl App {
    pub(in crate::app) fn offers_batch(&self, anime: &Anime) -> bool {
        self.edition.shown
            || (anime.format != "MOVIE"
                && anime.row_count() > 1
                && aired_count(anime) >= self.tv_arc_bounds(anime).map_or(1, |(first, _)| first))
    }

    // The detail request and filler labels can arrive while the dialog is open.
    // Preserve a custom range, but refresh a whole-season range and its count.
    pub(in crate::app) fn refresh_batch(&mut self) {
        self.smart_catalog_update();
        let arc = self.selected.as_deref().and_then(|a| self.tv_arc_bounds(a));
        let (Some(batch), Some(series)) = (&mut self.downloads.batch, &self.selected) else {
            return;
        };
        if batch.anime.id == series.id
            && let Selection::Season { last, aired, .. } = &mut batch.selection
        {
            let next = aired_count(series);
            if last == &aired.to_string() {
                *last = arc.map_or(next, |(_, end)| next.min(end)).to_string();
            }
            *aired = next;
            batch.anime = series.clone();
            batch.preview = None;
        }
    }

    pub(in crate::app) fn open_batch(&mut self, ctx: &Context, anime: &Arc<Anime>) {
        let selection = if self.edition.shown {
            Selection::Arc {
                arc: self.edition.arc,
                source: if anime.id == edits::ONE_PIECE {
                    edition::RELEASE
                } else {
                    usize::from(self.lib.audio_for(anime.id) == "eng")
                },
            }
        } else {
            let aired = aired_count(anime);
            let (first, last) = self.tv_arc_bounds(anime).unwrap_or((1, aired));
            if first > aired {
                return;
            }
            Selection::Season {
                first: first.to_string(),
                last: last.min(aired).to_string(),
                aired,
                skip_filler: self.hide_filler,
                automatic: !self.lib.manual_source,
            }
        };
        self.load_smart();
        let mut batch = Batch {
            anime: anime.clone(),
            selection,
            options: tracks::Selection::default(),
            smart: false,
            ahead: 2,
            minutes: 0,
            limit_gb: self.smart_options(anime.id, self.edition.shown).1,
            folder: None,
            remember: false,
            scan: None,
            existing: Ok(FolderInfo::default()),
            preview: None,
        };
        if let Some(dir) = self.lib.download_folder.clone() {
            batch.start(ctx, dir, &self.root);
        }
        self.downloads.batch = Some(batch);
        self.open_dialog(Dialog::Batch);
    }

    pub(in crate::app) fn dismiss_batch(&mut self) {
        self.downloads.batch = None;
    }
}

fn time_limit(ui: &mut Ui, minutes: &mut u32) -> bool {
    settings::caption(ui, "Watch time");
    const TIMES: [(u32, &str); 6] = [
        (30, "30 minutes"),
        (60, "1 hour"),
        (120, "2 hours"),
        (180, "3 hours"),
        (240, "4 hours"),
        (360, "6 hours"),
    ];
    let Some((_, current)) = TIMES.iter().find(|(n, _)| *n == *minutes) else {
        return false;
    };
    if let Some(value) = chrome::select_value(
        ui,
        "Watch time",
        current,
        chrome::bold(12.),
        37.,
        TIMES,
        *minutes,
    ) {
        *minutes = value;
        return true;
    }
    false
}

fn source_options(id: u64, arc: &'static str, cuts: &edits::Cuts) -> Vec<(usize, String)> {
    let rows = edits::arc_rows(id, Some(arc));
    [edition::RELEASE, 0, 1, 2]
        .into_iter()
        .filter_map(|source| {
            let available = rows
                .iter()
                .filter(|e| {
                    let e = cuts.pick(e);
                    if source == edition::RELEASE {
                        e.release.is_some()
                    } else {
                        source < e.sources.len()
                    }
                })
                .count();
            if available == 0 {
                return None;
            }
            let mut name = edition::download_label(id, source);
            if available < rows.len() {
                name.push_str(&format!(" · {available} of {}", rows.len()));
            }
            Some((source, name))
        })
        .collect()
}

impl Batch {
    fn controls(&mut self, app: &App, ui: &mut Ui) -> bool {
        let id = self.anime.id;
        let mut changed = false;
        match &mut self.selection {
            Selection::Season {
                first,
                last,
                skip_filler,
                automatic,
                ..
            } => {
                let timed = self.minutes > 0;
                let inline = timed && ui.available_width() >= 365.;
                if timed && !inline {
                    changed |= time_limit(ui, &mut self.minutes);
                }
                ui.columns(if inline { 3 } else { 2 }, |cols| {
                    changed |= preferences::episode_field(&mut cols[0], "From episode", first);
                    changed |= preferences::episode_field(&mut cols[1], "To episode", last);
                    if inline {
                        changed |= time_limit(&mut cols[2], &mut self.minutes);
                    }
                });
                if !self.anime.original
                    && (app.episode_data.labels.has_filler()
                        || app.episode_data.rows.values().any(|r| r.filler))
                {
                    changed |= dialogs::switch(ui, "Skip filler", skip_filler);
                }
                if app.lib.manual_source {
                    changed |= dialogs::switch(ui, "Find missing sources automatically", automatic);
                }
            }
            Selection::Arc { arc, source } => {
                ui.columns(2, |cols| {
                    settings::caption(&mut cols[0], "Arc");
                    if let Some(new) = chrome::select_value(
                        &mut cols[0],
                        "Download arc",
                        arc.unwrap_or("Choose an arc"),
                        chrome::bold(12.),
                        37.,
                        edits::arcs(id).map(|name| (Some(name), name)),
                        *arc,
                    ) {
                        *arc = new;
                        changed = true;
                    }
                    // Keep the requested version if the new arc offers different tracks.
                    let choices = arc
                        .map(|arc| source_options(id, arc, app.pace_cuts()))
                        .unwrap_or_default();
                    let text = choices
                        .iter()
                        .find(|(i, _)| *i == *source)
                        .map_or("Choose a source", |(_, label)| label.as_str());
                    settings::caption(&mut cols[1], "Source");
                    cols[1].add_enabled_ui(!choices.is_empty(), |ui| {
                        if let Some(new) = chrome::select_value(
                            ui,
                            "Download source",
                            text,
                            chrome::bold(12.),
                            37.,
                            choices.iter().map(|(i, label)| (*i, label.as_str())),
                            *source,
                        ) {
                            *source = new;
                            changed = true;
                        }
                    });
                });
                if self.minutes > 0 {
                    changed |= time_limit(ui, &mut self.minutes);
                }
            }
        }
        changed
    }

    fn show(&mut self, app: &App, ui: &mut Ui) -> Option<bool> {
        ui.spacing_mut().item_spacing = vec2(12., 7.);
        ui.add(egui::Label::new(RichText::new(&self.anime.title).weak().size(13.)).truncate())
            .on_hover_text(&self.anime.title);
        let edited = matches!(self.selection, Selection::Arc { .. });
        let managed = !app.lib.private && app.smart_options(self.anime.id, edited).0.is_some();
        let smart_available = !app.lib.private && !managed;
        self.smart &= smart_available;
        let mut mode = if self.smart {
            2
        } else {
            usize::from(self.minutes > 0)
        };
        let modes = [
            if edited { "Full arc" } else { "Episode range" },
            "By watch time",
            "Smart downloads",
        ];
        if panels::tabs(ui, &mut mode, &modes[..if smart_available { 3 } else { 2 }]) {
            self.smart = mode == 2;
            self.minutes = match mode {
                0 => 0,
                1 if self.minutes == 0 => 60,
                _ => self.minutes,
            };
            self.preview = None;
        }
        if self.smart {
            smart::options(ui, &mut self.ahead, &mut self.limit_gb);
        } else {
            if managed {
                settings::hint(ui, "Smart downloads are on for this series.");
            }
            if self.controls(app, ui) {
                self.preview = None;
            }
            let auto = matches!(
                self.selection,
                Selection::Season {
                    automatic: true,
                    ..
                }
            );
            ui.add_space(5.);
            picker::controls(
                ui,
                &mut self.options,
                if auto { "Automatic" } else { "Original" },
                if auto {
                    &[2160, 1440, 1080, 720, 480, 360]
                } else {
                    &[]
                },
                None,
                &[],
            );
        }
        ui.add_space(7.);
        ui.label(RichText::new("Download folder").font(chrome::bold(11.5)));
        if let Some(dir) = folder::picker(ui, self.folder.as_deref(), "No folder selected") {
            self.start(ui.ctx(), dir, &app.root);
        }
        self.check_folder();
        if !app.lib.private
            && self.folder.is_some()
            && self.folder != app.lib.download_folder
            && self.existing.is_ok()
        {
            dialogs::switch(ui, "Use this folder by default", &mut self.remember);
        }
        if !self.smart && self.preview.is_none() && self.scan.is_none() {
            self.preview = Some(self.plan(app));
        }
        ui.add_space(8.);
        ui.separator();
        ui.add_space(5.);
        let mut count = 0;
        let hint = if self.smart {
            if self.scan.is_some() {
                "Checking folder…".to_owned()
            } else if let Err(message) = &self.existing {
                message.clone()
            } else {
                count = 1;
                "Watched episodes are removed unless you select Keep in Storage.".to_owned()
            }
        } else {
            match &self.preview {
                None => "Checking folder…".to_string(),
                Some(Err(message)) => message.clone(),
                Some(Ok(p)) => {
                    count = p.files.len();
                    let mut parts = Vec::new();
                    if p.seconds > 0 {
                        let approx = if p.estimate { "About " } else { "" };
                        let minutes = p.seconds.div_ceil(60);
                        let duration = match (minutes / 60, minutes % 60) {
                            (0, m) => format!("{m} min"),
                            (h, 0) => format!("{h} h"),
                            (h, m) => format!("{h} h {m} min"),
                        };
                        parts.push(format!("{approx}{duration} of video"));
                        let rate = app.lib.playback_speed(Some(self.anime.id));
                        if rate != 1. && self.minutes > 0 {
                            parts.push(format!("{rate}× speed"))
                        }
                        if let Some(quality) = self.options.quality {
                            let bitrate = match quality {
                                0..=480 => 1,
                                481..=720 => 3,
                                721..=1080 => 5,
                                1081..=1440 => 9,
                                _ => 16,
                            };
                            parts.push(format!(
                                "Est. {}",
                                settings::bytes(p.source_seconds.saturating_mul(bitrate * 125000))
                            ));
                        } else if let Some(size) = p.past_size {
                            parts.push(format!("Est. {}", settings::bytes(size)));
                        }
                    }
                    for (n, label) in [
                        (p.watched, "already watched"),
                        (p.unknown, "without a runtime"),
                        (p.saved, "already saved"),
                        (p.queued, "already queued"),
                        (p.filler, "filler skipped"),
                        (
                            p.missing,
                            match self.selection {
                                Selection::Season { .. } => "without a saved source",
                                Selection::Arc { .. } => "unavailable in this version",
                            },
                        ),
                    ] {
                        if n > 0 {
                            parts.push(format!("{n} {label}"));
                        }
                    }
                    parts.join("  ·  ")
                }
            }
        };
        if !hint.is_empty() {
            let summary = ui.label(RichText::new(hint).weak().size(12.));
            if !self.smart
                && let Some(Ok(plan)) = &self.preview
                && !plan.files.is_empty()
            {
                let mut details = vec![];
                if self.minutes > 0 {
                    details.push("Includes whole unwatched episodes at your playback speed.");
                }
                if self.options.quality.is_some() {
                    details.push("Size estimate uses a typical bitrate for the selected quality.");
                } else if plan.past_size.is_some() {
                    details.push("Size estimate uses previous downloads for this series.");
                }
                if !details.is_empty() {
                    summary.on_hover_text(details.join("\n"));
                }
            }
        }
        let label = match count {
            _ if self.smart => "Enable smart downloads".into(),
            0 => "Download".into(),
            1 => "Download 1 episode".into(),
            n => format!("Download {n} episodes"),
        };
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 36.),
            egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
            |ui| {
                if ui
                    .add_enabled(
                        count > 0 && self.folder.is_some(),
                        egui::Button::new(RichText::new(label).font(chrome::bold(13.)))
                            .min_size(vec2(90., 36.))
                            .fill(ui.visuals().widgets.hovered.bg_fill),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    return Some(true);
                }
                let cancel = chrome::quiet_button(ui, "Cancel", false);
                if self.scan.is_none()
                    && let Ok(info) = &self.existing
                    && let Some(bytes) = info.free
                    && ui.available_width() >= 120.
                {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} free", settings::bytes(bytes)))
                                .weak()
                                .size(12.),
                        );
                    });
                }
                cancel.then_some(false)
            },
        )
        .inner
    }
}

impl App {
    pub(in crate::app) fn batch_button(&mut self, ui: &mut Ui, anime: &Arc<Anime>, size: Vec2) {
        let label = if self.edition.shown || self.tv_arc_bounds(anime).is_some() {
            "Download arc"
        } else {
            "Download season"
        };
        if size.x == size.y {
            if chrome::square_sized(ui, "Download", label, true, size.y).clicked() {
                self.open_batch(ui.ctx(), anime);
            }
            return;
        }
        let (r, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let active = response.hovered() || response.has_focus();
        let t = chrome::transition(ui.ctx(), response.id.with("batch"), active, 0.13);
        let bg = ui
            .visuals()
            .window_fill
            .lerp_to_gamma(ui.visuals().widgets.hovered.bg_fill, t);
        ui.painter().rect(
            r,
            4.,
            bg,
            ui.visuals().window_stroke,
            egui::StrokeKind::Inside,
        );
        let fg = ui.visuals().text_color();
        let short = size.x < 100.;
        let text = ui.painter().layout_no_wrap(
            if short { "Download" } else { label }.to_owned(),
            egui::FontId::proportional(if size.y < 36. { 12. } else { 13. }),
            fg,
        );
        let center = r.center() + vec2(11., 0.);
        chrome::icon(
            ui,
            "Download",
            center - vec2(text.size().x / 2. + 14., 0.),
            fg,
        );
        ui.painter().galley(center - text.size() / 2., text, fg);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let response = if short {
            response.on_hover_text(label)
        } else {
            response
        };
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.open_batch(ui.ctx(), anime);
        }
    }

    pub(in crate::app) fn batch_contents(&mut self, ui: &mut Ui) -> bool {
        let Some(mut batch) = self.downloads.batch.take() else {
            return true;
        };
        match batch.show(self, ui) {
            Some(true) => batch.queue(self),
            Some(false) => {}
            None => {
                self.downloads.batch = Some(batch);
                return false;
            }
        }
        true
    }
}

// A batch ID keeps later, unrelated retries in the same folder separate.
// Queue entries retain the source, cut, target and selected tracks.
pub(super) struct Progress {
    pub id: u64,
    anime: Arc<Anime>,
    name: String,
    pending: HashSet<u32>,
    saved: Vec<u32>,
    skipped: Vec<u32>,
}

impl Progress {
    pub(super) fn finished(&mut self, n: u32) {
        if self.pending.remove(&n) {
            self.saved.push(n);
        }
    }
}

impl App {
    fn begin_batch(
        &mut self,
        anime: Arc<Anime>,
        name: String,
        pending: HashSet<u32>,
        skipped: Vec<u32>,
    ) -> u64 {
        let data = &mut self.downloads;
        // Keep active batches and a short history in this profile session.
        let active = self
            .transfer
            .iter()
            .chain(&data.queue)
            .filter_map(|t| t.batch.map(|(id, _)| id))
            .collect::<HashSet<_>>();
        let mut recent = 0;
        data.batches.retain(|row| {
            if active.contains(&row.id) {
                return true;
            }
            recent += 1;
            recent <= 2
        });
        data.batch_id = data.batch_id.wrapping_add(1);
        let id = data.batch_id;
        data.batches.push_front(Progress {
            id,
            anime,
            name,
            pending,
            saved: vec![],
            skipped,
        });
        data.batch_page = 0;
        id
    }

    fn retry_batch(&mut self, id: u64) {
        // The normal queue preflight checks the folder and all supported
        // extensions again, before any network request or write.
        for t in &mut self.downloads.queue {
            if matches!(t.phase, Phase::Failed(_))
                && t.batch.is_some_and(|(key, _)| key == id)
                && !t.private
            {
                t.phase = Phase::Queued;
            }
        }
    }

    pub(super) fn batch_status(&mut self, ui: &mut Ui) {
        if self.lib.private || self.downloads.batches.is_empty() {
            return;
        }
        let data = &mut self.downloads;
        settings::divider(ui);
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(32.);
            settings::section(ui, "Download batches");
            if data.batches.len() > 1 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chrome::square(
                        ui,
                        "Next",
                        "Older batch",
                        data.batch_page + 1 < data.batches.len(),
                    )
                    .clicked()
                    {
                        data.batch_page += 1;
                    }
                    if chrome::square(ui, "Previous", "Newer batch", data.batch_page > 0).clicked()
                    {
                        data.batch_page -= 1;
                    }
                    settings::hint(
                        ui,
                        format!("{} of {}", data.batch_page + 1, data.batches.len()),
                    );
                });
            }
        });
        let Some(p) = data.batches.get(data.batch_page) else {
            return;
        };
        let id = p.id;
        let mut failed = Vec::new();
        let mut pending = Vec::new();
        for t in self.transfer.iter().chain(&data.queue) {
            if let Some((key, n)) = t.batch
                && key == id
                && !t.private
            {
                if matches!(t.phase, Phase::Failed(_)) {
                    failed.push(n)
                } else {
                    pending.push(n)
                }
            }
        }
        let skipped =
            p.skipped.len() + p.pending.len().saturating_sub(failed.len() + pending.len());
        let counts = [
            (p.saved.len(), "saved"),
            (pending.len(), "pending"),
            (failed.len(), "failed"),
            (skipped, "skipped"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect::<Vec<_>>()
        .join(" · ");
        let mut retry = false;
        let wide = ui.available_width() >= 380.;
        let (mut numbers, remaining) =
            availability::range_preview(&mut failed, if wide { 8 } else { 4 });
        let failed_count = failed.len();
        let mut cover = None;
        let mut retry_action = |ui: &mut Ui| {
            let label = format!("Retry {failed_count} failed");
            retry = panels::action(ui, "Refresh", &label, false).clicked();
        };
        ui.horizontal(|ui| {
            if wide && !p.anime.cover.is_empty() {
                cover = Some((
                    ui.allocate_exact_size(vec2(32., 48.), egui::Sense::hover())
                        .0,
                    p.anime.clone(),
                ));
            }
            let button = wide && !failed.is_empty();
            let width = (ui.available_width() - if button { 155. } else { 0. }).max(100.);
            ui.allocate_ui_with_layout(
                vec2(width, 40.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 3.;
                    ui.add(
                        egui::Label::new(RichText::new(&p.name).font(chrome::bold(12.5)))
                            .truncate(),
                    )
                    .on_hover_text(&p.name);
                    settings::hint(ui, counts);
                },
            );
            if button {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    retry_action(ui)
                });
            }
        });
        if !wide && !failed.is_empty() {
            retry_action(ui);
        }
        let details = !pending.is_empty() || !p.saved.is_empty() || skipped > 0;
        let compact = wide && p.pending.len() + p.saved.len() + p.skipped.len() <= 16;
        let show = ui.id().with(("batch episodes", id));
        let mut open = ui.data(|d| d.get_temp::<bool>(show)).unwrap_or(false);
        if (remaining > 0 || (details && !compact))
            && chrome::disclosure(ui, "Episode details", "Episode details", open)
        {
            open = !open;
            ui.data_mut(|d| d.insert_temp(show, open));
        }
        if failed_count > 0 || (details && (compact || open)) {
            ui.horizontal_wrapped(|ui| {
                if failed_count > 0 {
                    if remaining > 0 {
                        if open {
                            numbers = availability::ranges(failed.clone());
                        } else {
                            numbers.push_str(&format!("  +{remaining} more"));
                        }
                    }
                    ui.label(RichText::new("Failed").font(chrome::bold(12.5)));
                    let unit = if failed_count == 1 {
                        "Episode"
                    } else {
                        "Episodes"
                    };
                    settings::hint(ui, format!("{unit} {numbers}"));
                }
                if details && (compact || open) {
                    let live = pending
                        .iter()
                        .chain(&failed)
                        .copied()
                        .collect::<HashSet<_>>();
                    let mut skipped = p.skipped.clone();
                    skipped.extend(p.pending.difference(&live));
                    ui.spacing_mut().item_spacing.x = 18.;
                    for (label, rows) in [
                        ("Pending", pending),
                        ("Saved", p.saved.clone()),
                        ("Skipped", skipped),
                    ] {
                        if !rows.is_empty() {
                            settings::hint(ui, format!("{label} · {}", availability::ranges(rows)));
                        }
                    }
                }
            });
        }
        if let Some((rect, anime)) = cover {
            self.poster(ui, &anime, rect, 1.);
        }
        if retry {
            self.retry_batch(id);
            ui.ctx().request_repaint();
        }
    }
}
