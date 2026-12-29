//! Playback and detail controls for the two curated alternate editions.
use super::*;
use egui::{FontId, Rect, Sense, vec2};

#[derive(Default)]
pub(super) struct View {
    pub(super) shown: bool,
    pub(super) pending: Option<&'static Edit>,
    pub(super) stream: Option<Box<Torrent>>,
    pub(super) attempts: Attempts,
    pub(super) arc: Option<&'static str>,
    private_cuts: Option<edits::Cuts>,
    scroll_to: Option<&'static str>,
}
#[derive(Default)]
pub(super) struct Attempts {
    tried: Vec<usize>,
    pub(super) manual: bool,
}
impl View {
    pub(super) fn new(lib: &Library, id: u64) -> Self {
        let shown = edits::name(id).is_some() && lib.preferred_edits.contains(&id);
        Self {
            shown,
            scroll_to: lib
                .entries
                .get(&id)
                .and_then(|e| e.last_edit())
                .map(Edit::episode_id),
            ..Default::default()
        }
    }
}

pub(super) const RELEASE: usize = 3;
pub(super) const DRIVE: usize = 2;

pub(super) fn source_name(id: u64, index: usize) -> &'static str {
    match (id, index) {
        (edits::ONE_PIECE, 0) => "Original MKV",
        (edits::BLEACH, 0) | (edits::ONE_PIECE, 1) => "English subtitles",
        (edits::BLEACH, DRIVE) => "Google Drive · Dual audio",
        (edits::ONE_PIECE, RELEASE) => "One Pace torrent",
        (edits::BLEACH, RELEASE) => "Concentrated Bleach torrent",
        _ => "English dub",
    }
}

pub(super) fn download_label(id: u64, source: usize) -> String {
    let name = source_name(id, source);
    if source == RELEASE || (id == edits::BLEACH && source == DRIVE) {
        name.to_owned()
    } else {
        format!("Pixeldrain · {name}")
    }
}

#[derive(Clone, Copy)]
enum RowAction {
    Note,
    Download(usize),
    Queue(personal::QueueAction),
}

fn download_menu(
    row: &egui::Response,
    button: &egui::Response,
    app: &App,
    a: &Anime,
    edit: &Edit,
) -> Option<RowAction> {
    let on_row = action_menu::requested(row);
    let popup = if on_row {
        action_menu::context_popup(row)
    } else if button.clicked() || button.secondary_clicked() || button.context_menu_opened() {
        let popup = egui::Popup::menu(button).align(egui::RectAlign::BOTTOM_END);
        if button.secondary_clicked() {
            popup.open_memory(Some(true.into()))
        } else {
            popup
        }
    } else {
        return None;
    };
    let mut downloads = Menu::new();
    for i in edit
        .release
        .iter()
        .map(|_| RELEASE)
        .chain(0..edit.sources.len())
    {
        let icon = match (a.id, i) {
            (_, RELEASE) => "Download",
            (edits::BLEACH, DRIVE) => "Cloud",
            (edits::ONE_PIECE, 0) => "Player",
            (edits::BLEACH, 0) | (edits::ONE_PIECE, 1) => "Subtitles",
            _ => "Audio",
        };
        downloads.add(RowAction::Download(i), icon, download_label(a.id, i));
    }
    if on_row && !app.lib.private {
        let mut menu = Menu::new();
        app.queue_options(
            &mut menu,
            &personal::Video::edited(a, edit),
            RowAction::Queue,
        );
        menu.panel("Download", "Download episode", downloads);
        menu.divide();
        menu.add(RowAction::Note, "Note", "Personal note");
        menu.show(popup, None)
    } else {
        downloads.show(popup, Some("Download episode"))
    }
}

pub(super) fn source_order(id: u64, edit: &Edit, language: &str) -> &'static [usize] {
    // An automatic retry should not switch the dialogue language.
    match (id, language) {
        (edits::BLEACH, "eng") if edit.release.is_some() => &[RELEASE, 1, DRIVE],
        (edits::BLEACH, _) if edit.release.is_some() => &[RELEASE, 0, DRIVE],
        (edits::BLEACH, "eng") => &[1, DRIVE],
        (edits::BLEACH, _) => &[0, DRIVE],
        (_, "eng") if edit.sources.len() >= 3 => &[RELEASE, 2, 0],
        _ => &[RELEASE, 0, 1],
    }
}

pub(super) fn release_file(edit: &Edit, files: &Files) -> Result<usize> {
    if edit.id.starts_with("cb-") {
        // Require the editor's full dual-audio MKV name. The TV show and
        // other recuts reuse numbers. Edit 47 has a space before ".mkv".
        let stem = format!(
            "{} - {}",
            edit.release_number(),
            edit.title.replace(" / ", "; ")
        );
        return unique_file(files, |name| {
            name.strip_suffix(".mkv")
                .is_some_and(|s| s.trim_end() == stem)
        });
    }
    let checksum = edit
        .sources
        .first()
        .and_then(|source| source.split_once("?crc32="))
        .map(|(_, value)| value)
        .filter(|v| v.len() == 8 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Missing One Pace checksum.")?;
    let tag = format!("[{checksum}]");
    // This pack labels the file with its byte count instead of the CRC.
    // Require the reviewed release, edit, checksum and complete basename.
    let size_label = edit.id == "punk-hazard-13"
        && checksum == "964FB36B"
        && edit
            .release
            .as_ref()
            .is_some_and(|(hash, _)| hash == "bcdff039cd7c01f2ffb78799b4082d91de25b2fb");
    unique_file(files, |name| {
        (name.ends_with(".mkv") && name.to_ascii_uppercase().contains(&tag))
            || (size_label && name == "[One Pace][679-680] Punk Hazard 13 [720p][316829437].mkv")
    })
}

fn unique_file(files: &Files, matches: impl Fn(&str) -> bool) -> Result<usize> {
    let mut matching = files
        .iter()
        .filter(|(_, path)| matches(path.rsplit(['/', '\\']).next().unwrap_or_default()));
    match (matching.next(), matching.next()) {
        (Some((index, _)), None) => Ok(*index),
        _ => Err("This release does not identify a unique file for this edit.".into()),
    }
}

// Resolve only project links embedded in the reviewed catalog. Never pass
// an arbitrary redirect, HTML page, or a search result to mpv as a recut.
fn pixel_file(location: &str) -> Option<String> {
    let url = url::Url::parse(location.trim()).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https" || !matches!(host, "pixeldrain.com" | "pixeldrain.net") {
        return None;
    }
    let id = url.path().strip_prefix("/u/")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(format!("https://{host}/api/file/{id}"))
}

fn drive_url(source: &str) -> Option<String> {
    let id = source
        .strip_prefix("https://drive.google.com/file/d/")?
        .strip_suffix("/view")?;
    if !(20..=80).contains(&id.len())
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return None;
    }
    Some(format!(
        "https://drive.usercontent.google.com/download?id={id}&export=download&confirm=t"
    ))
}

fn drive_partial(data: &[u8]) -> bool {
    // 32 bytes of Matroska data, then curl's status and Content-Range.
    data.starts_with(b"\x1aE\xdf\xa3")
        && data
            .get(32..)
            .and_then(|tail| tail.strip_prefix(b"206 bytes 0-31/"))
            .and_then(|n| std::str::from_utf8(n).ok()?.parse::<u64>().ok())
            .is_some_and(|total| total > 32)
}

// Only repeat a lookup for a temporary gateway error. Never retry a
// provider limit, a verification page, or a response without byte ranges.
fn lookup(probe: impl Fn() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    probe().or_else(|error| {
        if ["502", "503", "504"]
            .iter()
            .any(|code| error.trim_end().ends_with(code))
        {
            thread::sleep(Duration::from_millis(500));
            probe()
        } else {
            Err(error)
        }
    })
}

pub(super) fn resolve_drive(source: &str) -> Result<String> {
    let url = drive_url(source).ok_or("Invalid Google Drive release.")?;
    // Reject a quota page, a sign-in prompt or a server ignoring ranges.
    // Only an explicit download needs the complete MKV.
    let probe = || {
        catalog::fetch(
            &url,
            None,
            &[
                "--range",
                "0-31",
                "--max-filesize",
                "32",
                "--max-time",
                "9",
                "--write-out",
                "%{http_code} %header{content-range}",
            ],
        )
    };
    let sample = lookup(probe).map_err(|error| {
        if error.contains("403") || error.contains("429") {
            "Google Drive declined the request. Try again later."
        } else {
            "Google Drive could not open this edit. Try again later."
        }
    })?;
    if !drive_partial(&sample) {
        return Err("Google Drive cannot stream this file right now.".into());
    }
    Ok(url)
}

pub(super) fn resolve(source: &str) -> Result<String> {
    if source.starts_with("https://pixeldrain.com/api/filesystem/") && source.ends_with(".mp4") {
        return Ok(source.into());
    }
    if !source.starts_with("https://onepace.net/go/") {
        return Err("Unsupported edit source.".into());
    }
    let location = lookup(|| {
        catalog::fetch(
            source,
            None,
            &[
                "--head",
                "--output",
                "NUL",
                "--write-out",
                "%{redirect_url}",
                "--max-time",
                "9",
            ],
        )
    })
    .map_err(|_| "Could not reach One Pace. Try again later.")?;
    let location = String::from_utf8_lossy(&location);
    if location.starts_with("https://onepace.net/go/verify?") {
        return Err("One Pace requires verification in a browser.".into());
    }
    pixel_file(&location).ok_or_else(|| "Source unavailable.".into())
}

impl App {
    pub(super) fn pace_cuts(&self) -> &edits::Cuts {
        if self.lib.private
            && let Some(cuts) = &self.edition.private_cuts
        {
            return cuts;
        }
        &self.lib.player.one_pace
    }

    fn select_cut(&mut self, row: &Edit, extended: bool) {
        if self.lib.private {
            self.edition
                .private_cuts
                .get_or_insert_with(|| self.lib.player.one_pace.clone())
                .select(row, extended);
        } else {
            self.lib.player.one_pace.select(row, extended);
            self.dirty = true;
        }
    }

    pub(super) fn hide_edit(&self, id: u64, edit: Option<&Edit>) -> bool {
        self.lib.spoiler_protection
            && !edit.is_some_and(|edit| {
                self.lib
                    .entries
                    .get(&id)
                    .is_some_and(|e| e.edits.finished(edit))
            })
    }

    pub(super) fn edit_titles(&self, id: u64, edit: &Edit) -> bool {
        self.lib.episode_names && !self.hide_edit(id, Some(edit))
    }

    pub(super) fn start_edit(&mut self, ctx: &Context, edit: &'static Edit) {
        if let Err(message) = crate::network::status()
            && !self.has_smart_edit(edit)
        {
            self.notice = message.into();
            return;
        }
        if self.together.connected() {
            self.notice = "Leave Watch together to play a fan edit.".into();
            return;
        }
        let Some(a) = self.selected.as_ref() else {
            return;
        };
        if !self.lib.private
            && !self.personal.replaying_edit(a.id, edit)
            && self
                .lib
                .entries
                .get(&a.id)
                .is_some_and(|e| e.status == "COMPLETED")
        {
            self.edition.pending = Some(edit);
            self.watch = watch::Action::Rewatch;
            self.open_dialog(Dialog::Watch);
            return;
        }
        self.open_edit(ctx, edit);
    }

    pub(super) fn open_edit(&mut self, ctx: &Context, edit: &'static Edit) {
        let Some(id) = self.selected.as_ref().map(|a| a.id) else {
            return;
        };
        if edit.index(id).is_none() || self.together.connected() {
            return;
        }
        if self.check_advisory(ctx, Some(edit)) {
            return;
        }
        self.stop_for_next();
        self.cancel_source();
        self.recovery = Default::default();
        self.edition.shown = true;
        self.edition.attempts = Default::default();
        self.edition.pending = Some(edit);
        if self.edition.arc.is_some() {
            self.edition.arc = Some(&edit.arc);
        }
        self.edition.scroll_to = Some(edit.episode_id());
        if self.play_smart_edit(edit) {
            return;
        }
        if self.lib.manual_source {
            self.dialog = Some(Dialog::Sources);
        } else {
            self.try_edit_source(ctx, None);
        }
    }
    pub(super) fn current_edit_source(&self) -> Option<usize> {
        if let Item::Edit(_, _, index) = self.source_switch.as_ref()?.original.item {
            Some(index)
        } else {
            None
        }
    }
    pub(super) fn next_edit_source(&self, id: u64, edit: &Edit) -> Option<usize> {
        if self.lib.manual_source || self.source_switch.is_some() || self.edition.attempts.manual {
            return None;
        }
        source_order(id, edit, self.lib.audio_for(id))
            .iter()
            .copied()
            .find(|i| {
                !self.edition.attempts.tried.contains(i)
                    && (*i == RELEASE || *i < edit.sources.len())
            })
    }

    pub(super) fn try_edit_source(&mut self, ctx: &Context, choice: Option<usize>) {
        self.edition.stream = None;
        if let Err(message) = crate::network::status() {
            self.source_error(message.into());
            return;
        }
        let (Some(edit), Some(series)) = (self.edition.pending, self.selected.as_ref()) else {
            return;
        };
        let id = series.id;
        let index = choice.or_else(|| self.next_edit_source(id, edit));
        let Some(i) = index else {
            self.dialog = Some(Dialog::SourceError);
            self.notice =
                "Could not play this edit. Choose another version or try again later.".into();
            return;
        };
        self.edition.attempts.manual = choice.is_some();
        if !self.edition.attempts.tried.contains(&i) {
            self.edition.attempts.tried.push(i);
        }
        self.generation += 1;
        let g = self.generation;
        self.dialog = Some(Dialog::Finding);
        self.notice.clear();
        if i == RELEASE
            && let Some((hash, mirror)) = &edit.release
        {
            let stream = match Torrent::edited(&self.root, id, hash, *mirror) {
                Ok(t) => t,
                Err(error) => return self.edit_failed(ctx, error),
            };
            let request = stream.files_request();
            self.edition.stream = Some(Box::new(stream));
            self.work(ctx, move || {
                Msg::EditFile(g, request().and_then(|files| release_file(edit, &files)))
            });
        } else if let Some(source) = edit.sources.get(i) {
            self.work(ctx, move || {
                let result = if id == edits::BLEACH && i == DRIVE {
                    resolve_drive(source)
                } else {
                    resolve(source)
                };
                Msg::EditSource(g, i, result)
            });
        } else {
            self.source_error("This edit has no such version.".into());
        }
    }
    pub(super) fn edit_file(&mut self, ctx: &Context, result: Result<usize>) {
        let Some(stream) = &mut self.edition.stream else {
            return;
        };
        match result {
            Ok(index) => {
                stream.edit_index = Some(index);
                let request = stream.select_file(index, self.lib.cache_limit_gb);
                let g = self.generation;
                self.work(ctx, move || Msg::EditSource(g, RELEASE, request()));
            }
            Err(error) => self.edit_failed(ctx, error),
        }
    }
    fn edit_failed(&mut self, ctx: &Context, error: String) {
        self.edition.stream = None;
        if self.edition.attempts.manual || self.lib.manual_source || self.source_switch.is_some() {
            self.source_error(error);
        } else {
            self.try_edit_source(ctx, None);
        }
    }
    pub(super) fn edit_resolved(&mut self, ctx: &Context, index: usize, result: Result<String>) {
        let (Some(edit), Some(series)) = (self.edition.pending, self.selected.as_deref()) else {
            return;
        };
        if self.dialog != Some(Dialog::Finding) || edit.index(series.id).is_none() {
            return;
        }
        match result {
            Ok(url) => {
                let id = series.id;
                self.play(Item::Edit(series.clone(), edit, index), url.as_ref());
                if let Some(player) = &mut self.playing {
                    player.edit_stream = self.edition.stream.take();
                    player.edit_url = (index != RELEASE).then_some(url);
                    self.edition.pending = None;
                } else if index == RELEASE || self.next_edit_source(id, edit).is_some() {
                    self.edit_failed(ctx, self.notice.clone());
                } else {
                    self.edition.stream = None;
                }
            }
            Err(message) if series.id == edits::BLEACH && index == DRIVE => {
                self.source_error(message)
            }
            Err(message) => self.edit_failed(ctx, message),
        }
    }

    pub(super) fn edition_selector(&mut self, ui: &mut Ui, a: &Anime, name: &str) {
        for (edited, label) in [(false, "Original"), (true, name)] {
            let active = self.edition.shown == edited;
            if chrome::tab(ui, label, active) && !active {
                self.edition.shown = edited;
                self.episodes_open = true;
                self.episode_data.scroll_to = None;
                self.edition.scroll_to = None;
                if !self.lib.private {
                    if edited {
                        self.lib.preferred_edits.insert(a.id);
                    } else {
                        self.lib.preferred_edits.remove(&a.id);
                    }
                    self.dirty = true;
                }
            }
        }
    }
    pub(super) fn arc_selector(&mut self, ui: &mut Ui, id: u64, reserve: f32) {
        let arcs =
            std::iter::once((None, "All arcs")).chain(edits::arcs(id).map(|arc| (Some(arc), arc)));
        ui.allocate_ui_with_layout(
            vec2((ui.available_width() - reserve).clamp(72., 184.), 36.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                if let Some(arc) = chrome::select_value(
                    ui,
                    "Arc",
                    self.edition.arc.unwrap_or("All arcs"),
                    FontId::proportional(12.),
                    36.,
                    arcs,
                    self.edition.arc,
                ) {
                    self.edition.arc = arc;
                    self.edition.scroll_to = None;
                }
            },
        );
    }

    pub(super) fn edit_key(url: &str) -> u64 {
        // Separate edition stills from TV images. Reserve bit 62 for blur.
        (1 << 63) | (1 << 61) | (egui::Id::new(url).value() & ((1 << 61) - 1))
    }

    fn edit_preview(&mut self, ui: &Ui, rect: Rect, a: &Anime, edit: &Edit, watched: bool) {
        if let Some(url) = &edit.still {
            let key = Self::edit_key(url);
            if self.episode_preview(ui, rect, key, url, watched) {
                return;
            }
        }
        if let Some(n) = edit.preview_episode() {
            self.episode_page(ui.ctx(), a, crate::episodes::metadata::page(n));
            self.tv_preview(ui, rect, a, n, watched);
        }
    }

    pub(super) fn edition_rows(&mut self, ui: &mut Ui, a: &Anime, open: f32) {
        if self.together.connected() {
            ui.weak("Solo playback only");
        } else if let Some(entry) = self.lib.entries.get(&a.id)
            && !entry.watched.is_empty()
        {
            let next = entry.required_tv_episode();
            if chrome::quiet_button(ui, &format!("Waiting for TV episode {next}"), true) {
                self.edition.shown = false;
                self.hide_filler = false;
                self.show_all_episodes = true;
                self.episode_data.scroll_to = Some(next);
            }
        }
        let (offset, rows) = edits::arc_with_offset(a.id, self.edition.arc);
        let descending = self.descending;
        let index = |i: usize| if descending { rows.len() - 1 - i } else { i };
        let width = ui.available_width();
        let (height, size) = self.episode_size(ui);
        let (panel, _) = ui.allocate_exact_size(
            vec2(width, height * rows.len() as f32 * open),
            Sense::hover(),
        );
        let row = |n: usize| {
            Rect::from_min_size(panel.min + vec2(0., height * n as f32), vec2(width, height))
        };
        if let Some(target) = self.edition.scroll_to.take()
            && let Some(i) = rows.iter().position(|e| e.id == target)
            && !ui.clip_rect().contains_rect(row(index(i)))
        {
            ui.scroll_to_rect(row(index(i)), Some(egui::Align::Center));
        }
        let clip = panel.intersect(ui.clip_rect());
        let start = ((clip.top() - panel.top()) / height).floor() as usize;
        let end = ((clip.bottom() - panel.top()) / height).ceil() as usize;
        // A click that dismisses the download menu must not also start playback.
        let popup_open = egui::Popup::is_any_open(ui.ctx());
        for i in start..end.min(rows.len()) {
            let position = index(i);
            let listing = &rows[position];
            let edit = self.pace_cuts().pick(listing);
            let number = offset + position + 1;
            let rect = row(i);
            let enabled = self.episodes_open && !self.together.connected();
            // Keep the download button outside the play target.
            let download =
                Rect::from_center_size(rect.right_center() - vec2(24., 0.), vec2(32., 32.));
            let cut = listing.extended.is_some().then(|| {
                let width = if width < 480. { 96. } else { 116. };
                Rect::from_center_size(
                    download.left_center() - vec2(width / 2. + 8., 0.),
                    vec2(width, 30.),
                )
            });
            let play = rect.with_max_x(cut.map_or(download.left(), |r| r.left()) - 4.);
            let response = ui.interact(
                play.intersect(panel),
                ui.id().with(("edit", a.id, &listing.id)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let painter = ui.painter().with_clip_rect(clip);
            let fg = ui.visuals().text_color();
            let weak = ui.visuals().weak_text_color();
            if enabled && (response.hovered() || response.has_focus()) {
                painter.rect_filled(rect, 0, ui.visuals().widgets.hovered.bg_fill);
            }
            if self.episodes_open && panel.contains_rect(download) {
                if let Some(area) = cut {
                    let mut picker = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("cut", &listing.id))
                            .max_rect(area)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    let labels = if width < 480. {
                        ["Standard", "Extended"]
                    } else {
                        ["Standard cut", "Extended cut"]
                    };
                    let extended = edit.id != listing.id;
                    if let Some(choice) = chrome::select_value(
                        &mut picker,
                        "One Pace",
                        labels[extended as usize],
                        FontId::proportional(11.),
                        area.height(),
                        [(false, labels[0]), (true, labels[1])],
                        extended,
                    ) && choice != extended
                    {
                        self.select_cut(listing, choice);
                    }
                }
                let button = ui
                    .interact(download, response.id.with("download"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Download episode")
                });
                let active = button.hovered() || button.has_focus() || button.context_menu_opened();
                if active {
                    painter.rect_filled(download, 4, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                chrome::download_icon(&painter, download.center(), if active { fg } else { weak });
                match download_menu(&response, &button, self, a, edit) {
                    Some(RowAction::Note) => self.open_edit_note(a, edit),
                    Some(RowAction::Download(source)) => self.download_edit(a.id, edit, source),
                    Some(RowAction::Queue(place)) => {
                        self.queue_from_menu(ui.ctx(), personal::Video::edited(a, edit), place)
                    }
                    None => {}
                }
                if !popup_open && !button.clicked() && !button.secondary_clicked() {
                    button.on_hover_text("Download episode");
                }
            }
            painter.hline(rect.x_range(), rect.bottom(), ui.visuals().window_stroke);
            let history = self.lib.entries.get(&a.id).map(|e| &e.edits);
            let record = history.and_then(|h| h.records.get(&edit.id));
            let watched = history.is_some_and(|h| h.finished(listing));
            let title = listing.label(self.edit_titles(a.id, edit));
            let time = match record {
                Some(r) if r.position > 0. => {
                    format!("{} / {}", stamp(r.position), stamp(r.duration))
                }
                _ => stamp(edit.seconds.into()),
            };
            let inset = if self.lib.compact {
                13.
            } else {
                let preview = Rect::from_min_size(
                    rect.left_center() + vec2(7., -(size.y * 0.5).floor()),
                    size,
                );
                painter.rect_filled(preview, 4, ui.visuals().window_fill);
                if open >= 1. || panel.contains_rect(preview) {
                    self.edit_preview(ui, preview, a, edit, watched);
                }
                7. + size.x + 11.
            };
            let mut x =
                self.episode_number(ui, &painter, rect.left_center() + vec2(inset, 0.), number);
            let has_note = !self.lib.private
                && !self.lib.notes.is_empty()
                && self.lib.notes.contains_key(&edit.note_key(a.id));
            let stacked = !self.lib.compact
                && (watched || has_note)
                && (ui.ctx().content_rect().width() <= 548. || play.width() < 350.);
            let y = if stacked {
                rect.bottom() - 15.
            } else {
                rect.center().y
            };
            let mut right = play.right() - 8.;
            if watched {
                Self::episode_badge(ui, &painter, "Watched", &mut right, y);
            }
            if has_note {
                Self::episode_badge(ui, &painter, "Note", &mut right, y);
            }
            if stacked {
                x.y -= 12.;
                right = play.right() - 8.;
            }
            let available = (right - x.x).max(1.);
            let mut clipped = false;
            let detail = format!("{}  ·  {time}", edit.coverage());
            for (line, y, font, color) in [(&title, -8., 12., fg), (&detail, 10., 10., weak)] {
                let mut job = egui::text::LayoutJob::simple_singleline(
                    line.clone(),
                    FontId::proportional(font),
                    color,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(available.max(1.));
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                clipped |= galley.elided;
                painter.galley(x + vec2(0., y - galley.size().y / 2.), galley, color);
            }
            if !popup_open && !response.secondary_clicked() {
                if clipped {
                    response.clone().on_hover_text(format!("{title}\n{detail}"));
                } else if edit.id == "romance-dawn-01" {
                    response.clone().on_hover_text("One Pace opens with chapter 1 from Episode of East Blue. TV episode 1 starts in Romance Dawn 02.");
                }
            }
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    enabled,
                    format!("{number:02} · {title}"),
                )
            });
            if enabled
                && !popup_open
                && response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                self.start_edit(ui.ctx(), edit);
            }
        }
    }
}
