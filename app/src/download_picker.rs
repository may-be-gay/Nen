//! One confirmation for a single episode, including downloads from the player.
use super::*;
use egui::{RichText, vec2};
use serde_json::{Value, json};
use tracks::{Keep, Selection};

struct PlayerInfo {
    dir: PathBuf,
    resume: bool,
    tracks: Value,
    backdrop: Option<TextureHandle>,
    hide_by: Option<Instant>,
}

struct Current {
    source: Selected,
    details: Reply<(String, u64)>,
    info: Option<Result<(String, u64)>>,
}

pub(super) struct Picker {
    title: String,
    episode: Option<(Arc<Anime>, u32)>,
    edit: Option<EditFile>,
    original: Option<Current>,
    player: Option<PlayerInfo>,
    folder: Option<PathBuf>,
    remember: bool,
    options: Selection,
    releases: Vec<Release>,
    search: Option<Reply<Vec<Release>>>,
    error: Option<String>,
}

fn field<T: Copy + PartialEq>(ui: &mut Ui, label: &str, options: &[(T, String)], value: &mut T) {
    let Some((first, _)) = options.first() else {
        return;
    };
    let shown = options.iter().find(|(key, _)| *key == *value);
    if shown.is_none() {
        *value = *first;
    }
    settings::caption(ui, label);
    let text = &shown.unwrap_or(&options[0]).1;
    ui.add_enabled_ui(options.len() > 1, |ui| {
        if let Some(pick) = chrome::select_value(
            ui,
            label,
            text,
            chrome::bold(12.),
            37.,
            options.iter().map(|(k, name)| (*k, name.as_str())),
            *value,
        ) {
            *value = pick;
        }
    });
}

fn languages(kind: &str, file: Option<&Value>) -> Vec<(Keep, String)> {
    let subtitles = kind == "sub";
    let all = if subtitles {
        "All subtitles"
    } else {
        "All audio tracks"
    };
    let mut options = vec![(Keep::All, all.to_owned())];
    if subtitles {
        options.push((Keep::Off, "Off".to_owned()));
    }
    if let Some(file) = file {
        let tracks = file[kind].as_array().map(Vec::as_slice).unwrap_or_default();
        if tracks.is_empty() {
            return vec![(
                Keep::All,
                if subtitles {
                    "No subtitle tracks"
                } else {
                    "No audio tracks"
                }
                .into(),
            )];
        }
        for (i, track) in tracks.iter().enumerate() {
            let name = track["name"].as_str().unwrap_or("").trim();
            let code = track["lang"].as_str().unwrap_or("");
            let lang = tracks::language(code, name).map_or(code, |(_, lang)| lang);
            let mut text = match (lang, name) {
                ("" | "und", "") => format!("Track {}", i + 1),
                ("" | "und", _) => name.to_owned(),
                (_, "") => lang.to_owned(),
                _ if name.eq_ignore_ascii_case(lang) => lang.to_owned(),
                _ if name
                    .get(..lang.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(lang)) =>
                {
                    name.to_owned()
                }
                _ => format!("{lang} · {name}"),
            };
            if options.iter().any(|(_, other)| other == &text) {
                text.push_str(&format!(" · {}", i + 1));
            }
            options.push((Keep::Track(i), text));
        }
    } else {
        options.extend(
            catalog::sources::LANGUAGES
                .iter()
                .map(|&(code, name)| (Keep::Language(code), name.to_owned())),
        );
    }
    options
}

pub(super) fn controls(
    ui: &mut Ui,
    selected: &mut Selection,
    original: &str,
    qualities: &[u16],
    file: Option<&Value>,
    releases: &[Release],
) {
    let mut quality = vec![(None, original.to_owned())];
    quality.extend(qualities.iter().map(|&q| (Some(q), format!("{q}p"))));
    let quality_field = |ui: &mut Ui, selection: &mut Selection| {
        field(ui, "Quality", &quality, &mut selection.quality);
    };
    let audio_options = |selection: Selection| {
        let original = file.filter(|_| selection.quality.is_none());
        let mut choices = languages("audio", original);
        // Unknown release tags are not proof that a language is missing.
        if original.is_none() && !releases.is_empty() {
            choices.retain(|(value, _)| match value {
                Keep::Language(code) => {
                    *value == selection.audio
                        || releases.iter().any(|r| {
                            (selection.quality.is_none() || selection.quality == r.quality())
                                && r.audio.rank(code) < 3
                        })
                }
                _ => true,
            });
        }
        choices
    };
    let language_fields = |ui: &mut [Ui], selection: &mut Selection| {
        let file = file.filter(|_| selection.quality.is_none());
        field(
            &mut ui[0],
            "Audio",
            &audio_options(*selection),
            &mut selection.audio,
        );
        field(
            &mut ui[1],
            "Subtitles",
            &languages("sub", file),
            &mut selection.subtitles,
        );
    };
    if ui.available_width() >= 425. {
        ui.columns(3, |cols| {
            quality_field(&mut cols[0], selected);
            language_fields(&mut cols[1..], selected);
        });
    } else {
        quality_field(ui, selected);
        if ui.available_width() >= 280. {
            ui.columns(2, |cols| language_fields(cols, selected));
        } else {
            let file = file.filter(|_| selected.quality.is_none());
            field(ui, "Audio", &audio_options(*selected), &mut selected.audio);
            field(
                ui,
                "Subtitles",
                &languages("sub", file),
                &mut selected.subtitles,
            );
        }
    }
}

impl Picker {
    fn new(app: &App, title: String) -> Self {
        Self {
            title,
            episode: None,
            edit: None,
            player: None,
            original: None,
            folder: app.default_download_folder(),
            remember: false,
            options: Selection::default(),
            releases: vec![],
            search: None,
            error: None,
        }
    }

    fn tv(app: &App, a: &Anime, ep: u32) -> Self {
        let mut picker = Self::new(app, format!("{} · Episode {ep}", a.title));
        picker.episode = Some((Arc::new(a.clone()), ep));
        if !app.lib.manual_source {
            let a = a.clone();
            let policy = app.lib.source_policy(a.id, ep);
            let adult = app.lib.show_adult;
            let audio = app.lib.audio_for(a.id).to_owned();
            picker.search = Some(request(&app.repaint, move || {
                let query = catalog::sources::query(&a, ep);
                let mut rows =
                    catalog::sources::search(a, ep, &query, &audio, adult, &policy.provider)?;
                policy.filter(&mut rows);
                rows.retain(|row| row.target.is_some() && row.seeds > 0 && row.quality().is_some());
                Ok(rows)
            }));
        }
        picker
    }

    fn edited(app: &App, file: EditFile) -> Self {
        let mut picker = Self::new(
            app,
            format!(
                "{} · {}",
                edits::name(file.series).unwrap_or(""),
                file.edit.label(app.edit_titles(file.series, file.edit))
            ),
        );
        picker.edit = Some(file);
        picker
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.search {
            match reply(rx) {
                Ok(None) => {}
                result => {
                    self.releases = result.ok().flatten().unwrap_or_default();
                    self.search = None;
                }
            }
        }
        if let Some(current) = &mut self.original
            && current.info.is_none()
        {
            match reply(&current.details) {
                Ok(Some(data)) => current.info = Some(Ok(data)),
                Err(error) => current.info = Some(Err(error)),
                _ => {}
            }
        }
    }

    fn choice(&self, app: &App) -> Option<&Release> {
        self.options
            .pick_release(&self.releases, &app.lib.qualities)
    }

    fn use_saved(&self, app: &App) -> bool {
        self.episode.as_ref().is_some_and(|(a, n)| {
            app.has_download_source(a.id, *n)
                && (app.lib.manual_source
                    || self.options.quality.is_none()
                        && self.options.audio == Keep::All
                        && app
                            .lib
                            .entries
                            .get(&a.id)
                            .and_then(|e| e.sources.get(n))
                            .is_some_and(|saved| app.lib.saved_audio_matches(a.id, &saved.0)))
        })
    }

    fn original(&self) -> Option<&Current> {
        self.original
            .as_ref()
            .filter(|_| self.options.quality.is_none())
    }

    fn validate(&self, app: &App) -> Result<bool> {
        if let Some(current) = self.original() {
            return match &current.info {
                None => Ok(false),
                Some(Ok(_)) => Ok(true),
                Some(Err(e)) => Err(e.clone()),
            };
        }
        if self.edit.is_some() || self.use_saved(app) || self.choice(app).is_some() {
            return Ok(true);
        }
        if self.search.is_some() {
            return Ok(false);
        }
        Err("No matching source. Try another quality or audio language.".into())
    }

    fn queue(&mut self, app: &mut App) -> Result<()> {
        let dir = self
            .folder
            .as_ref()
            .filter(|p| safe_folder(p, &app.root))
            .ok_or("Choose a folder outside Nen’s data folder.")?;
        let mut job = if let Some(file) = self.edit {
            Transfer::edited(
                file,
                dir.join(file.name()),
                app.lib.private,
                app.playing.as_ref(),
            )
        } else {
            let (a, n) = self.episode.as_ref().ok_or("Missing episode.")?;
            let path = dir.join(clean_name(&a.title, *n));
            let mut job = Transfer::queued(path, self.episode.clone(), app.lib.private);
            if let Some(current) = self.original() {
                let (name, length) = current
                    .info
                    .as_ref()
                    .and_then(|x| x.as_ref().ok())
                    .ok_or("Source unavailable.")?;
                let ext = Path::new(name).extension().ok_or("No video extension.")?;
                job.destination = job.destination.with_added_extension(ext);
                job.expected = *length;
                job.selected = Some(current.source.clone());
            } else if !self.use_saved(app) {
                job.release = Some(Box::new(
                    self.choice(app).ok_or("No matching source.")?.clone(),
                ));
            }
            job
        };
        job.options = self.options;
        if job.already_saved() {
            return Err(EXISTS.into());
        }
        if app
            .transfer
            .iter()
            .chain(&app.downloads.queue)
            .any(|other| other.same_target(&job))
        {
            return Err("This episode is already in Downloads.".into());
        }
        if self.remember && !app.lib.private {
            app.lib.download_folder = Some(dir.clone());
            app.dirty = true;
        }
        app.queue_downloads(std::iter::once(job));
        Ok(())
    }

    fn show(&mut self, app: &App, ui: &mut Ui) -> Option<bool> {
        self.poll();
        ui.spacing_mut().item_spacing = vec2(12., 7.);
        ui.add(egui::Label::new(RichText::new(&self.title).weak().size(13.)).truncate())
            .on_hover_text(&self.title);
        ui.add_space(9.);
        let file = self
            .player
            .as_ref()
            .map(|p| &p.tracks)
            .filter(|f| f.is_object());
        let height = file.and_then(|f| f["height"].as_u64()).filter(|h| *h > 0);
        let original = if let Some(h) = height {
            format!("Original · {h}p")
        } else if self.edit.is_some() || self.original.is_some() || app.lib.manual_source {
            "Original".into()
        } else {
            "Automatic".into()
        };
        let mut qualities: Vec<_> = self
            .releases
            .iter()
            .filter_map(Release::quality)
            .filter(|q| Some(u64::from(*q)) != height)
            .collect();
        qualities.sort_unstable_by(|a, b| b.cmp(a));
        qualities.dedup();
        let previous = self.options;
        controls(
            ui,
            &mut self.options,
            &original,
            &qualities,
            file,
            &self.releases,
        );
        if previous != self.options {
            self.error = None;
        }
        ui.add_space(8.);
        settings::caption(ui, "Download folder");
        if let Some(dir) = folder::picker(ui, self.folder.as_deref(), "No folder selected") {
            self.folder = Some(dir);
            self.error = None;
        }
        if !app.lib.private && self.folder.is_some() && self.folder != app.lib.download_folder {
            dialogs::switch(ui, "Use this folder by default", &mut self.remember);
        }
        let ready = self.validate(app);
        let error = self.error.as_ref().or_else(|| ready.as_ref().err());
        if let Some(message) = error {
            ui.label(
                RichText::new(message)
                    .size(12.)
                    .color(ui.visuals().error_fg_color),
            );
        }
        ui.add_space(8.);
        ui.separator();
        ui.add_space(5.);
        let hint = if ready == Ok(false) {
            "Checking sources…".to_owned()
        } else if let Some(edit) = self.edit {
            format!(
                "1 video · {}",
                edition::download_label(edit.series, edit.source)
            )
        } else if let Some(current) = self.original() {
            match &current.info {
                Some(Ok((_, length))) if self.options == Selection::default() => {
                    format!("1 video · {}", settings::bytes(*length))
                }
                _ => "1 video".into(),
            }
        } else if !self.use_saved(app)
            && let Some(q) = self.choice(app).and_then(Release::quality)
        {
            format!("1 video · {q}p")
        } else {
            "1 video".into()
        };
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 36.),
            egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
            |ui| {
                if ui
                    .add_enabled(
                        ready == Ok(true) && self.folder.is_some(),
                        egui::Button::new(RichText::new("Download").font(chrome::bold(13.)))
                            .min_size(vec2(96., 36.))
                            .fill(ui.visuals().widgets.hovered.bg_fill),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    return Some(true);
                }
                let cancel = chrome::quiet_button(ui, "Cancel", false);
                if ui.available_width() >= 100. {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&hint).weak().size(12.)).truncate())
                            .on_hover_text(hint);
                    });
                }
                cancel.then_some(false)
            },
        )
        .inner
    }
}

impl Downloads {
    pub(in crate::app) fn set_backdrop(&mut self, ctx: &Context, image: egui::ColorImage) {
        if let Some(player) = self.picker.as_mut().and_then(|p| p.player.as_mut()) {
            player.backdrop = Some(ctx.load_texture("paused frame", image, Default::default()));
        }
    }
}

impl App {
    pub(in crate::app) fn download_episode(&mut self, a: &Anime, ep: u32) {
        if !self.can_download_episode(a, ep) {
            return;
        }
        if self.lib.manual_source && !self.has_download_source(a.id, ep) {
            self.player_notice(MANUAL_DOWNLOAD);
            return;
        }
        self.downloads.picker = Some(Picker::tv(self, a, ep));
        self.open_dialog(Dialog::Download);
    }

    pub(in crate::app) fn download_edit(
        &mut self,
        series: u64,
        edit: &'static Edit,
        source: usize,
    ) {
        let Some(file) = EditFile::new(series, edit, source) else {
            return;
        };
        self.downloads.picker = Some(Picker::edited(self, file));
        self.open_dialog(Dialog::Download);
    }

    pub(in crate::app) fn download_request(&mut self, tracks: &str) {
        if self.downloads.picker.is_some() || self.source_switch.is_some() {
            return;
        }
        let Some(p) = &self.playing else { return };
        let mut picker = match &p.item {
            Item::Local(_) => return,
            Item::Series(a, n) => {
                let (Some(t), Some(index)) = (&self.torrent, self.file_choice) else {
                    self.player_notice(
                        "No active source. Download this episode from the episode list.",
                    );
                    return;
                };
                let mut picker = Picker::tv(self, a, *n);
                let endpoint = t.endpoint();
                picker.original = Some(Current {
                    source: Selected::new(t, index),
                    details: request(&self.repaint, move || file_info(&endpoint, index)),
                    info: None,
                });
                picker
            }
            Item::Edit(a, edit, source) => {
                let Some(file) = EditFile::new(a.id, edit, *source) else {
                    return;
                };
                Picker::edited(self, file)
            }
        };
        let resume = !self.together.connected() && !p.paused;
        if resume
            && p.player
                .control(json!(["set_property", "pause", true]))
                .is_err()
        {
            return;
        }
        let _ = p.player.control(json!(["source-backdrop"]));
        p.player.host.suspend_input();
        picker.player = Some(PlayerInfo {
            dir: p.player.preview_dir().to_owned(),
            resume,
            tracks: serde_json::from_str(tracks).unwrap_or_default(),
            backdrop: None,
            hide_by: Some(Instant::now() + Duration::from_millis(120)),
        });
        self.downloads.picker = Some(picker);
        self.open_dialog(Dialog::Download);
        self.repaint.request_repaint();
    }

    pub(in crate::app) fn player_download_screen(&mut self, ctx: &Context) -> bool {
        let Some(picker) = &mut self.downloads.picker else {
            return false;
        };
        if self.dialog != Some(Dialog::Download) {
            self.dismiss_download();
            return false;
        }
        let Some(info) = &mut picker.player else {
            return false;
        };
        let Some(p) = self
            .playing
            .as_ref()
            .filter(|p| p.player.preview_dir() == info.dir)
        else {
            self.dismiss_download();
            self.dialog = None;
            return false;
        };
        if let Some(deadline) = info.hide_by {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if info.backdrop.is_none() && !remaining.is_zero() {
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.dismiss_download();
                    self.dialog = None;
                } else {
                    ctx.request_repaint_after(remaining);
                }
                return true;
            }
            p.player.host.hide();
            info.hide_by = None;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ctx, |ui| {
                if let Some(frame) = &info.backdrop {
                    Self::paused_backdrop(ui, frame);
                }
            });
        self.show_dialog(ctx, Dialog::Download);
        true
    }

    pub(in crate::app) fn download_contents(&mut self, ui: &mut Ui) -> bool {
        let Some(mut picker) = self.downloads.picker.take() else {
            return true;
        };
        let close = match picker.show(self, ui) {
            Some(true) => match picker.queue(self) {
                Ok(()) => true,
                Err(e) => {
                    picker.error = Some(e);
                    false
                }
            },
            Some(false) => true,
            None => false,
        };
        self.downloads.picker = Some(picker);
        close
    }

    pub(in crate::app) fn dismiss_download(&mut self) {
        if let Some(info) = self.downloads.picker.take().and_then(|p| p.player)
            && let Some(p) = self
                .playing
                .as_ref()
                .filter(|p| p.player.preview_dir() == info.dir)
        {
            if info.resume && !self.together.connected() {
                let _ = p.player.control(json!(["set_property", "pause", false]));
            }
            self.send_window_state();
            self.repaint.request_repaint();
        }
    }
}
