//! Watch records and custom lists. A favorite can exist without a watch record.
use super::*;
use crate::library::PersonalNote;
use egui::{Key, Response, RichText, vec2};

pub(super) fn episode_status<T: Copy>(menu: &mut Menu<T>, action: T, watched: bool) {
    if watched {
        menu.add(action, "Remove", "Mark as unwatched");
    } else {
        menu.add(action, "Complete", "Mark as watched");
    }
}

const WATCH_STATUS: &str = "Watch status";
const NOTES: &str = "Notes";
const STATUS_LABELS: [(&str, &str); 6] = [
    ("CURRENT", "Watching"),
    ("REPEATING", "Rewatching"),
    ("COMPLETED", "Completed"),
    ("PAUSED", "Paused"),
    ("DROPPED", "Dropped"),
    ("PLANNING", "Planning"),
];

#[derive(Default)]
pub(super) enum Action {
    #[default]
    Rewatch,
    Edit {
        anime: Anime,
        status: String,
        progress: String,
        initial_status: String,
        initial_progress: u32,
        note: Option<NoteDraft>,
    },
    Save(Anime),
    Note {
        id: u64,
        scope: library_tools::NoteScope,
        draft: NoteDraft,
    },
    DeleteList(String),
    Mapping {
        id: u64,
        offset: String,
    },
}

impl Action {
    pub(super) fn title(&self) -> String {
        match self {
            Self::Rewatch => "Start a full rewatch?".into(),
            Self::Edit { anime, .. } => anime.title.clone(),
            Self::Save(_) => "Save".into(),
            Self::Note { draft, .. } => draft.note.title.clone(),
            Self::DeleteList(name) => format!("Delete {name}?"),
            Self::Mapping { .. } => "Episode mapping".into(),
        }
    }
    pub(super) fn size(&self) -> Vec2 {
        vec2(
            658.,
            match self {
                Self::Rewatch | Self::DeleteList(_) => 190.,
                Self::Edit { anime, .. } if anime.id == 0 => 350.,
                Self::Edit { anime, .. } if anime.id == edits::ONE_PIECE => 406.,
                Self::Edit { .. } => 378.,
                Self::Save(_) => 326.,
                Self::Note { .. } => 284.,
                Self::Mapping { .. } => 321.,
            },
        )
    }
}

pub(super) struct NoteDraft {
    pub(super) key: String,
    pub(super) note: PersonalNote,
}

impl NoteDraft {
    pub(super) fn load(lib: &Library, anime: &Anime, key: String) -> Self {
        let note = lib
            .notes
            .get(&key)
            .cloned()
            .unwrap_or_else(|| PersonalNote {
                title: anime.title.clone(),
                adult: anime.adult,
                ..Default::default()
            });
        Self { key, note }
    }

    fn show(&mut self, ui: &mut Ui, profile: u32, lib: &mut Library, dirty: &mut bool) -> bool {
        let hint = ui.visuals().text_color().gamma_multiply(0.58);
        let id = ("personal note", profile, self.key.as_str());
        // Scroll only the text so the field border and actions stay in place.
        let style = ui.visuals().widgets.inactive;
        let frame = egui::Frame::NONE
            .fill(ui.visuals().text_edit_bg_color())
            .stroke(style.bg_stroke)
            .corner_radius(style.corner_radius)
            .inner_margin(egui::Margin::symmetric(0, 6));
        let height = (ui.available_height() - 54.).clamp(72., 240.) - frame.total_margin().sum().y;
        let field = frame
            .show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut self.note.text)
                    .id_salt(id)
                    .frame(false)
                    .font(egui::FontId::proportional(13.))
                    .min_size(vec2(0., height))
                    .desired_rows(1)
                    .char_limit(8000)
                    .hint_text(RichText::new("Write a note").color(hint))
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(11, 3));
                chrome::vertical_scroll()
                    .id_salt(("scroll", id))
                    .max_height(height)
                    .show(ui, |ui| ui.add(edit))
                    .inner
            })
            .inner;
        if !egui::Popup::is_any_open(ui.ctx()) && ui.memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        ui.add_space(16.);
        let shortcut = field.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter));
        let existing = lib.notes.contains_key(&self.key);
        let has_text = !self.note.text.trim().is_empty();
        let (save, cancel, delete) = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 36.;
                (
                    ui.add_enabled(has_text, primary_button(ui, "Save note", 87.))
                        .clicked(),
                    ui.button("Cancel").clicked(),
                    existing && ui.button("Delete note").clicked(),
                )
            })
            .inner;
        if cancel || lib.private {
            return true;
        }
        if delete {
            lib.notes.remove(&self.key);
        } else if has_text && (save || shortcut) {
            lib.notes.insert(
                std::mem::take(&mut self.key),
                std::mem::take(&mut self.note),
            );
        } else {
            return false;
        }
        *dirty = true;
        true
    }
}

pub(super) fn form_label(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .font(chrome::bold(11.))
            .line_height(Some(17.)),
    );
    ui.add_space(7.);
}

fn choice(
    ui: &mut Ui,
    label: &str,
    selected: &str,
    items: &[(&str, &str)],
    editing: Option<&str>,
) -> Option<String> {
    let (font, height) = if editing.is_some() {
        form_label(ui, label);
        (chrome::bold(11.), 37.)
    } else {
        ui.label(RichText::new(label).size(13.).line_height(Some(20.)));
        ui.add_space(7.);
        (egui::FontId::proportional(13.), 40.)
    };
    let placeholder = editing.is_none().then_some(("", "Choose a list"));
    ui.add_enabled_ui(!items.is_empty(), |ui| {
        chrome::select(
            ui,
            label,
            selected,
            font,
            height,
            placeholder.into_iter().chain(items.iter().copied()),
            editing.unwrap_or_default(),
        )
    })
    .inner
    .filter(|s| !s.is_empty())
}

fn number_field(
    ui: &mut Ui,
    label: &str,
    text: &mut String,
    min: i32,
    max: i32,
) -> (bool, Option<i32>) {
    form_label(ui, label);
    let id = ui.make_persistent_id(label);
    if ui.memory(|m| m.has_focus(id)) {
        let delta = ui.input_mut(|i| {
            i32::from(i.consume_key(egui::Modifiers::NONE, Key::ArrowUp))
                - i32::from(i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
        });
        if delta != 0 {
            let value = text.parse::<i32>().unwrap_or_default();
            *text = value.saturating_add(delta).clamp(min, max).to_string();
        }
    }
    let original = text.clone();
    let field = ui.add(chrome::input(
        egui::TextEdit::singleline(text)
            .id(id)
            .font(chrome::bold(11.))
            .desired_width(f32::INFINITY)
            .min_size(vec2(0., 37.))
            .margin(egui::Margin::symmetric(12, 11)),
    ));
    let digits = if min < 0 {
        text.strip_prefix('-').unwrap_or(text)
    } else {
        text.as_str()
    };
    if digits.len() > 6 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        *text = original;
    }
    let value = text.parse::<i32>().ok().filter(|v| (min..=max).contains(v));
    (
        field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)),
        value,
    )
}

fn primary_button(ui: &Ui, label: &'static str, width: f32) -> egui::Button<'static> {
    let color = if ui.visuals().dark_mode {
        Color32::from_rgb(36, 32, 46)
    } else {
        Color32::WHITE
    };
    egui::Button::new(RichText::new(label).size(13.).color(color))
        .min_size(vec2(width, 36.))
        .fill(ui.visuals().hyperlink_color)
        .stroke(egui::Stroke::NONE)
}

impl Anime {
    pub(super) fn is_series(&self) -> bool {
        self.format != "MOVIE" && !(self.total_known && self.episodes == 1)
    }
    pub(super) fn supports_filler_skip(&self) -> bool {
        self.id != 0 && !self.original && self.is_series()
    }
}

fn progress_limit(anime: &Anime) -> u32 {
    anime.episode_total().unwrap_or(100_000).min(100_000)
}

fn anime_tabs(ui: &mut Ui, tab: &mut &'static str, lib: &Library, id: u64) -> bool {
    let reset = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        for name in [WATCH_STATUS, "Playback", "Subtitles", NOTES] {
            if chrome::tab(ui, name, *tab == name) {
                *tab = name;
            }
        }
        if matches!(*tab, WATCH_STATUS | NOTES) {
            return false;
        }
        let can_reset = lib.anime_choices(id).is_some()
            || lib.anime_audio(id).is_some()
            || lib.skip_filler.contains(&id)
            || lib.hide_comments_by_anime.contains_key(&id)
            || (id == edits::ONE_PIECE && !lib.player.one_pace.is_default());
        if ui.available_size_before_wrap().x < 118. {
            ui.end_row();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let reset = ui.add_enabled_ui(can_reset, |ui| {
                chrome::quiet_button(ui, "Reset to defaults", false)
            });
            reset
                .response
                .on_hover_text("Reset only this anime to your player defaults.");
            reset.inner
        })
        .inner
    });
    ui.add_space(13.);
    reset.inner
}

impl App {
    pub(super) fn list_actions(&mut self, ui: &mut Ui, shelf: &str) {
        if self.page != "Lists" || !self.lib.lists.iter().any(|n| n == shelf) {
            return;
        }
        let button = chrome::square(ui, "More", "List options", true);
        if !button.clicked() && !button.context_menu_opened() {
            return;
        }
        let mut menu = Menu::new();
        menu.add("rename", "Edit", "Rename");
        menu.add("delete", "Remove", "Delete list");
        let popup = egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END);
        match menu.show(popup, None) {
            Some("rename") => {
                self.rename_list = Some(shelf.into());
                self.new_list = shelf.into();
                self.open_dialog(Dialog::NewList);
            }
            Some("delete") => {
                self.watch = Action::DeleteList(shelf.into());
                self.open_dialog(Dialog::Watch);
            }
            _ => {}
        }
    }

    pub(super) fn edit_watch(&mut self, a: &Anime) {
        self.open_anime_editor(a, WATCH_STATUS);
    }

    pub(super) fn open_anime_settings(&mut self, a: &Anime) {
        if a.id != 0 {
            self.open_anime_editor(a, "Playback");
        }
    }

    fn open_anime_editor(&mut self, a: &Anime, tab: &'static str) {
        if self.lib.private {
            return;
        }
        let entry = self.lib.entries.get(&a.id);
        let status = entry
            .map(|e| e.status.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or("PLANNING");
        let progress = entry.map_or(0, |e| e.progress);
        self.watch = Action::Edit {
            anime: a.clone(),
            status: status.into(),
            progress: progress.to_string(),
            initial_status: status.into(),
            initial_progress: progress,
            note: None,
        };
        self.open_dialog(Dialog::Watch);
        self.tab = tab;
    }

    pub(super) fn save_to_list(&mut self, a: &Anime) {
        self.watch = Action::Save(a.clone());
        self.open_dialog(Dialog::Watch);
    }

    pub(super) fn card_menu(&mut self, target: &Response, a: &Anime, shelf: &str) {
        if !action_menu::requested(target) {
            return;
        }
        #[derive(Clone, Copy)]
        enum Item {
            Favorite,
            Save,
            Complete,
            Remove,
            Edit,
            Note,
            Preferences,
            Reminders,
            HideSuggestion,
            Range,
            Queue(personal::QueueAction),
            AniList,
            Mal,
        }
        let e = self.lib.entries.get(&a.id);
        let favorite = e.is_some_and(|e| e.favorite);
        let done = e.is_some_and(|e| {
            e.status == "COMPLETED" || a.total_known && a.episodes > 0 && e.progress >= a.episodes
        });
        let mut menu = Menu::new();
        if favorite {
            menu.add(Item::Favorite, "Favorite", "Unfavorite");
        } else {
            menu.add(Item::Favorite, "Heart", "Favorite");
        }
        menu.add(Item::Save, "Bookmark", "Save");
        if self.page == "Home"
            && self.picks.special(shelf)
            && !shelf.starts_with("Pinned · ")
            && !self.lib.private
        {
            menu.add(Item::HideSuggestion, "Close", "Not interested");
        }
        let mut status = Menu::new();
        if !self.lib.private {
            status.add(Item::Edit, "Settings", "Edit progress");
            if a.row_count() > 1 {
                status.add(Item::Range, "Lists", "Edit episodes");
            }
            if !done {
                status.add(Item::Complete, "Complete", "Mark as completed");
            }
            if shelf == "Continue watching" {
                status.add(Item::Remove, "Remove", "Remove from Continue watching");
            }
        }
        menu.panel("Changelog", "Watch status", status);
        if a.format == "MOVIE" && !a.upcoming(1, now()) {
            self.queue_options(&mut menu, &personal::Video::episode(a, 1), Item::Queue);
        }
        let mut more = Menu::new();
        if !self.lib.private {
            more.add(Item::Note, "Note", "Personal note");
            if self.can_remind(a) {
                let icon = if self.lib.reminders.contains_key(&a.id) {
                    "Mute bell"
                } else {
                    "Bell"
                };
                more.add(Item::Reminders, icon, self.reminder_label(a));
            }
            if a.id != 0 {
                more.add(Item::Preferences, "Settings", "Anime settings");
            }
        }
        more.divide();
        if !self.lib.hide_anilist {
            more.add(Item::AniList, "External", "Open on AniList");
        }
        if a.mal > 0 && !self.lib.hide_mal {
            more.add(Item::Mal, "External", "Open on MyAnimeList");
        }
        menu.divide();
        menu.panel("More", "More", more);
        let Some(action) = menu.context(target) else {
            return;
        };
        match action {
            Item::Favorite => {
                self.lib.entry(a).set_favorite(!favorite);
                self.accounts
                    .favorite_changed(a.id, !favorite, self.lib.private);
                self.dirty = true;
            }
            Item::Save => self.save_to_list(a),
            Item::Complete => {
                let e = self.lib.entry(a);
                if a.episodes > 0 && (a.total_known || a.airing_status == "FINISHED") {
                    e.edit_progress(a.episodes);
                }
                e.set_status("COMPLETED");
                self.dirty = true;
            }
            Item::Remove => {
                self.lib.entry(a).hidden_continue = true;
                self.dirty = true;
            }
            Item::Edit => self.edit_watch(a),
            Item::Note if a.id != 0 => self.open_anime_editor(a, NOTES),
            Item::Note => self.open_note(a, 0),
            Item::Reminders => self.toggle_reminder(a),
            Item::HideSuggestion => self.hide_suggestion(a),
            Item::Range => self.edit_range(a, 1),
            Item::Queue(place) => {
                self.queue_from_menu(&target.ctx, personal::Video::episode(a, 1), place)
            }
            Item::Preferences => self.open_anime_settings(a),
            Item::AniList => target.ctx.open_url(egui::OpenUrl::new_tab(format!(
                "https://anilist.co/anime/{}",
                a.id
            ))),
            Item::Mal => target.ctx.open_url(egui::OpenUrl::new_tab(format!(
                "https://myanimelist.net/anime/{}",
                a.mal
            ))),
        }
    }

    pub(super) fn episode_menu(&mut self, target: &Response, a: &Anime, n: u32) {
        if !action_menu::requested(target) {
            return;
        }
        #[derive(Clone, Copy)]
        enum Item {
            ToggleWatched,
            Comments,
            Reset,
            Compare,
            Range,
            Source,
            Note,
            Queue,
            SoloQueue(personal::QueueAction),
            Download,
        }
        let e = self.lib.entries.get(&a.id);
        let watched = e.is_some_and(|e| e.is_watched(n));
        let time = e.and_then(|e| e.positions.get(&n)).copied().unwrap_or(0.);
        // Session playback must follow the host's selection.
        let solo = !self.together.connected();
        let aired = !a.upcoming(n, now());
        let mut menu = Menu::new();
        let mut more = Menu::new();
        if !self.lib.private {
            if aired {
                episode_status(&mut menu, Item::ToggleWatched, watched);
            }
            if aired && a.row_count() > 1 {
                more.add(Item::Range, "Lists", "Edit episodes");
            }
            if time > 0. {
                more.add(Item::Reset, "Reset", "Reset watch time");
            }
        }
        if aired {
            self.queue_options(&mut menu, &personal::Video::episode(a, n), Item::SoloQueue);
            if self.together.can_queue() {
                menu.add(Item::Queue, "Watch together", "Add to room queue");
            }
            if self.can_download_episode(a, n) {
                menu.add(Item::Download, "Download", "Download episode");
            }
        }
        menu.divide();
        if solo {
            menu.add(Item::Source, "Source", "Choose a source");
        }
        if self.lib.show_comments(a.id) {
            menu.add(Item::Comments, "Contact", "Comments");
        }
        if aired
            && edits::catalog(a.id)
                .iter()
                .any(|row| row.episodes.contains(&n))
        {
            more.add(Item::Compare, "Compare", "Compare versions");
        }
        if !self.lib.private {
            more.add(Item::Note, "Note", "Personal note");
        }
        menu.panel("More", "More", more);
        let Some(action) = menu.context(target) else {
            return;
        };
        match action {
            Item::ToggleWatched if watched => self.open_episode_range(a, n, true),
            Item::ToggleWatched => {
                self.lib.entry(a).complete_episode(n);
                self.check_filler_gap(a.id);
                self.invalidate_lists();
                self.dirty = true;
            }
            Item::Range => self.edit_range(a, n),
            Item::Compare => self.compare_episode(n),
            Item::Reset => {
                self.lib.entry(a).reset_time(n);
                self.dirty = true;
            }
            Item::Note => self.open_note(a, n),
            Item::Comments => self.show_comments(&target.ctx, a, comments::Scope::Episode(n)),
            Item::Queue => self.queue_episode(a, n),
            Item::SoloQueue(place) => {
                self.queue_from_menu(&target.ctx, personal::Video::episode(a, n), place)
            }
            Item::Download => self.download_episode(a, n),
            Item::Source => {
                self.ep = n;
                self.set_query();
                self.sources(&target.ctx);
            }
        }
    }

    pub(super) fn finish_watch_edit(&mut self) {
        let Action::Edit {
            anime,
            status,
            progress,
            initial_status,
            initial_progress,
            ..
        } = std::mem::take(&mut self.watch)
        else {
            return;
        };
        // Keep untouched fields intact if a sync or the episode total changed.
        let count = progress
            .parse::<u32>()
            .ok()
            .filter(|&n| n != initial_progress)
            .map(|n| n.min(progress_limit(&anime)));
        if !self.lib.private && (status != initial_status || count.is_some()) {
            let e = self.lib.entry(&anime);
            if status != initial_status || e.status.is_empty() {
                e.set_status(&status);
                self.dirty = true;
            }
            if let Some(count) = count
                && count != e.progress
            {
                e.edit_progress(count);
                self.dirty = true;
            }
        }
    }

    pub(super) fn watch_contents(&mut self, ui: &mut Ui) -> bool {
        ui.spacing_mut().item_spacing = vec2(7., 0.);
        ui.spacing_mut().button_padding = vec2(14., 8.);
        let message = |text: &str| RichText::new(text).size(12.).line_height(Some(18.));
        match &mut self.watch {
            Action::Note { draft, .. } => {
                return draft.show(ui, self.profiles.active, &mut self.lib, &mut self.dirty);
            }
            Action::Mapping { id, offset } => {
                ui.label(message("Set the offset for AniFillerPedia's continuous numbering. For example, an offset of 12 maps episode 1 to episode 13."));
                ui.add_space(17.);
                let (enter, value) = number_field(ui, "Episode offset", offset, -9999, 9999);
                ui.add_space(17.);
                ui.label(message(
                    "Use 0 only if the provider's episode 1 is this series' episode 1.",
                ));
                ui.add_space(10.);
                let confirm = primary_button(ui, "Confirm mapping", 124.);
                let click = ui.add_enabled(value.is_some(), confirm).clicked();
                if (click || enter)
                    && let Some(value) = value
                {
                    self.lib.episode_offsets.insert(*id, value);
                    self.episode_data.offset = value;
                    let id = *id;
                    self.check_filler_gap(id);
                    self.dirty = true;
                    return true;
                }
            }
            Action::DeleteList(name) => {
                ui.label(message(
                    "This removes the custom list. Your watch history stays unchanged.",
                ));
                ui.add_space(10.);
                if ui
                    .add_sized(vec2(85., 36.), egui::Button::new("Delete list"))
                    .clicked()
                {
                    self.lib.change_list(name, None);
                    self.expanded_lists.remove(name);
                    self.offsets.remove(&("Lists".into(), name.clone()));
                    self.dirty = true;
                    return true;
                }
            }
            Action::Rewatch => {
                ui.label(message(
                    "Start a new watch record, or play only this episode.",
                ));
                ui.add_space(10.);
                let (full, single) = ui
                    .horizontal_wrapped(|ui| {
                        (
                            ui.add(primary_button(ui, "Start full rewatch", 124.))
                                .clicked(),
                            ui.add(
                                egui::Button::new("Play this episode").min_size(vec2(124., 36.)),
                            )
                            .clicked(),
                        )
                    })
                    .inner;
                if full || single {
                    if full && let Some(a) = &self.selected {
                        self.dirty |= self.lib.entry(a).start_rewatch();
                    }
                    self.dialog = None;
                    if let Some(edit) = self.edition.pending.take() {
                        self.open_edit(ui.ctx(), edit);
                    } else {
                        self.open_episode(ui.ctx());
                    }
                    return true;
                }
            }
            Action::Edit {
                anime,
                status,
                progress,
                note,
                ..
            } => {
                if anime.id != 0 {
                    if anime_tabs(ui, &mut self.tab, &self.lib, anime.id) {
                        self.lib.reset_anime_choices(anime.id);
                        self.dirty = true;
                    }
                    if self.tab == NOTES {
                        let draft = note.get_or_insert_with(|| {
                            NoteDraft::load(&self.lib, anime, format!("{}:0", anime.id))
                        });
                        return draft.show(
                            ui,
                            self.profiles.active,
                            &mut self.lib,
                            &mut self.dirty,
                        );
                    }
                    if self.tab != WATCH_STATUS {
                        let id = anime.id;
                        let series = anime.is_series();
                        let filler = anime.supports_filler_skip();
                        self.series_preferences(ui, id, series, filler);
                        return false;
                    }
                }
                ui.add_space(2.);
                let label = STATUS_LABELS
                    .iter()
                    .find(|(id, _)| id == status)
                    .map_or("Planning", |v| v.1);
                if let Some(next) = choice(ui, "Status", label, &STATUS_LABELS, Some(status)) {
                    *status = next;
                }
                ui.add_space(17.);
                let (enter, value) = number_field(
                    ui,
                    "Episode progress",
                    progress,
                    0,
                    progress_limit(anime) as i32,
                );
                if enter && value.is_some() {
                    return true;
                }
                ui.add_space(23.);
                ui.painter().hline(
                    ui.available_rect_before_wrap().x_range(),
                    ui.cursor().top(),
                    ui.visuals().window_stroke,
                );
                ui.add_space(23.);
                if ui
                    .add_sized(vec2(98., 37.), egui::Button::new("Delete entry"))
                    .clicked()
                {
                    self.lib.delete_watch(anime.id);
                    self.watch = Action::default();
                    self.dirty = true;
                    self.notice = "Entry deleted from Nen.".into();
                    return true;
                }
            }
            Action::Save(a) => {
                let entry = self.lib.entries.get(&a.id);
                let status = entry.map_or("", |e| e.status.as_str());
                let later = ui
                    .add_sized(
                        vec2(ui.available_width(), 37.),
                        egui::Button::new(if status == "PLANNING" {
                            "Watch Later ✓"
                        } else {
                            "Watch Later"
                        }),
                    )
                    .clicked();
                ui.add_space(14.);
                let defaults = STATUS_LABELS.map(|(id, name)| {
                    (
                        id,
                        if status == id {
                            format!("{name} ✓")
                        } else {
                            name.to_owned()
                        },
                    )
                });
                let next = choice(
                    ui,
                    "Default lists",
                    "Choose a list",
                    &defaults.each_ref().map(|(id, name)| (*id, name.as_str())),
                    None,
                );
                ui.add_space(15.);
                let names: Vec<_> = self
                    .lib
                    .lists
                    .iter()
                    .map(|name| {
                        let exists = entry.is_some_and(|e| e.lists.contains(name));
                        (
                            name.as_str(),
                            if exists {
                                format!("{name} ✓ (remove)")
                            } else {
                                name.clone()
                            },
                        )
                    })
                    .collect();
                let items: Vec<_> = names
                    .iter()
                    .map(|(name, text)| (*name, text.as_str()))
                    .collect();
                let title = if items.is_empty() {
                    "No custom lists"
                } else {
                    "Choose a list"
                };
                let custom = choice(ui, "Custom Lists", title, &items, None);
                if let Some(s) = next.or_else(|| later.then(|| "PLANNING".into())) {
                    self.lib.entry(a).set_status(&s);
                    self.notice = "Watch list updated.".into();
                } else if let Some(name) = custom {
                    let lists = &mut self.lib.entry(a).lists;
                    if lists.contains(&name) {
                        lists.retain(|v| v != &name);
                        self.notice = format!("Removed from {name}.");
                    } else {
                        self.notice = format!("Saved to {name}.");
                        lists.push(name);
                    }
                } else {
                    return false;
                }
                self.dirty = true;
                return true;
            }
        }
        false
    }
}
