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
        let mut pending = HashSet::new();
        let mut edits = HashSet::new();
        for t in app.transfer.iter().chain(&app.downloads.queue) {
            if let Some((series, n)) = &t.episode
                && series.id == a.id
            {
                pending.insert(*n);
            }
            if let Some(file) = t.edit
                && file.series == a.id
            {
                edits.insert((&file.edit.id, file.source));
            }
        }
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
                for n in first..=last {
                    if *skip_filler && app.episode_data.badge(n, offset, a.original) == "Filler" {
                        preview.filler += 1;
                        continue;
                    }
                    let name = clean_name(&a.title, n);
                    if pending.contains(&n) {
                        preview.queued += 1;
                    } else if existing.contains(&name.to_lowercase()) {
                        preview.saved += 1;
                    } else if !automatic && !app.has_download_source(a.id, n) {
                        preview.missing += 1;
                    } else {
                        preview.files.push((name, Episode::Regular(n)));
                    }
                }
            }
            Selection::Arc { arc, source } => {
                let Some(arc) = *arc else { return Ok(preview) };
                for edit in edits::arc_rows(a.id, Some(arc)) {
                    let edit = app.pace_cuts().pick(edit);
                    let Some(file) = EditFile::new(a.id, edit, *source) else {
                        preview.missing += 1;
                        continue;
                    };
                    let name = file.name();
                    if edits.contains(&(&edit.id, *source)) {
                        preview.queued += 1;
                    } else if existing.contains(
                        &Path::new(&name)
                            .file_stem()
                            .unwrap()
                            .to_string_lossy()
                            .to_lowercase(),
                    ) {
                        preview.saved += 1;
                    } else {
                        preview.files.push((name, Episode::Edit(file)));
                    }
                }
            }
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
        let jobs = preview.files.into_iter().map(|(name, item)| {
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

fn number(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    ui.label(RichText::new(label).font(chrome::bold(11.5)));
    ui.add(chrome::input(
        egui::TextEdit::singleline(value)
            .id_salt(label)
            .char_limit(6)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(11, 9)),
    ))
    .changed()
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
                ui.columns(2, |cols| {
                    changed |= number(&mut cols[0], "From episode", first);
                    changed |= number(&mut cols[1], "To episode", last);
                });
                if !self.anime.original
                    && (app.episode_data.labels.has_filler()
                        || app.episode_data.rows.values().any(|r| r.filler))
                {
                    changed |= dialogs::switch(ui, "Skip filler", skip_filler);
                }
                if app.lib.manual_source {
                    changed |= dialogs::switch(
                        ui,
                        "Find missing sources automatically for this batch",
                        automatic,
                    );
                }
            }
            Selection::Arc { arc, source } => {
                ui.label(RichText::new("Arc").font(chrome::bold(11.5)));
                if let Some(new) = chrome::select_value(
                    ui,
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
                if let Some(arc) = *arc {
                    let choices = source_options(id, arc, app.pace_cuts());
                    if let Some(&(first, _)) = choices.first() {
                        if !choices.iter().any(|(i, _)| *i == *source) {
                            *source = first;
                            changed = true;
                        }
                        let text = &choices.iter().find(|(i, _)| *i == *source).unwrap().1;
                        ui.label(RichText::new("Source").font(chrome::bold(11.5)));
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
                    }
                }
            }
        }
        changed
    }

    fn show(&mut self, app: &App, ui: &mut Ui) -> Option<bool> {
        ui.spacing_mut().item_spacing = vec2(12., 7.);
        ui.add(egui::Label::new(RichText::new(&self.anime.title).weak().size(13.)).truncate())
            .on_hover_text(&self.anime.title);
        ui.add_space(9.);
        let edited = matches!(self.selection, Selection::Arc { .. });
        if !app.lib.private {
            if app.smart_options(self.anime.id, edited).0.is_some() {
                ui.label(
                    RichText::new("Smart downloads are on. Manage them in Settings > Storage.")
                        .weak()
                        .size(12.),
                );
                self.smart = false;
            } else {
                dialogs::switch(ui, "Use smart downloads for this series", &mut self.smart);
            }
            ui.add_space(4.);
        }
        if self.smart {
            smart::options(ui, &mut self.ahead, &mut self.limit_gb);
        } else {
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
                let which = if edited {
                    edits::name(self.anime.id).unwrap_or("this edit")
                } else {
                    "this series"
                };
                format!(
                    "Nen saves the next unwatched episodes of {which} in Nen Smart Downloads. Choose Keep in Storage to keep a video after you watch it."
                )
            }
        } else {
            match &self.preview {
                None => "Checking folder…".to_string(),
                Some(Err(message)) => message.clone(),
                Some(Ok(p)) => {
                    count = p.files.len();
                    let mut parts = Vec::new();
                    for (n, label) in [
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
            ui.label(RichText::new(hint).weak().size(12.));
        }
        let label = match count {
            _ if self.smart => "Turn on smart downloads".into(),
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
    pub(in crate::app) fn batch_button(&mut self, ui: &mut Ui, anime: &Arc<Anime>) {
        let label = if self.edition.shown || self.tv_arc_bounds(anime).is_some() {
            "Download arc"
        } else {
            "Download season"
        };
        let width = if self.edition.shown { 127. } else { 147. };
        let (r, response) = ui.allocate_exact_size(vec2(width, 36.), egui::Sense::click());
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
        chrome::icon(ui, "Download", r.left_center() + vec2(19., 0.), fg);
        ui.painter().text(
            r.center() + vec2(11., 0.),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(13.),
            fg,
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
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
