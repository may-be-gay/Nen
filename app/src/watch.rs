//! Watch records and custom lists. A favorite can exist without a watch record.
use super::*;
use egui::{Key, Response, RichText, vec2};

pub(super) fn episode_status<T: Copy>(menu: &mut Menu<T>, action: T, watched: bool) {
    if watched {
        menu.add(action, "Remove", "Mark as unwatched");
    } else {
        menu.add(action, "Complete", "Mark as watched");
    }
}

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
    },
    Save(Anime),
    Note {
        id: u64,
        key: String,
        scope: library_tools::NoteScope,
        note: crate::library::PersonalNote,
    },
    Preferences {
        id: u64,
        title: String,
        series: bool,
        filler: bool,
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
            Self::Note { note, .. } => note.title.clone(),
            Self::Preferences { title, .. } => title.clone(),
            Self::DeleteList(name) => format!("Delete {name}?"),
            Self::Mapping { .. } => "Episode mapping".into(),
        }
    }
    pub(super) fn size(&self) -> Vec2 {
        vec2(
            658.,
            match self {
                Self::Rewatch | Self::DeleteList(_) => 190.,
                Self::Edit { .. } => 350.,
                Self::Save(_) => 326.,
                Self::Note { .. } => 284.,
                Self::Preferences { .. } => 378.,
                Self::Mapping { .. } => 321.,
            },
        )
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
        let entry = self.lib.entries.get(&a.id);
        self.watch = Action::Edit {
            anime: a.clone(),
            status: entry
                .map(|e| e.status.clone())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "PLANNING".into()),
            progress: entry.map_or(0, |e| e.progress).to_string(),
        };
        self.open_dialog(Dialog::Watch);
    }

    pub(super) fn save_to_list(&mut self, a: &Anime) {
        self.watch = Action::Save(a.clone());
        self.open_dialog(Dialog::Watch);
    }

    pub(super) fn open_anime_settings(&mut self, a: &Anime) {
        if self.lib.private || a.id == 0 {
            return;
        }
        self.watch = Action::Preferences {
            id: a.id,
            title: a.title.clone(),
            series: a.is_series(),
            filler: a.supports_filler_skip(),
        };
        self.open_dialog(Dialog::Watch);
        self.tab = "Playback";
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
            Share,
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
        status.add(Item::Edit, "Edit", "Edit progress");
        if !self.lib.private && a.row_count() > 1 {
            status.add(Item::Range, "Lists", "Edit episodes");
        }
        if !done {
            status.add(Item::Complete, "Complete", "Mark as completed");
        }
        if shelf == "Continue watching" {
            status.add(Item::Remove, "Remove", "Remove from Continue watching");
        }
        menu.panel("Changelog", "Watch status", status);
        if a.format == "MOVIE" && !a.upcoming(1, now()) {
            self.queue_options(&mut menu, &personal::Video::episode(a, 1), Item::Queue);
        }
        let mut more = Menu::new();
        if !self.lib.private {
            more.add(Item::Note, "Note", "Personal note");
            if a.id != 0 {
                more.add(Item::Share, "Share", "Recommend");
            }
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
            Item::Share => self.recommend(a, None, None),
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
            Reset,
            Compare,
            Range,
            Source,
            Share,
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
        let mut more = Menu::new();
        if aired
            && edits::catalog(a.id)
                .iter()
                .any(|row| row.episodes.contains(&n))
        {
            more.add(Item::Compare, "Compare", "Compare versions");
        }
        if !self.lib.private {
            more.add(Item::Note, "Note", "Personal note");
            if a.id != 0 && aired {
                more.add(Item::Share, "Share", "Recommend");
            }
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
            Item::Share => self.recommend(a, Some(n), None),
            Item::Note => self.open_note(a, n),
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
        } = std::mem::take(&mut self.watch)
        else {
            return;
        };
        let original = self.lib.entries.get(&anime.id);
        let old_status = original
            .map(|e| e.status.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or("PLANNING");
        let old_progress = original.map_or(0, |e| e.progress);
        let total = progress_limit(&anime);
        let count = progress.parse::<u32>().unwrap_or(old_progress).min(total);
        if old_status != status || count != old_progress {
            let e = self.lib.entry(&anime);
            e.set_status(&status);
            if count != old_progress {
                e.edit_progress(count);
            }
            self.dirty = true;
        }
    }

    pub(super) fn watch_contents(&mut self, ui: &mut Ui) -> bool {
        ui.spacing_mut().item_spacing = vec2(7., 0.);
        ui.spacing_mut().button_padding = vec2(14., 8.);
        let message = |text: &str| RichText::new(text).size(12.).line_height(Some(18.));
        match &mut self.watch {
            Action::Preferences {
                id, series, filler, ..
            } => {
                let (id, series, filler) = (*id, *series, *filler);
                self.series_preferences(ui, id, series, filler);
            }
            Action::Note { key, note, .. } => {
                let hint = ui.visuals().text_color().gamma_multiply(0.58);
                let field = ui.add(chrome::input(
                    egui::TextEdit::multiline(&mut note.text)
                        .id_salt(("personal note", self.profiles.active, key.as_str()))
                        .font(egui::FontId::proportional(13.))
                        .desired_rows(7)
                        .char_limit(8000)
                        .hint_text(RichText::new("Write a note").color(hint))
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(12, 10)),
                ));
                if !egui::Popup::is_any_open(ui.ctx()) && ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
                ui.add_space(16.);
                let shortcut = field.has_focus()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter));
                let existing = self.lib.notes.contains_key(key);
                let has_text = !note.text.trim().is_empty();
                let (save, cancel, delete) = ui
                    .horizontal_wrapped(|ui| {
                        (
                            ui.add_enabled(has_text, primary_button(ui, "Save note", 87.))
                                .clicked(),
                            ui.button("Cancel").clicked(),
                            existing && ui.button("Delete note").clicked(),
                        )
                    })
                    .inner;
                if cancel || self.lib.private {
                    return true;
                }
                if delete {
                    self.lib.notes.remove(key);
                    self.dirty = true;
                    return true;
                }
                if has_text && (save || shortcut) {
                    self.lib
                        .notes
                        .insert(std::mem::take(key), std::mem::take(note));
                    self.dirty = true;
                    return true;
                }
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
            } => {
                ui.add_space(2.);
                let label = STATUS_LABELS
                    .iter()
                    .find(|(id, _)| id == status)
                    .map_or("Planning", |v| v.1);
                if let Some(next) = choice(ui, "Watch status", label, &STATUS_LABELS, Some(status))
                {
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
