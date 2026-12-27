//! Watch records and custom lists. A favorite can exist without a watch record.
use super::*;
use egui::{Key, Response, RichText, vec2};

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
    fn is_series(&self) -> bool {
        self.format != "MOVIE" && !(self.total_known && self.episodes == 1)
    }
    pub(super) fn supports_filler_skip(&self) -> bool {
        self.id != 0 && !self.original && self.is_series()
    }
}

fn progress_limit(anime: &Anime) -> u32 {
    if (anime.total_known || anime.airing_status == "FINISHED") && anime.episodes > 0 {
        anime.episodes.min(100_000)
    } else {
        100_000
    }
}

impl App {
    pub(super) fn list_actions(&mut self, ui: &mut Ui, shelf: &str) {
        if self.page != "Lists" || !self.lib.lists.iter().any(|n| n == shelf) {
            return;
        }
        if ui
            .add_sized([85., 36.], egui::Button::new("Delete list"))
            .clicked()
        {
            self.watch = Action::DeleteList(shelf.into());
            self.open_dialog(Dialog::Watch);
        }
        if ui
            .add_sized([74., 36.], egui::Button::new("Rename"))
            .clicked()
        {
            self.rename_list = Some(shelf.into());
            self.new_list = shelf.into();
            self.open_dialog(Dialog::NewList);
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
        if !target.secondary_clicked() && !target.context_menu_opened() {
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
        let mut status = Menu::new();
        status.add(Item::Edit, "Edit", "Edit progress");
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
                self.lib.entry(a).favorite = !favorite;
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
            Item::Note => self.open_note(a, 0),
            Item::Reminders => self.toggle_reminder(a),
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
        if !target.secondary_clicked() && !target.context_menu_opened() {
            return;
        }
        #[derive(Clone, Copy)]
        enum Item {
            Complete,
            Reset,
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
        let mut status = Menu::new();
        if !watched {
            status.add(Item::Complete, "Complete", "Mark as completed");
        }
        if time > 0. {
            status.add(Item::Reset, "Reset", "Reset watch time");
        }
        menu.panel("Changelog", "Watch status", status);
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
        if !self.lib.private {
            menu.add(Item::Note, "Note", "Personal note");
        }
        let Some(action) = menu.context(target) else {
            return;
        };
        match action {
            Item::Complete => {
                self.lib.entry(a).complete_episode(n);
                self.dirty = true;
            }
            Item::Reset => {
                self.lib.entry(a).reset_time(n);
                self.dirty = true;
            }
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

#[cfg(test)]
mod detail_tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape, pos2};

    // Render only the detail page and its dialogs. No catalog, image or playback requests.
    #[test]
    fn private_shelf_skips_lookups_and_late_titles_are_scoped_to_the_correct_show() {
        let mut screen = Screen::new();
        let app = &mut screen.app;
        let anime = app.selected.clone().unwrap();
        app.lib.entry(&anime).record_episode(1, 13., 1430., false);
        app.request_cached_title(&screen.ctx, &anime, true);
        assert_eq!(app.title_jobs, 0);
        app.lib.private = false;
        app.receive_episodes(
            21,
            vec![crate::episodes::Episode {
                number: 1,
                title: "The voyage".into(),
                thumbnail: String::new(),
                filler: false,
            }],
        );
        app.selected = None;
        assert_eq!(app.episode_title(21, 1), Some("The voyage"));
        assert_eq!(app.episode_title(22, 1), None);
        app.request_cached_title(&screen.ctx, &anime, true);
        assert_eq!(app.title_jobs, 0);
    }

    struct Screen {
        app: App,
        ctx: Context,
        labels: Vec<(String, Rect)>,
        _root: tempfile::TempDir,
    }
    impl Screen {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let mut app = App::initial(
                root.path().to_owned(),
                File::create(root.path().join("test.lock")).unwrap(),
                Library::default(),
                crate::library::Profiles::read(root.path()).unwrap(),
                0,
            );
            app.lib.private = true;
            app.lib.episode_names = true;
            app.select(Anime {
                id: 21,
                title: "ONE PIECE".into(),
                format: "TV".into(),
                year: 1999,
                episodes: 1180,
                score: 87,
                airing_status: "RELEASING".into(),
                description: "First line<br/>Second line\n".repeat(9),
                ..Default::default()
            });
            app.episode_data.requested = true;
            app.episode_data.rows.insert(
                2,
                crate::episodes::Episode {
                    number: 2,
                    title: "Second episode".into(),
                    filler: true,
                    thumbnail: String::new(),
                },
            );
            let ctx = Context::default();
            chrome::fonts(&ctx);
            Self {
                app,
                ctx,
                labels: Vec::new(),
                _root: root,
            }
        }
        fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
            self.frame_with_width(events, 2269.)
        }
        fn frame_with_width(&mut self, events: Vec<Event>, width: f32) -> egui::FullOutput {
            let app = &mut self.app;
            let size = if app.dialog.is_some() {
                vec2(1280., 780.)
            } else {
                vec2(2560., 1369.)
            };
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let output = self.ctx.run(input, |ctx| {
                if let Some(dialog) = app.dialog {
                    app.show_dialog(ctx, dialog);
                } else {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            let mut body = ui.new_child(egui::UiBuilder::new().max_rect(
                                Rect::from_min_max(pos2(243., 107.), pos2(243. + width, 1369.)),
                            ));
                            app.detail(&mut body, app.selected.clone().unwrap());
                        });
                }
            });
            self.labels = output
                .shapes
                .iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = &s.shape {
                        let r = Rect::from_min_size(t.pos, t.galley.size());
                        return s
                            .clip_rect
                            .intersects(r)
                            .then(|| (t.galley.text().to_owned(), r));
                    }
                    None
                })
                .collect();
            output
        }
        fn settle(&mut self) {
            for _ in 0..4 {
                self.frame(Vec::new());
            }
        }
        fn label(&self, text: &str) -> Rect {
            self.labels
                .iter()
                .find(|(s, _)| s == text)
                .unwrap_or_else(|| panic!("Missing label {text}"))
                .1
        }
        fn has(&self, text: &str) -> bool {
            self.labels.iter().any(|(s, _)| s == text)
        }
        fn click_label(&mut self, text: &str) {
            self.click(self.label(text).center(), PointerButton::Primary);
        }
        fn hover(&mut self, text: &str) {
            self.frame(vec![Event::PointerMoved(self.label(text).center())]);
            self.settle();
        }
        fn click(&mut self, pos: Pos2, button: PointerButton) {
            for pressed in [true, false] {
                self.frame(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            self.settle();
        }
        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.settle();
        }
        fn dialog(&self) -> Rect {
            self.ctx
                .memory(|m| m.area_rect(egui::Id::new(("dialog", self.app.dialog.unwrap()))))
                .unwrap()
        }
    }

    #[test]
    fn edition_toggle_and_manual_sources_stay_on_the_series() {
        for (id, name, first) in [
            (21, "One Pace", "Romance Dawn 01"),
            (269, "Concentrated Bleach", "Substitute Soul Reaper 01"),
        ] {
            let mut screen = Screen::new();
            let mut anime = screen.app.selected.as_deref().unwrap().clone();
            anime.id = id;
            screen.app.select(anime.clone());
            screen.app.episode_data.requested = true;
            screen.app.lib.spoiler_protection = true;
            screen.app.lib.manual_source = true;
            // Keep these UI tests offline even when the edit supplies a still.
            screen.app.pending.extend(1..=4);
            screen.settle();
            screen.click(screen.label(name).center(), PointerButton::Primary);
            assert!(screen.app.edition.shown);
            assert!(screen.app.lib.preferred_edits.is_empty());
            screen.click(screen.label(first).center(), PointerButton::Primary);
            assert!(screen.app.dialog == Some(Dialog::Sources));
            assert_eq!(screen.app.edition.pending.unwrap().number, "01");
            assert!(screen.labels.iter().any(|(s, _)| s == "English subtitles"));
            assert_eq!(
                screen
                    .labels
                    .iter()
                    .any(|(s, _)| s == "Google Drive · Dual audio"),
                id == 269
            );
            screen.key(Key::Escape);
            assert!(screen.app.edition.pending.is_none());
            assert_eq!(screen.app.selected.as_ref().unwrap().id, id);
            screen.click(screen.label("Original").center(), PointerButton::Primary);
            assert!(!screen.app.edition.shown);
            screen.app.lib.private = false;
            screen.click(screen.label(name).center(), PointerButton::Primary);
            screen.app.select(anime);
            assert!(screen.app.edition.shown);
            assert!(!screen.app.lib.entries.contains_key(&id));
        }
    }
    #[test]
    fn edit_download_menus_show_only_the_current_editions_sources() {
        for (id, first) in [(21, "Romance Dawn 01"), (269, "Substitute Soul Reaper 01")] {
            let mut screen = Screen::new();
            screen.app.lib.private = false;
            Arc::make_mut(screen.app.selected.as_mut().unwrap()).id = id;
            screen.app.lib.spoiler_protection = true;
            screen.app.lib.compact = true;
            screen.app.lib.manual_source = true;
            screen.app.edition.shown = true;
            screen.settle();
            let title = screen.label(first).center();
            let icon = pos2(243. + 2269. - 24., title.y);
            for (pos, button) in [
                (icon, PointerButton::Primary),
                (title, PointerButton::Secondary),
            ] {
                screen.click(pos, button);
                assert!(screen.app.dialog.is_none() && screen.app.edition.pending.is_none());
                screen.label("Download episode");
                assert!(!screen.has("Play next"));
                assert_eq!(
                    screen.has("Personal note"),
                    button == PointerButton::Secondary
                );
                assert_eq!(
                    screen.has("Add to queue"),
                    button == PointerButton::Secondary
                );
                if button == PointerButton::Secondary {
                    assert!(!screen.has("Pixeldrain · English subtitles"));
                    screen.click_label("Download episode");
                }
                screen.label("Pixeldrain · English subtitles");
                screen.label("Pixeldrain · English dub");
                for (label, visible) in [
                    ("One Pace torrent", id == 21),
                    ("Pixeldrain · Original MKV", id == 21),
                    ("Google Drive · Dual audio", id == 269),
                    ("Concentrated Bleach torrent", false),
                ] {
                    assert_eq!(
                        screen.labels.iter().any(|(s, _)| s == label),
                        visible,
                        "{label}"
                    );
                }
                if button == PointerButton::Primary {
                    screen.click(title, PointerButton::Primary);
                    assert!(screen.app.dialog.is_none() && screen.app.edition.pending.is_none());
                } else {
                    screen.key(Key::Escape);
                    assert!(!screen.has("Pixeldrain · English subtitles"));
                    screen.label("Add to queue");
                    screen.key(Key::Escape);
                }
                assert!(!egui::Popup::is_any_open(&screen.ctx));
            }
        }
    }

    #[test]
    fn edited_notes_are_separate_from_tv_and_follow_the_release_when_filtered() {
        for (id, index) in [(21, 4), (269, 9)] {
            let mut screen = Screen::new();
            screen.app.lib.private = false;
            let anime = Arc::make_mut(screen.app.selected.as_mut().unwrap());
            anime.id = id;
            let title = if id == 21 { "ONE PIECE" } else { "Bleach" };
            anime.title = title.into();
            let anime = screen.app.selected.clone().unwrap();
            let edit = &edits::catalog(id)[index];
            let key = edit.note_key(id);
            let original = format!("{id}:{}", index + 1);
            screen.app.lib.notes.insert(
                original.clone(),
                crate::library::PersonalNote {
                    title: title.into(),
                    text: "TV note".into(),
                    ..Default::default()
                },
            );
            screen.app.lib.spoiler_protection = true;
            screen.app.edition.shown = true;
            screen.app.edition.arc = Some(&edit.arc);
            screen.settle();
            assert!(!screen.has("Note"));
            let label = edit.label(false);
            screen.click(screen.label(&label).center(), PointerButton::Secondary);
            screen.click_label("Personal note");
            let caption = format!("•  Personal note · {} · {label}", edits::name(id).unwrap());
            screen.label(&caption);
            screen.label("Write a note");
            screen.frame(vec![Event::Text("Edit note".into())]);
            screen.settle();
            screen.click_label("Save note");
            screen.label("Note");
            assert_eq!(screen.app.lib.notes[&key].text, "Edit note");
            assert!(screen.app.lib.entries.is_empty());
            screen.app.edition.arc = None;
            screen.settle();
            screen.click(screen.label(&label).center(), PointerButton::Secondary);
            screen.click_label("Personal note");
            screen.label("Edit note");
            screen.click_label("Delete note");
            assert!(!screen.app.lib.notes.contains_key(&key));
            assert_eq!(screen.app.lib.notes[&original].text, "TV note");
            screen.app.lib.private = true;
            screen.app.open_edit_note(&anime, edit);
            assert!(screen.app.dialog.is_none());
            screen.click(screen.label(&label).center(), PointerButton::Secondary);
            assert!(!screen.has("Personal note"));
        }
    }

    #[test]
    fn download_season_requires_confirmation_and_respects_the_filler_switch() {
        let mut screen = Screen::new();
        let dest = tempfile::tempdir().unwrap();
        screen.app.lib.download_folder = Some(dest.path().to_owned());
        screen.app.hide_filler = false;
        screen.settle();
        screen.click(
            screen.label("Download season").center(),
            PointerButton::Primary,
        );
        assert!(screen.app.dialog == Some(Dialog::Batch));
        assert!(!screen.app.unfinished_downloads());
        screen.click(pos2(20., 20.), PointerButton::Primary);
        assert!(screen.app.dialog.is_none());
        assert!(!screen.app.unfinished_downloads());
        screen.click(
            screen.label("Download season").center(),
            PointerButton::Primary,
        );
        screen.wait_for_plan();
        let button = screen.label("Download 1180 episodes");
        assert!(screen.dialog().contains_rect(button));
        screen.click(screen.label("Skip filler").center(), PointerButton::Primary);
        screen.label("1 filler skipped");
        screen.click(
            screen.label("Download 1179 episodes").center(),
            PointerButton::Primary,
        );
        assert!(screen.app.dialog.is_none());
        assert!(screen.app.unfinished_downloads());
        assert!(screen.app.notice.starts_with("1179 episodes queued"));
        assert!(!screen.app.hide_filler);
    }

    impl Screen {
        fn wait_for_plan(&mut self) {
            let started = Instant::now();
            while self
                .labels
                .iter()
                .any(|(text, _)| text.starts_with("Checking folder"))
            {
                self.settle();
                assert!(started.elapsed() < Duration::from_secs(3));
            }
            self.settle();
            let height = self.dialog().height();
            self.settle();
            assert!((self.dialog().height() - height).abs() < 1.);
        }
    }

    #[test]
    fn download_arc_starts_with_the_selected_arc_or_asks_for_one() {
        let mut screen = Screen::new();
        let dest = tempfile::tempdir().unwrap();
        screen.app.lib.download_folder = Some(dest.path().to_owned());
        screen.app.edition.shown = true;
        screen.app.pending.extend(1..=4);
        screen.settle();
        screen.click(
            screen.label("Download arc").center(),
            PointerButton::Primary,
        );
        screen.wait_for_plan();
        screen.click(screen.label("Download").center(), PointerButton::Primary);
        assert!(!screen.app.unfinished_downloads() && screen.app.dialog == Some(Dialog::Batch));
        screen.click(
            screen.label("Choose an arc").center(),
            PointerButton::Primary,
        );
        screen.click(screen.label("Orange Town").center(), PointerButton::Primary);
        screen.label("Download 3 episodes");
        screen.key(Key::Escape);
        assert!(screen.app.dialog.is_none() && !screen.app.unfinished_downloads());
        screen.app.edition.arc = Some("Romance Dawn");
        screen.settle();
        screen.click(
            screen.label("Download arc").center(),
            PointerButton::Primary,
        );
        screen.wait_for_plan();
        screen.label("Romance Dawn");
        screen.click(
            screen.label("One Pace torrent").center(),
            PointerButton::Primary,
        );
        screen.click(
            screen.label("Pixeldrain · English subtitles").center(),
            PointerButton::Primary,
        );
        screen.click(
            screen.label("Download 4 episodes").center(),
            PointerButton::Primary,
        );
        assert!(screen.app.dialog.is_none());
        assert!(screen.app.notice.starts_with("4 episodes queued"));
    }

    #[test]
    fn arc_menu_and_sort_fit_narrow_and_wide_episode_headers() {
        let mut screen = Screen::new();
        let mut anime = screen.app.selected.as_deref().unwrap().clone();
        anime.id = 269;
        screen.app.select(anime);
        screen.app.episode_data.requested = true;
        screen.app.edition.shown = true;
        screen.app.descending = true;
        for width in [
            270., 320., 371., 372., 440., 494., 495., 510., 623., 624., 815., 816., 920.,
        ] {
            screen.frame_with_width(vec![], width);
            let arcs = screen.label("All arcs");
            let sort = screen.label("Descending");
            let download = screen.label("Download arc");
            assert!(download.left() >= 243. && download.right() <= 243. + width);
            assert!(!download.expand(7.).intersects(arcs) && !download.intersects(sort));
            assert!(
                arcs.left() >= 243. && sort.right() + 40. <= 243. + width,
                "width {width}, arcs {arcs:?}, sort {sort:?}"
            );
            assert!((arcs.center().y - sort.center().y).abs() <= 2.);
            assert!(arcs.right() < sort.left());
            for label in ["Episodes", "Original", "Concentrated Bleach"] {
                let tab = screen.label(label);
                assert!(
                    !tab.intersects(arcs)
                        && !tab.intersects(sort)
                        && !tab.intersects(download.expand(8.)),
                    "width {width}, {label}: {tab:?}, arcs {arcs:?}, sort {sort:?}"
                );
            }
        }
    }
    #[test]
    fn arc_menu_sits_beside_sort_and_only_reverses_the_selected_arc() {
        let mut screen = Screen::new();
        screen.app.pending.extend(1..=4);
        screen.app.lib.spoiler_protection = true;
        screen.settle();
        screen.click(screen.label("One Pace").center(), PointerButton::Primary);
        let arcs = screen.label("All arcs");
        let sort = screen.label("Ascending");
        assert!((arcs.center().y - sort.center().y).abs() <= 2.);
        assert!(arcs.right() < sort.left() && sort.left() - arcs.left() < 220.);
        assert!(
            screen
                .labels
                .iter()
                .any(|(s, _)| s.starts_with("Prologue · Chapter 1"))
        );
        assert!(
            !screen
                .labels
                .iter()
                .any(|(s, _)| s.contains("Skipped filler"))
        );
        screen.click(arcs.center(), PointerButton::Primary);
        screen.click(screen.label("Orange Town").center(), PointerButton::Primary);
        assert!(screen.label("Orange Town 01").top() < screen.label("Orange Town 03").top());
        assert!(screen.label("05").top() < screen.label("07").top());
        assert!(!screen.has("01"));
        screen.click(screen.label("Ascending").center(), PointerButton::Primary);
        assert!(screen.label("Orange Town 03").top() < screen.label("Orange Town 01").top());
        assert!(screen.label("07").top() < screen.label("05").top());
        assert!(
            !screen
                .labels
                .iter()
                .any(|(s, _)| s.starts_with("Romance Dawn"))
        );
        screen.click(screen.label("Orange Town").center(), PointerButton::Primary);
        screen.click(screen.label("All arcs").center(), PointerButton::Primary);
        assert!(
            screen.label("Warship Island 01 (April Fools 2025)").top()
                < screen.label("One Piece Fan Letter").top()
        );
    }
    #[test]
    fn edited_episode_columns_follow_the_original_and_keep_their_catalog_numbers() {
        for (id, arc, offset) in [(21, "Orange Town", 4), (269, "Soul Society", 9)] {
            for compact in [false, true] {
                let mut screen = Screen::new();
                let mut a = screen.app.selected.as_deref().unwrap().clone();
                a.id = id;
                screen.app.select(a);
                screen.app.episode_data.requested = true;
                screen.app.pending.extend(1..=4);
                screen.app.lib.compact = compact;
                screen.app.lib.spoiler_protection = true;
                screen.settle();
                let number_x = screen.label("01").left();
                let title_x = screen.label("Episode 1").left();
                screen.click_label(edits::name(id).unwrap());
                for filter in [None, Some(arc)] {
                    screen.app.edition.arc = filter;
                    for reverse in [false, true] {
                        screen.app.descending = reverse;
                        screen.settle();
                        let rows = edits::arc_rows(id, filter);
                        let start = if filter.is_some() { offset } else { 0 };
                        for i in 0..3 {
                            let j = if reverse { rows.len() - 1 - i } else { i };
                            let number = screen.label(&format!("{:02}", start + j + 1));
                            let name = screen.label(&rows[j].label(false));
                            assert_eq!(number.left(), number_x);
                            assert_eq!(name.left(), title_x);
                            assert!((number.center().y - name.center().y - 8.).abs() < 1.);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn legacy_detail_positions_and_episode_controls() {
        let mut screen = Screen::new();
        screen.settle();
        for (text, x, y) in [
            ("ONE PIECE", 459., 212.),
            ("01", 363., 624.),
            ("Episode 1", 407., 624.),
            ("Second episode", 407., 697.),
        ] {
            let rect = screen.label(text);
            assert!(
                (rect.left() - x).abs() <= 1. && (rect.center().y - y).abs() <= 4.,
                "{text} at {rect:?}"
            );
        }
        let watch_order = screen.label("Watch order");
        assert_eq!(screen.label("Show more").center().y, watch_order.center().y);
        screen.click(screen.label("Show more").center(), PointerButton::Primary);
        assert!(screen.app.description_open);
        let moved = screen.label("Watch order");
        assert_eq!(screen.label("Show less").center().y, moved.center().y);
        assert_eq!(moved.left(), watch_order.left());
        screen.click(screen.label("Show less").center(), PointerButton::Primary);
        screen.click(screen.label("Hide filler").center(), PointerButton::Primary);
        assert!(screen.app.hide_filler);
        assert!(!screen.labels.iter().any(|(s, _)| s == "Second episode"));
        screen.click(screen.label("Ascending").center(), PointerButton::Primary);
        assert!(screen.app.descending);
        assert!(screen.label("1180").top() < screen.label("1179").top());
        screen.click(pos2(2494., 553.), PointerButton::Primary);
        assert!(!screen.app.episodes_open);
    }

    #[test]
    fn title_and_episode_notes_do_not_include_playback_controls() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.settle();
        let anime = screen.app.selected.clone().unwrap();
        for (episode, caption) in [(0, "•  Personal note"), (2, "•  Personal note · Episode 2")]
        {
            screen.app.open_note(&anime, episode);
            screen.settle();
            let title = screen.label("ONE PIECE");
            let label = screen.label(caption);
            assert!(label.left() > title.right());
            assert!((label.center().y - title.center().y).abs() <= 2.);
            assert!(label.bottom() < screen.label("Write a note").top());
            assert!(!screen.has("Nen") && !screen.has("Personal note"));
            assert!(
                !screen
                    .labels
                    .iter()
                    .any(|(t, _)| t.contains("exported backups"))
            );
            let output = screen.frame(Vec::new());
            let hint = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == "Write a note" => {
                        Some(t.galley.job.sections[0].format.color)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(hint.a() < screen.ctx.style().visuals.text_color().a());
            assert!(!screen.has("Skip filler automatically"));
            screen.frame(vec![Event::Text("draft".into())]);
            let settings = screen.dialog().right_top() + vec2(-78., 37.);
            screen.click(settings, PointerButton::Primary);
            assert!(!egui::Popup::is_any_open(&screen.ctx));
            assert!(!screen.has("Skip filler automatically"));
            assert!(screen.app.lib.skip_filler.is_empty());
            assert_eq!(screen.app.dialog, Some(Dialog::Watch));
            screen.label("draft");
            screen.click_label("Cancel");
            assert!(screen.app.dialog.is_none());
            assert!(screen.app.lib.notes.is_empty() && screen.app.lib.entries.is_empty());
        }
    }

    #[test]
    fn long_movie_note_wraps_and_has_no_series_setting() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        let movie = Anime {
            id: 1234,
            title: "This movie title needs more than one line to fit in the note editor".repeat(3),
            format: "MOVIE".into(),
            ..Default::default()
        };
        screen.app.open_note(&movie, 0);
        screen.settle();
        let label = screen.label("Personal note");
        assert!(label.top() >= screen.label(&movie.title).bottom());
        assert!(label.bottom() < screen.label("Write a note").top());
        assert!(screen.dialog().contains_rect(screen.label("Save note")));
        let settings = screen.dialog().right_top() + vec2(-78., 37.);
        screen.click(settings, PointerButton::Primary);
        assert!(!screen.has("Skip filler automatically"));
        screen.click_label("Cancel");
        assert!(screen.app.dialog.is_none());
    }

    #[test]
    fn personal_notes_are_local_and_distinguish_titles_and_episodes() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.settle();
        let episode = screen.label("Second episode").center();
        for (point, key, text) in [
            (pos2(300., 220.), "21:0", "Watch again"),
            (episode, "21:2", "見直す · 12:38"),
        ] {
            screen.click(point, PointerButton::Secondary);
            if key == "21:0" {
                assert!(!screen.has("Personal note"));
                screen.hover("More");
            }
            screen.click(
                screen.label("Personal note").center(),
                PointerButton::Primary,
            );
            screen.frame(vec![Event::Text(text.into())]);
            screen.settle();
            screen.click(screen.label("Save note").center(), PointerButton::Primary);
            assert!(screen.app.dialog.is_none());
            assert_eq!(screen.app.lib.notes[key].text, text);
        }
        assert!(screen.app.lib.entries.is_empty());
        screen.label("Note");
        let anime = screen.app.selected.clone().unwrap();
        screen.app.open_note(&anime, 2);
        screen.settle();
        screen.frame(vec![Event::Text("draft".into())]);
        screen.click(pos2(12., 12.), PointerButton::Primary);
        assert_eq!(screen.app.lib.notes["21:2"].text, "見直す · 12:38");
        screen.app.open_note(&anime, 2);
        screen.settle();
        screen.click(screen.label("Delete note").center(), PointerButton::Primary);
        assert!(!screen.app.lib.notes.contains_key("21:2"));
        assert_eq!(screen.app.lib.notes["21:0"].text, "Watch again");
        screen.app.lib.private = true;
        screen.app.open_note(&anime, 0);
        assert!(screen.app.dialog.is_none());
    }

    #[test]
    fn protected_episode_and_synopsis_require_progress_or_explicit_reveal() {
        let mut screen = Screen::new();
        screen.app.lib.spoiler_protection = true;
        screen.settle();
        screen.label("Episode 2");
        assert!(screen.app.episode_title(21, 2).is_none());
        assert!(!screen.labels.iter().any(|(s, _)| s.contains("First line")));
        screen.click(
            screen.label("Show synopsis").center(),
            PointerButton::Primary,
        );
        assert!(screen.labels.iter().any(|(s, _)| s.contains("First line")));
        screen.click(
            screen.label("Hide synopsis").center(),
            PointerButton::Primary,
        );
        let anime = screen.app.selected.clone().unwrap();
        screen.app.lib.entry(&anime).complete_episode(2);
        screen.settle();
        screen.label("Second episode");
        assert!(!screen.app.hide_episode(21, 2));
        assert!(screen.app.hide_episode(21, 1));
        assert!(screen.app.hide_episode(99, 2));
    }

    #[test]
    fn queue_and_download_availability_in_episode_menu() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.settle();
        let pos = screen.label("Second episode").center();
        screen.click(pos, PointerButton::Secondary);
        screen.label("Download episode");
        screen.label("Choose a source");
        assert!(!screen.has("Play local file") && !screen.has("Play next"));
        assert!(!screen.has("Add to end") && !screen.has("Add to front"));
        assert!(!screen.labels.iter().any(|(s, _)| s == "Add to room queue"));
        screen.click(
            screen.label("Add to queue").center(),
            PointerButton::Primary,
        );
        assert_eq!(screen.app.lib.solo_queue.len(), 1);
        assert!(screen.app.lib.entries.is_empty());
        screen.app.together = together::Together::queue_test_guest();
        screen
            .app
            .lib
            .entry(&screen.app.selected.clone().unwrap())
            .complete_episode(2);
        screen.settle();
        screen.click(pos, PointerButton::Secondary);
        screen.label("Download episode");
        screen.label("Add to room queue");
        assert!(
            !screen
                .labels
                .iter()
                .any(|(s, _)| matches!(s.as_str(), "Add to queue" | "Play next"))
        );
        assert!(screen.app.first_queued().is_none());
        assert!(
            !screen
                .labels
                .iter()
                .any(|(s, _)| s == "Play local file" || s == "Choose a source")
        );
        screen.key(Key::Escape);
        Arc::make_mut(screen.app.selected.as_mut().unwrap()).next_episode = 2;
        screen.settle();
        screen.click(pos, PointerButton::Secondary);
        assert!(
            !screen
                .labels
                .iter()
                .any(|(s, _)| s == "Download episode" || s == "Add to room queue")
        );
    }

    #[test]
    fn queue_flyout_opens_inward_at_the_right_edge() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.settle();
        screen.click(screen.label("Episode 1").center(), PointerButton::Secondary);
        screen.click_label("Add to queue");
        let y = screen.label("Second episode").center().y;
        screen.click(pos2(2480., y), PointerButton::Secondary);
        screen.hover("Add to queue");
        let parent = screen.label("Add to queue");
        for label in ["Add to front", "Add to end"] {
            let item = screen.label(label);
            assert!(item.right() < parent.left());
            assert!(screen.ctx.content_rect().contains_rect(item));
        }
        screen.click_label("Add to end");
        assert_eq!(screen.app.lib.solo_queue.len(), 2);
        assert!(screen.app.dialog.is_none() && screen.app.playing.is_none());
    }

    #[test]
    fn queue_flyout_positions_moves_and_removes_without_starting_playback() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.settle();
        let one = screen.label("Episode 1").center();
        let two = screen.label("Second episode").center();
        let three = screen.label("Episode 3").center();
        screen.click(one, PointerButton::Secondary);
        screen.click_label("Add to queue");
        assert!(!egui::Popup::is_any_open(&screen.ctx));
        for (point, action) in [(two, "Add to end"), (three, "Add to front")] {
            screen.click(point, PointerButton::Secondary);
            screen.hover("Add to queue");
            assert!(screen.has("Add to front") && screen.has("Add to end"));
            screen.click_label(action);
            assert!(!egui::Popup::is_any_open(&screen.ctx));
        }
        assert_eq!(screen.app.lib.solo_queue.len(), 3);
        screen.click(three, PointerButton::Secondary);
        assert!(screen.has("Remove from queue") && !screen.has("In queue"));
        screen.click_label("Remove from queue");
        screen.click(one, PointerButton::Secondary);
        assert!(screen.has("Remove from queue") && !screen.has("In queue"));
        screen.key(Key::Escape);
        screen.click(two, PointerButton::Secondary);
        screen.click_label("In queue");
        screen.click_label("Move to front");
        assert_eq!(screen.app.lib.solo_queue.len(), 2);
        screen.click(one, PointerButton::Secondary);
        screen.hover("In queue");
        screen.click_label("Remove from queue");
        assert_eq!(screen.app.lib.solo_queue.len(), 1);
        assert!(screen.app.playing.is_none() && screen.app.dialog.is_none());
        assert!(screen.app.lib.entries.is_empty());
    }

    #[test]
    fn card_flyout_supports_arrows_escape_and_outside_click() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.settle();
        let poster = pos2(300., 220.);
        let row = screen.label("Second episode").center();
        screen.click(poster, PointerButton::Secondary);
        assert!(screen.has("Favorite") && screen.has("Watch status") && screen.has("More"));
        assert!(!screen.has("Mark as completed") && !screen.has("Anime settings"));
        screen.key(Key::End);
        screen.key(Key::ArrowRight);
        screen.label("Personal note");
        screen.key(Key::ArrowLeft);
        assert!(!screen.has("Personal note"));
        screen.key(Key::ArrowUp);
        screen.key(Key::ArrowRight);
        screen.label("Edit progress");
        screen.key(Key::Escape);
        assert!(!screen.has("Edit progress") && screen.has("Watch status"));
        screen.key(Key::ArrowRight);
        screen.key(Key::Enter);
        assert!(matches!(screen.app.watch, Action::Edit { .. }));
        screen.key(Key::Escape);
        screen.click(poster, PointerButton::Secondary);
        screen.hover("More");
        screen.click(row, PointerButton::Primary);
        assert!(!egui::Popup::is_any_open(&screen.ctx));
        assert!(screen.app.dialog.is_none() && screen.app.playing.is_none());
    }

    #[test]
    fn source_picker_respects_group_order_without_promoting_other_results() {
        let mut screen = Screen::new();
        let app = &mut screen.app;
        app.lib.player.per_anime = Some(true);
        app.lib.choices_mut(Some(21)).groups = "First, Second".into();
        let release = |title: &str, seeds| Release {
            title: title.into(),
            provider: "Nyaa",
            seeds,
            size: "1 GiB".into(),
            hash: "a".repeat(40),
            audio: catalog::sources::Audio::parse(title),
            download_id: None,
            target: None,
        };
        app.results_rel = vec![
            release("[Other] Example 1080p", 21),
            release("[Second] Example 1080p", 12),
            release("[First] Example 720p", 1),
            release("[First] Example 720p", 3),
            release("[First] Wrong episode 1080p", 99),
        ];
        app.matched_releases = 4;
        app.show_releases();
        let order: Vec<_> = app.results_rel.iter().map(|r| r.seeds).collect();
        assert_eq!(order, [3, 1, 12, 21, 99]);
        assert_eq!(app.matched_releases, 4);
    }

    #[test]
    fn anime_settings_open_beside_notes_and_from_the_card_menu() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        screen.app.lib.player.per_anime = Some(false);
        screen.settle();
        let button = pos2(379., 476.);
        screen.click(button, PointerButton::Primary);
        for label in [
            "•  Anime settings",
            "Playback",
            "Subtitles",
            "Skip filler automatically",
            "Skip intros and outros",
            "Skip recaps",
            "Preferred audio",
            "Preferred subtitles",
            "Playback speed",
            "Source provider",
            "Preferred release groups",
            "Reset to defaults",
        ] {
            assert!(
                screen.dialog().contains_rect(screen.label(label)),
                "{label}"
            );
        }
        assert!(!screen.has("Remember playback preferences"));
        assert!(screen.app.lib.player.series.is_empty());
        let first = Item::Series(screen.app.selected.as_deref().unwrap().clone(), 1);
        assert_eq!(screen.app.next_series(&first).unwrap().1, 2);
        screen.click_label("Skip filler automatically");
        assert!(screen.app.lib.skip_filler.contains(&21));
        assert_eq!(screen.app.next_series(&first).unwrap().1, 3);
        assert!(!screen.app.hide_filler);
        screen.click_label("Default · Japanese");
        screen.click_label("English");
        screen.click_label("Default · English");
        screen.click_label("Off");
        screen.click_label("Skip intros and outros");
        screen.click_label("Skip recaps");
        let speed = screen.label("100%").center() + vec2(54., 0.);
        screen.click(speed, PointerButton::Primary);
        screen.click_label("Subtitles");
        for label in [
            "Size",
            "Vertical position",
            "Subtitle delay",
            "Colour",
            "Outline colour",
            "Drop shadow",
            "Subtitle preview",
        ] {
            assert!(
                screen.dialog().contains_rect(screen.label(label)),
                "{label}"
            );
        }
        for text in ["100%", "5%", "0.0 s"] {
            screen.click(
                screen.label(text).center() + vec2(54., 0.),
                PointerButton::Primary,
            );
        }
        screen.click_label("Drop shadow");
        let lib = &screen.app.lib;
        assert!(!lib.scoped());
        assert_eq!(lib.audio_for(21), "eng");
        assert_eq!(lib.audio_for(269), "jpn");
        let settings = lib.choices(Some(21));
        assert_eq!(settings.subtitle_language.as_deref(), Some("off"));
        assert_eq!(settings.skip_themes, Some(!lib.skip_themes));
        assert_eq!(settings.skip_recaps, Some(!lib.skip_recaps));
        assert_eq!(settings.speed, Some(1.05));
        assert_eq!(settings.size, Some(105));
        assert_eq!(settings.position, Some(6));
        assert_eq!(settings.delay, Some(0.1));
        assert_eq!(settings.shadow, Some(!lib.subtitle_shadow));
        assert_eq!(lib.choices(Some(269)).speed, None);
        assert!(lib.entries.is_empty());
        screen.click(pos2(21., 21.), PointerButton::Primary);
        assert!(screen.app.dialog.is_none());
        screen.click(pos2(300., 220.), PointerButton::Secondary);
        screen.click_label("More");
        screen.click_label("Anime settings");
        screen.label("English");
        screen.label("Off");
        screen.label("105%");
        screen.click_label("English");
        screen.click_label("Default · Japanese");
        assert_eq!(screen.app.lib.audio_for(21), "jpn");
        assert_eq!(screen.app.lib.choices(Some(21)).size, Some(105));
        screen.click_label("Reset to defaults");
        screen.label("Default · Japanese");
        screen.label("Default · English");
        assert!(!screen.app.lib.skip_filler.contains(&21));
        assert_eq!(screen.app.next_series(&first).unwrap().1, 2);
        assert!(!screen.app.lib.scoped_for(21));
        assert!(screen.app.lib.anime_choices(21).is_none());
        screen.key(Key::Escape);
        assert!(screen.app.dialog.is_none());
    }

    #[test]
    fn anime_language_and_provider_can_follow_defaults_or_override_the_file() {
        let mut screen = Screen::new();
        screen.app.lib.private = false;
        let a = screen.app.selected.clone().unwrap();
        screen.app.open_anime_settings(&a);
        screen.settle();
        screen.click_label("Default · All providers");
        screen.click_label("Nyaa");
        screen.click_label("Default · Japanese");
        screen.click_label("Use file default");
        assert_eq!(screen.app.lib.audio_for(21), "");
        assert_eq!(screen.app.lib.source_policy(21, 1).provider, "Nyaa");
        assert_eq!(screen.app.lib.source_policy(269, 1).provider, "all");
        screen.click_label("Nyaa");
        screen.click_label("Default · All providers");
        assert_eq!(screen.app.lib.source_policy(21, 1).provider, "all");
        screen.click_label("Use file default");
        screen.click_label("Default · Japanese");
        assert!(!screen.app.lib.scoped_for(21));
        assert!(screen.app.lib.anime_choices(21).is_none());
        assert_eq!(screen.app.lib.audio_for(21), "jpn");
    }

    #[test]
    fn anime_settings_hide_inapplicable_options_and_do_not_record_private_activity() {
        let mut screen = Screen::new();
        let mut a = screen.app.selected.as_deref().unwrap().clone();
        screen.app.open_anime_settings(&a);
        assert!(screen.app.dialog.is_none());
        screen.app.lib.private = false;
        a.id = 0;
        screen.app.open_anime_settings(&a);
        assert!(screen.app.dialog.is_none());
        a.id = 345;
        a.original = true;
        screen.app.open_anime_settings(&a);
        screen.settle();
        assert!(!screen.has("Skip filler automatically"));
        screen.label("Skip intros and outros");
        screen.key(Key::Escape);
        a.original = false;
        a.format = "MOVIE".into();
        a.title = "This movie has a long title that wraps in the settings header ".repeat(3);
        screen.app.open_anime_settings(&a);
        screen.settle();
        assert!(!screen.has("Skip filler automatically") && !screen.has("Skip recaps"));
        assert!(screen.label("Anime settings").top() >= screen.label(&a.title).bottom());
        assert!(
            screen
                .dialog()
                .contains_rect(screen.label("Playback speed"))
        );
        screen.click_label("Subtitles");
        assert!(
            screen
                .dialog()
                .contains_rect(screen.label("Subtitle preview"))
        );
        screen.click(
            screen.dialog().right_top() + vec2(-40., 37.),
            PointerButton::Primary,
        );
        assert!(screen.app.dialog.is_none());
        assert!(screen.app.lib.player.series.is_empty() && screen.app.lib.entries.is_empty());
    }

    #[test]
    fn context_menu_has_only_one_highlight() {
        let mut screen = Screen::new();
        screen.settle();
        screen.click(pos2(300., 220.), PointerButton::Secondary);
        let first = screen.label("Favorite").center();
        let second = screen.label("Save").center();
        // The popup fades in. Check for any painted row behind the label.
        let highlighted = |output: &egui::FullOutput, point: Pos2| {
            output.shapes.iter().any(
                |s| matches!(&s.shape, Shape::Rect(r) if r.fill.a() > 0 && r.rect.height() < 35. && r.rect.contains(point)),
            )
        };
        let initial = screen.frame(vec![Event::PointerMoved(second)]);
        assert!(highlighted(&initial, second));
        assert!(!highlighted(&initial, first));
        screen.key(Key::Home);
        let keyboard = screen.frame(Vec::new());
        assert!(highlighted(&keyboard, first));
        assert!(!highlighted(&keyboard, second));
        let moved = screen.frame(vec![Event::PointerMoved(second + vec2(3., 0.))]);
        assert!(highlighted(&moved, second));
        assert!(!highlighted(&moved, first));
    }

    #[test]
    fn shelf_link_and_friend_hover_are_immediate_and_exclusive() {
        let mut screen = Screen::new();
        let title = screen.app.selected.as_deref().cloned().unwrap();
        let items = [title];
        screen.app.friends.users.insert(21, vec!["Friend".into()]);
        let mut draw = |seconds, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 780.))),
                time: Some(seconds),
                events,
                ..Default::default()
            };
            screen.ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        screen.app.cards(ui, &items, "Trending", false);
                    });
            })
        };
        let labels = |frame: &egui::FullOutput, name: &str| {
            frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == name => {
                        Some(Rect::from_min_size(t.pos, t.galley.size()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let normal = draw(0., Vec::new());
        let more = labels(&normal, "View more")[0];
        let cover = normal
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.rect.width() > 100.
                        && (r.rect.height() - r.rect.width() * 1.5).abs() < 1. =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .unwrap();
        let underline = |frame: &egui::FullOutput| {
            frame.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::LineSegment {points, ..}
                if (points[0].x-more.left()).abs()<1. && (points[1].x-more.right()).abs()<1.
                && (points[0].y-more.center().y-8.).abs()<1.)
            })
        };
        assert!(!underline(&normal));
        let link = draw(0.1, vec![Event::PointerMoved(more.center())]);
        assert_eq!(
            link.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        assert!(underline(&link));
        draw(0.2, vec![Event::PointerMoved(cover.center())]);
        draw(1., Vec::new());
        let title = draw(1.5, Vec::new());
        assert_eq!(labels(&title, "ONE PIECE").len(), 2);
        let icon = cover.left_bottom() + vec2(19.5, -19.5);
        for frame in [
            draw(1.51, vec![Event::PointerMoved(icon)]),
            draw(2.5, Vec::new()),
        ] {
            assert_eq!(labels(&frame, "ONE PIECE").len(), 1);
            let tip = labels(&frame, "Friend");
            assert_eq!(tip.len(), 1);
            assert!(tip[0].bottom() < icon.y - 12.5);
        }
        let away = draw(2.51, vec![Event::PointerMoved(cover.center())]);
        assert!(labels(&away, "Friend").is_empty());
    }

    #[test]
    fn context_menu_keyboard_and_edit_progress() {
        let mut screen = Screen::new();
        screen.settle();
        screen.click(pos2(300., 220.), PointerButton::Secondary);
        let first = screen.label("Favorite");
        let second = screen.label("Save");
        assert_eq!(second.top() - first.top(), 31.);
        screen.key(Key::Home);
        screen.key(Key::ArrowDown);
        screen.key(Key::Enter);
        assert!(matches!(screen.app.watch, Action::Save(_)));
        let popup = screen.dialog();
        assert_eq!(popup.size(), vec2(658., 326.));
        for (text, y) in [
            ("Watch Later", 120.),
            ("Default lists", 163.),
            ("Custom Lists", 245.),
        ] {
            let rect = screen.label(text);
            assert!(
                (rect.center().y - popup.top() - y).abs() < 3.,
                "{text} at {rect:?}"
            );
        }
        screen.click(pos2(21., 21.), PointerButton::Primary);
        assert!(screen.app.dialog.is_none());
        assert!(!screen.app.lib.entries.contains_key(&21));
        let anime = screen.app.selected.as_deref().cloned().unwrap();
        screen.app.save_to_list(&anime);
        screen.settle();
        screen.click(screen.label("Watch Later").center(), PointerButton::Primary);
        assert_eq!(screen.app.lib.entries[&21].status, "PLANNING");
        screen.app.edit_watch(&anime);
        screen.settle();
        let popup = screen.dialog();
        assert_eq!(popup.size(), vec2(658., 350.));
        screen.click(screen.label("Planning").center(), PointerButton::Primary);
        screen.click(screen.label("Watching").center(), PointerButton::Primary);
        screen.click(popup.min + vec2(70., 220.), PointerButton::Primary);
        screen.key(Key::ArrowUp);
        screen.key(Key::Enter);
        assert!(screen.app.dialog.is_none());
        assert_eq!(screen.app.lib.entries[&21].status, "CURRENT");
        assert_eq!(screen.app.lib.entries[&21].progress, 1);
    }

    #[test]
    fn outside_click_dismisses_only_the_topmost_popup() {
        let mut screen = Screen::new();
        let anime = screen.app.selected.as_deref().cloned().unwrap();
        screen.app.edit_watch(&anime);
        screen.settle();
        screen.click(screen.label("Planning").center(), PointerButton::Primary);
        assert!(egui::Popup::is_any_open(&screen.ctx));
        let outside = screen.dialog().left_center() - vec2(70., 0.);
        screen.click(outside, PointerButton::Primary);
        assert!(!egui::Popup::is_any_open(&screen.ctx));
        assert!(screen.app.dialog == Some(Dialog::Watch));
        screen.click(outside, PointerButton::Primary);
        assert!(screen.app.dialog.is_none());
        assert!(screen.app.lib.entries.is_empty());
    }

    #[test]
    fn outside_click_cancels_list_and_episode_actions() {
        let mut screen = Screen::new();
        let anime = screen.app.selected.as_deref().cloned().unwrap();
        screen.app.lib.entry(&anime).set_status("COMPLETED");
        screen.app.lib.lists.push("Weekend".into());
        let outside = pos2(1120., 390.);
        for rename in [None, Some("Weekend".to_owned())] {
            screen.app.rename_list = rename;
            screen.app.new_list = "Unused".into();
            screen.app.open_dialog(Dialog::NewList);
            screen.settle();
            screen.click(outside, PointerButton::Primary);
            assert!(screen.app.dialog.is_none() && screen.app.rename_list.is_none());
        }
        for action in [
            Action::DeleteList("Weekend".into()),
            Action::Mapping {
                id: anime.id,
                offset: "12".into(),
            },
            Action::Rewatch,
        ] {
            screen.app.watch = action;
            screen.app.open_dialog(Dialog::Watch);
            screen.settle();
            screen.click(outside, PointerButton::Primary);
            assert!(screen.app.dialog.is_none());
        }
        assert_eq!(screen.app.lib.lists, ["Weekend"]);
        assert!(screen.app.lib.episode_offsets.is_empty());
        assert_eq!(screen.app.lib.entries[&anime.id].status, "COMPLETED");
        assert!(screen.app.playing.is_none());
    }

    #[test]
    fn clicking_outside_watch_editor_saves_status_and_progress() {
        let mut screen = Screen::new();
        let anime = screen.app.selected.as_deref().cloned().unwrap();
        screen.app.edit_watch(&anime);
        screen.settle();
        let popup = screen.dialog();
        screen.click(screen.label("Planning").center(), PointerButton::Primary);
        screen.click(screen.label("Rewatching").center(), PointerButton::Primary);
        screen.click(screen.label("0").center(), PointerButton::Primary);
        screen.key(Key::ArrowUp);
        assert!(screen.app.dialog == Some(Dialog::Watch));

        screen.click(popup.right_center() + vec2(70., 0.), PointerButton::Primary);
        assert!(screen.app.dialog.is_none());
        let entry = &screen.app.lib.entries[&anime.id];
        assert_eq!(entry.status, "REPEATING");
        assert_eq!(entry.progress, 1);
    }

    #[test]
    fn mapping_dialog_confirms_once_and_respects_cancel() {
        let mut screen = Screen::new();
        screen.app.episode_data.labels.needs_mapping = true;
        let label = "Set episode numbering for filler labels";
        screen.settle();
        screen.click(screen.label(label).center(), PointerButton::Primary);
        screen.key(Key::Escape);
        assert!(screen.app.lib.episode_offsets.is_empty());
        screen.click(screen.label(label).center(), PointerButton::Primary);
        screen.click(screen.label("0").center(), PointerButton::Primary);
        screen.key(Key::ArrowDown);
        screen.click(
            screen.label("Confirm mapping").center(),
            PointerButton::Primary,
        );
        assert_eq!(screen.app.lib.episode_offsets.get(&21), Some(&-1));
        assert!(!screen.labels.iter().any(|(s, _)| s == label));
    }

    #[test]
    fn custom_list_actions_keep_watch_history() {
        let mut screen = Screen::new();
        let anime = screen.app.selected.as_deref().cloned().unwrap();
        screen.app.lib.entry(&anime).progress = 4;
        screen.app.new_list = "Weekend".to_owned();
        screen.app.open_dialog(Dialog::NewList);
        screen.settle();
        assert_eq!(screen.dialog().size(), vec2(658., 242.));
        screen.key(Key::Enter);
        assert_eq!(screen.app.lib.lists, ["Weekend"]);
        for (label, member) in [("Weekend", true), ("Weekend ✓ (remove)", false)] {
            screen.app.save_to_list(&anime);
            screen.settle();
            screen.click(
                screen.dialog().min + vec2(280., 280.),
                PointerButton::Primary,
            );
            screen.click(screen.label(label).center(), PointerButton::Primary);
            assert_eq!(
                screen.app.lib.entries[&21]
                    .lists
                    .contains(&"Weekend".to_owned()),
                member
            );
        }
        screen.app.rename_list = Some("Weekend".into());
        screen.app.new_list = "Saturday".into();
        screen.app.open_dialog(Dialog::NewList);
        screen.settle();
        screen.click(screen.label("Save").center(), PointerButton::Primary);
        assert_eq!(screen.app.lib.lists, ["Saturday"]);
        screen.app.watch = Action::DeleteList("Saturday".into());
        screen.app.open_dialog(Dialog::Watch);
        screen.settle();
        screen.click(screen.label("Delete list").center(), PointerButton::Primary);
        assert!(screen.app.lib.lists.is_empty());
        assert_eq!(screen.app.lib.entries[&21].progress, 4);
    }

    #[test]
    fn episode_actions_and_rewatch_cancel() {
        let mut screen = Screen::new();
        let anime = screen.app.selected.as_deref().cloned().unwrap();
        screen
            .app
            .lib
            .entry(&anime)
            .record_episode(1, 18., 1478., false);
        screen.settle();
        let row = screen.label("0:18 / 24:38").center();
        screen.click(row, PointerButton::Secondary);
        screen.hover("Watch status");
        screen.label("Mark as completed");
        screen.click(
            screen.label("Reset watch time").center(),
            PointerButton::Primary,
        );
        assert!(!screen.app.lib.entries[&21].positions.contains_key(&1));
        screen.click(row, PointerButton::Secondary);
        screen.click(
            screen.label("Mark as completed").center(),
            PointerButton::Primary,
        );
        assert!(screen.app.lib.entries[&21].is_watched(1));
        screen.app.lib.entry(&anime).set_status("COMPLETED");
        screen.app.watch = Action::Rewatch;
        screen.app.open_dialog(Dialog::Watch);
        screen.settle();
        assert_eq!(screen.dialog().size(), vec2(658., 190.));
        screen.key(Key::Escape);
        assert_eq!(screen.app.lib.entries[&21].status, "COMPLETED");
        assert!(screen.app.lib.entries[&21].history.is_empty());
    }

    #[test]
    fn long_title_wraps_above_watch_controls() {
        let mut screen = Screen::new();
        let mut anime = screen.app.selected.as_deref().cloned().unwrap();
        anime.title = "A long series name spanning several lines of text ".repeat(3);
        screen.app.edit_watch(&anime);
        screen.settle();
        assert!(screen.dialog().height() > 350.);
        assert!(screen.label(&anime.title).bottom() < screen.label("Watch status").top());
        assert!(screen.dialog().contains_rect(screen.label("Delete entry")));
    }

    include!("watch_order_ui_tests.rs");
}
