use super::*;
use egui::{Align2, FontId, Rect, Sense, vec2};

#[derive(Default)]
pub(super) struct Discover {
    pub visited: Vec<Arc<Anime>>,
    pub episodes: Arc<Vec<episode_search::Hit>>,
    pub episodes_pending: bool,
    pub filters: catalog::Filters,
    pub options: Option<(Vec<String>, Vec<String>)>,
    pub options_loading: bool,
    pub more: bool,
    pub last: u32,
    pub failed: bool,
    pub has_title: bool,
    pub refresh: bool,
    pub revision: u64,
    pub matches: Option<Result<Vec<Anime>>>,
    open: bool,
    recent: bool,
    due: Option<Instant>,
    active: Option<usize>,
    options_attempted: bool,
    show_filters: bool,
}

impl Discover {
    pub(super) fn receive_episodes(&mut self, rows: Vec<episode_search::Hit>) {
        self.episodes = Arc::new(rows);
        self.episodes_pending = false;
    }
}

impl App {
    pub(super) fn change_search_privacy(&mut self, ctx: &Context) {
        // Drop pending replies as well as visible results. Tonight and For you
        // also use the most recent Browse results, even after leaving the page.
        if self.catalog_id != 0 {
            self.catalog_id += 1;
        }
        self.dismiss_search();
        self.history = Default::default();
        self.discover = Discover {
            revision: self.discover.revision,
            options: self.discover.options.take(),
            options_loading: self.discover.options_loading,
            options_attempted: self.discover.options_attempted,
            ..Default::default()
        };
        self.results = Arc::default();
        self.loading = false;
        self.pageno = 1;
        self.search.clear();
        self.query.clear();
        self.access.browse = 0;
        self.access.language.clear();
        self.picks.limit = 0;
        self.picks.invalidate();
        self.share = Default::default();
        let id = egui::Id::new("anime search input");
        ctx.memory_mut(|m| {
            m.surrender_focus(id);
            m.data.remove::<egui::text_edit::TextEditState>(id);
        });
        // Keep the current title when starting a private watch. Do not carry
        // that title into normal navigation when the session ends.
        if !self.lib.private
            && self.playing.is_none()
            && self.waiting.is_none()
            && !self.together.connected()
        {
            self.cancel_source();
            self.selected = None;
            self.from_shelf = false;
            self.source_query.clear();
            self.episode_data = Default::default();
            self.edition = Default::default();
            self.watch_order.reset();
            self.credits = Default::default();
        }
        if self.page == "Browse" {
            self.load_catalog(ctx);
        }
    }

    pub(super) fn search_library(&self, query: &str) -> Vec<Anime> {
        if self.lib.private || query.is_empty() {
            return Vec::new();
        }
        self.lib
            .entries
            .values()
            .map(|e| {
                // Do not copy the relation tree for every keystroke.
                let a = &e.anime;
                Anime {
                    id: a.id,
                    mal: a.mal,
                    title: a.title.clone(),
                    aliases: a.aliases.clone(),
                    adult: a.adult,
                    format: a.format.clone(),
                    year: a.year,
                    genres: a.genres.clone(),
                    airing_status: a.airing_status.clone(),
                    cover: a.cover.clone(),
                    episodes: a.episodes,
                    score: a.score,
                    total_known: a.total_known,
                    catalog_only: a.catalog_only,
                    ..Default::default()
                }
            })
            .collect()
    }
    pub(super) fn dismiss_search(&mut self) {
        self.discover.open = false;
        self.discover.recent = false;
        self.discover.due = None;
        self.discover.active = None;
        self.discover.matches = None;
        self.discover.revision += 1;
    }

    pub(super) fn move_search_selection(&mut self, ui: &Ui) -> bool {
        let len = if self.discover.recent {
            self.lib.recent_searches.len()
        } else {
            self.discover
                .matches
                .as_ref()
                .and_then(|m| m.as_ref().ok())
                .map_or(0, Vec::len)
        };
        if !self.discover.open || len == 0 {
            return false;
        }
        let keys = egui::Modifiers::NONE;
        let active = self.discover.active;
        if ui.input_mut(|i| i.consume_key(keys, egui::Key::ArrowDown)) {
            self.discover.active = Some(active.map_or(0, |n| (n + 1) % len));
        } else if ui.input_mut(|i| i.consume_key(keys, egui::Key::ArrowUp)) {
            self.discover.active = Some(active.map_or(len - 1, |n| (n + len - 1) % len));
        }
        active != self.discover.active
    }
    pub(super) fn choose_search(
        &mut self,
        ctx: &Context,
        anime: Option<Anime>,
        recent: Option<usize>,
    ) {
        if let Some(a) = &anime {
            self.query.clone_from(&a.title);
        } else if let Some(text) = recent.and_then(|i| self.lib.recent_searches.get(i)) {
            self.query.clone_from(text);
        }
        self.query = self.query.trim().to_owned();
        if self.query.to_ascii_lowercase().starts_with("nen:") {
            self.import_share(ctx);
            return;
        }
        if !self.lib.private && !self.query.is_empty() {
            self.lib.recent_searches.retain(|q| q != &self.query);
            self.lib.recent_searches.insert(0, self.query.clone());
            self.lib.recent_searches.truncate(5);
            self.dirty = true;
        }
        self.dismiss_search();
        if let Some(a) = anime {
            self.select(a);
        } else {
            self.cancel_source();
            self.selected = None;
            self.expanded = None;
            self.page = "Browse".into();
            self.search.clone_from(&self.query);
            self.pageno = 1;
            self.discover.filters = parse_query(&self.search).1;
            self.load_catalog(ctx);
        }
    }
    pub(super) fn focus_search(&mut self) {
        if !self.lib.private && !self.lib.recent_searches.is_empty() {
            self.discover.recent = true;
            self.discover.open = true;
        } else if !self.trending.is_empty() {
            self.discover.open = true;
            self.discover.matches = Some(Ok(self.trending.iter().take(5).cloned().collect()));
        }
    }
    pub(super) fn search_box(
        &mut self,
        ui: &mut Ui,
        bounds: Rect,
        field: &egui::Response,
        submit: bool,
        moved: bool,
    ) {
        if !ui.is_rect_visible(bounds) {
            if self.discover.open {
                self.dismiss_search();
            }
            return;
        }
        if self.dialog.is_some() {
            return;
        }
        if !self.query.is_empty() {
            let clear =
                Rect::from_center_size(bounds.right_center() - vec2(24., 0.), vec2(30., 32.));
            let close = ui
                .interact(clear, field.id.with("clear"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Clear search");
            if close.hovered() {
                ui.painter()
                    .rect_filled(clear, 4., ui.visuals().widgets.hovered.bg_fill);
            }
            chrome::icon(ui, "Close", clear.center(), ui.visuals().weak_text_color());
            if close.clicked() {
                self.query.clear();
                self.dismiss_search();
                field.request_focus();
                self.focus_search();
                return;
            }
        }
        if self
            .query
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("nen:")
        {
            self.dismiss_search();
            if submit || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.import_share(ui.ctx());
            }
            return;
        }
        if field.changed() || field.gained_focus() {
            self.dismiss_search();
            self.discover.matches = None;
            if !field.changed() || self.query.trim().is_empty() {
                self.focus_search();
            } else if self.query.trim().chars().count() >= 2 {
                self.discover.open = true;
                self.discover.due = Some(Instant::now() + Duration::from_millis(300));
            }
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) || submit {
            let index = self.discover.active;
            let anime = index
                .and_then(|i| self.discover.matches.as_ref()?.as_ref().ok()?.get(i))
                .cloned();
            self.choose_search(ui.ctx(), anime, index);
            return;
        }
        if !self.discover.open {
            return;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dismiss_search();
            return;
        }
        if let Some(due) = self.discover.due {
            if Instant::now() >= due {
                self.discover.due = None;
                let query = self.query.trim().to_owned();
                let id = self.discover.revision;
                let adult = self.lib.show_adult;
                let offline = self.offline.clone();
                let library = self.search_library(&query);
                self.work(ui.ctx(), move || {
                    Msg::Suggestions(
                        id,
                        catalog::suggestions(&query, adult).or_else(|_| {
                            let filters = catalog::Filters {
                                adult,
                                ..Default::default()
                            };
                            Ok(offline
                                .page(filters, &query, 1, 6, &library)?
                                .into_parts(1)
                                .0)
                        }),
                    )
                });
            } else {
                ui.ctx()
                    .request_repaint_after(due.saturating_duration_since(Instant::now()));
            }
        }
        if !self.discover.recent
            && !matches!(&self.discover.matches, Some(Ok(items)) if !items.is_empty())
        {
            if ui.input(|i| i.pointer.any_pressed() && !field.hovered()) {
                self.dismiss_search();
            }
            return;
        }
        let mut selected = None;
        let mut recent = None;
        let width = bounds.width();
        let max_height =
            (ui.ctx().content_rect().bottom() - bounds.bottom() - 16.).clamp(64., 400.);
        let area = egui::Area::new("search suggestions".into())
            .order(egui::Order::Foreground)
            .fixed_pos(bounds.left_bottom() + vec2(0., 7.));
        let popup = area.show(ui.ctx(), |ui| {
            let frame = egui::Frame::new()
                .fill(ui.visuals().window_fill)
                .stroke(ui.visuals().window_stroke)
                .corner_radius(7)
                .inner_margin(5);
            frame.show(ui, |ui| {
                ui.set_width(width - 12.);
                ui.spacing_mut().item_spacing.y = 0.;
                if self.discover.recent {
                    let height =
                        (35. * self.lib.recent_searches.len() as f32).min(max_height - 12.);
                    ui.set_height(height);
                    chrome::vertical_scroll()
                        .id_salt("recent searches")
                        .max_height(height)
                        .show(ui, |ui| {
                            for (i, text) in self.lib.recent_searches.iter().enumerate() {
                                let (r, row) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 35.),
                                    Sense::click(),
                                );
                                row.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text)
                                });
                                if moved && self.discover.active == Some(i) {
                                    row.scroll_to_me(None);
                                }
                                if row.hovered() || self.discover.active == Some(i) {
                                    ui.painter().rect_filled(
                                        r,
                                        5.,
                                        ui.visuals().widgets.hovered.bg_fill,
                                    );
                                }
                                chrome::icon(
                                    ui,
                                    "Changelog",
                                    r.left_center() + vec2(17., 0.),
                                    ui.visuals().weak_text_color(),
                                );
                                let title =
                                    Rect::from_min_max(r.min + vec2(39., 0.), r.max - vec2(8., 0.));
                                if chrome::text_line(
                                    ui,
                                    title,
                                    text,
                                    FontId::proportional(13.),
                                    ui.visuals().text_color(),
                                ) {
                                    row.clone().on_hover_text(text);
                                }
                                if row
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    recent = Some(i);
                                }
                            }
                        });
                    return;
                }
                let matches = self.discover.matches.take();
                match &matches {
                    Some(Ok(rows)) if rows.is_empty() => {
                        ui.weak("No matches.");
                    }
                    Some(Ok(rows)) => {
                        let gap = ui.spacing().item_spacing.y;
                        let height = ((SUGGESTION_HEIGHT + gap) * rows.len() as f32 - gap)
                            .min(max_height - 12.);
                        ui.set_height(height);
                        let scroll = chrome::vertical_scroll()
                            .id_salt(self.discover.revision)
                            .max_height(max_height - 12.);
                        scroll.show(ui, |ui| {
                            for (i, anime) in rows.iter().enumerate() {
                                let active = self.discover.active == Some(i);
                                let response = self.suggestion_row(ui, anime, active);
                                if active && moved {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() {
                                    selected = Some(anime.clone());
                                }
                            }
                        });
                    }
                    Some(Err(_)) => {
                        ui.weak("Could not load suggestions. Press Enter to search again.");
                    }
                    None => {
                        ui.spinner();
                    }
                }
                self.discover.matches = matches;
            });
        });
        if selected.is_some() || recent.is_some() {
            self.choose_search(ui.ctx(), selected, recent);
        } else if ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !popup.response.rect.contains(p) && !bounds.contains(p))
        }) {
            self.dismiss_search();
        }
    }

    fn suggestion_row(&mut self, ui: &mut Ui, anime: &Anime, active: bool) -> egui::Response {
        let (r, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), SUGGESTION_HEIGHT),
            Sense::click(),
        );
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &anime.title)
        });
        if !ui.is_rect_visible(r) {
            return response;
        }
        if response.hovered() || response.has_focus() || active {
            ui.painter()
                .rect_filled(r, 4, ui.visuals().widgets.hovered.bg_fill);
        }
        let cover = Rect::from_center_size(r.left_center() + vec2(25., 0.), vec2(34., 51.));
        ui.painter().rect_filled(cover, 3., ui.visuals().panel_fill);
        self.poster(ui, anime, cover, 1.);
        let details = title_details(anime);
        let offset = if details.is_empty() { 9. } else { 19. };
        let title = Rect::from_min_size(
            r.left_center() + vec2(54., -offset),
            vec2((r.width() - 64.).max(1.), 18.),
        );
        let clipped = chrome::text_line(
            ui,
            title,
            &anime.title,
            chrome::bold(13.),
            ui.visuals().text_color(),
        );
        let short = chrome::text_line(
            ui,
            title.translate(vec2(0., 20.)),
            &details,
            FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        );
        if clipped || short {
            response.on_hover_text(format!("{}\n{details}", anime.title).trim_end())
        } else {
            response
        }
    }

    pub(super) fn load_filter_options(&mut self, ctx: &Context) {
        if self.discover.options.is_none() && !self.discover.options_loading {
            self.discover.options_loading = true;
            self.discover.options_attempted = true;
            let root = self.root.clone();
            let offline = self.offline.clone();
            self.work(ctx, move || {
                Msg::FilterOptions(
                    catalog::cached(&root, "filters", 86400, catalog::filter_options)
                        .or_else(|_| offline.options()),
                )
            });
        }
    }
    pub(super) fn browse_filters(&mut self, ui: &mut Ui) {
        let searching = self.discover.has_title;
        let first = if self.results.first().is_some_and(|a| a.catalog_only) {
            "Top rated"
        } else {
            "Trending"
        };
        let mut section = None;
        let bar = ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6., 3.);
            for (title, season) in [(first, false), ("This season", true)] {
                if chrome::tab(
                    ui,
                    title,
                    !searching && self.discover.filters.this_season == season,
                ) {
                    section = Some(season);
                }
            }
            if searching {
                chrome::tab(ui, "Search", true);
            }
            let mut room = ui.available_size_before_wrap().x;
            let tools = if self.lib.private { 0. } else { 72. };
            if room < tools + 34. {
                ui.end_row();
                room = ui.available_size_before_wrap().x;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let compact = room < 304.;
                ui.spacing_mut().item_spacing.x = if compact { 6. } else { 12. };
                if !self.lib.private {
                    for (tab, label, icon) in [
                        (0, "Tonight", "Changelog"),
                        (2, "Saved searches", "Bookmark"),
                    ] {
                        let pressed = if compact {
                            chrome::square_sized(ui, icon, label, true, 30.).clicked()
                        } else {
                            chrome::quiet_button(ui, label, true)
                        };
                        if pressed {
                            self.open_picks(tab);
                        }
                    }
                }
                let toggle = if room - tools < panels::action_width(ui, "Filters") {
                    chrome::square_sized(ui, "Settings", "Filters", true, 30.)
                } else {
                    panels::action(ui, "Settings", "Filters", self.discover.show_filters)
                };
                if toggle.clicked() {
                    self.discover.show_filters = !self.discover.show_filters;
                }
            });
        });
        let bounds = bar.response.rect;
        ui.painter().hline(
            bounds.x_range(),
            bounds.bottom() + 1.,
            ui.visuals().window_stroke,
        );
        ui.add_space(10.);
        if let Some(season) = section {
            self.search.clear();
            self.query.clear();
            self.discover.has_title = false;
            self.discover.filters = catalog::Filters {
                this_season: season,
                ..Default::default()
            };
        }

        let changed = if self.discover.show_filters {
            if !self.discover.options_attempted {
                self.load_filter_options(ui.ctx());
            }
            let mut changed = self.filter_fields(ui);
            ui.add_space(6.);
            ui.horizontal(|ui| {
                if chrome::quiet_button(ui, "Clear all", false) {
                    let f = &mut self.discover.filters;
                    changed |= *f != catalog::Filters::default();
                    *f = Default::default();
                    self.picks.limit = 0;
                    self.access.browse = 0;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("Show results").min_size(egui::vec2(106., 30.)))
                        .clicked()
                    {
                        self.discover.show_filters = false;
                    }
                });
            });
            ui.add_space(10.);
            changed
        } else {
            self.active_filters(ui)
        };
        if changed {
            let f = &mut self.discover.filters;
            f.this_season = false;
            let (title, _) = parse_query(&self.search);
            self.search = f.query(&title);
            self.query.clone_from(&self.search);
        }
        if changed || section.is_some() {
            self.pageno = 1;
            self.load_catalog(ui.ctx());
        }
    }

    // Episode counts and track availability only filter the current results.
    fn active_filters(&mut self, ui: &mut Ui) -> bool {
        let f = &mut self.discover.filters;
        let mut changed = false;
        let fields = [
            &mut f.genre,
            &mut f.tag,
            &mut f.year,
            &mut f.season,
            &mut f.format,
            &mut f.status,
        ];
        if fields.iter().all(|s| s.is_empty()) && self.picks.limit == 0 && self.access.browse == 0 {
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(7., 5.);
            for value in fields {
                if !value.is_empty() && remove_filter(ui, format_name(value)) {
                    value.clear();
                    changed = true;
                }
            }
            if self.picks.limit > 0 {
                let label = if self.picks.limit == 1 {
                    "1 episode".into()
                } else {
                    format!("Up to {} episodes", self.picks.limit)
                };
                if remove_filter(ui, &label) {
                    self.picks.limit = 0;
                }
            }
            if self.access.browse > 0
                && let Some(mode) = availability::MODES.get(self.access.browse)
                && remove_filter(ui, &format!("{mode} · {}", self.access.language))
            {
                self.access.browse = 0;
            }
        });
        ui.add_space(10.);
        changed
    }

    fn filter_fields(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let empty = Vec::new();
        let (genres, tags) = self
            .discover
            .options
            .as_ref()
            .map(|(g, t)| (g, t))
            .unwrap_or((&empty, &empty));
        let year = catalog::calendar().0;
        let years: Vec<_> = (1940..=year + 1).rev().map(|v| v.to_string()).collect();
        let width = ui.available_width();
        let cols = if width >= 1120. {
            8
        } else if width >= 526. {
            4
        } else if width >= 246. {
            2
        } else {
            1
        };
        let step = (width + 10.) / cols as f32;
        let f = &mut self.discover.filters;
        egui::Grid::new(("browse filters", cols))
            .num_columns(cols)
            .min_col_width(0.)
            .spacing(vec2(10., 10.))
            .show(ui, |ui| {
                for (i, label) in [
                    "Genre",
                    "Tag",
                    "Year",
                    "Season",
                    "Format",
                    "Airing status",
                    "Episodes",
                    "Tracks",
                ]
                .into_iter()
                .enumerate()
                {
                    let x = (i % cols) as f32;
                    let w = (step * (x + 1.)).round() - (step * x).round() - 10.;
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        ui.spacing_mut().item_spacing.y = 5.;
                        panels::caption(ui, label);
                        match i {
                            0 => {
                                changed |= choice(
                                    ui,
                                    label,
                                    &mut f.genre,
                                    genres.iter().map(String::as_str),
                                )
                            }
                            1 => {
                                changed |=
                                    choice(ui, label, &mut f.tag, tags.iter().map(String::as_str))
                            }
                            2 => {
                                changed |=
                                    choice(ui, label, &mut f.year, years.iter().map(String::as_str))
                            }
                            3 => changed |= choice(ui, label, &mut f.season, SEASONS),
                            4 => changed |= choice(ui, label, &mut f.format, FORMATS),
                            5 => changed |= choice(ui, label, &mut f.status, STATUSES),
                            6 => panels::dropdown(
                                ui,
                                label,
                                &mut self.picks.limit,
                                &[
                                    (0, "Any"),
                                    (1, "1 episode"),
                                    (6, "Up to 6"),
                                    (12, "Up to 12"),
                                    (13, "Up to 13"),
                                    (24, "Up to 24"),
                                    (26, "Up to 26"),
                                    (50, "Up to 50"),
                                ],
                                w,
                            ),
                            _ => {
                                let mut modes = availability::MODES;
                                modes[0] = "Any";
                                panels::dropdown(
                                    ui,
                                    label,
                                    &mut self.access.browse,
                                    &modes.into_iter().enumerate().collect::<Vec<_>>(),
                                    w,
                                );
                            }
                        }
                    });
                    if (i + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
        if self.access.browse > 0 {
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                ui.set_height(33.);
                ui.add_space((width - 226.).max(0.));
                ui.add_sized(
                    vec2(78., 33.),
                    egui::Label::new(egui::RichText::new("Language").weak().size(12.)),
                )
                .on_hover_text("Track availability comes from episodes checked on this profile.");
                availability::language_picker(ui, &mut self.access.language);
            });
        }
        changed
    }
}

fn remove_filter(ui: &mut Ui, label: &str) -> bool {
    ui.add(
        egui::Button::new(egui::RichText::new(format!("{label}   ×")).size(12.))
            .min_size(vec2(0., 28.)),
    )
    .on_hover_text(format!("Remove {label}"))
    .clicked()
}

pub(super) fn title_details(anime: &Anime) -> String {
    let mut details = Vec::new();
    if !anime.format.is_empty() {
        details.push(format_name(&anime.format).to_owned());
    }
    if anime.year > 0 {
        details.push(anime.year.to_string());
    }
    if !anime.genres.is_empty() {
        details.push(anime.genres[..anime.genres.len().min(2)].join(", "));
    }
    details.join(" · ")
}

pub(super) fn format_name(value: &str) -> &str {
    match value {
        "TV" => "TV series",
        "TV_SHORT" => "Short series",
        "MOVIE" => "Film",
        "ONA" => "Web series",
        "SPECIAL" => "Special",
        "MUSIC" => "Music",
        "WINTER" => "Winter",
        "SPRING" => "Spring",
        "SUMMER" => "Summer",
        "FALL" => "Fall",
        "FINISHED" => "Finished",
        "RELEASING" => "Releasing",
        "NOT_YET_RELEASED" => "Not Yet Released",
        "CANCELLED" => "Cancelled",
        "HIATUS" => "Hiatus",
        "" => "Any",
        v => v,
    }
}
fn choice<'a>(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    options: impl IntoIterator<Item = &'a str>,
) -> bool {
    let items = std::iter::once("")
        .chain(options)
        .map(|v| (v, format_name(v)));
    if let Some(new) = chrome::select(
        ui,
        label,
        format_name(value),
        FontId::proportional(12.),
        33.,
        items,
        value,
    ) && new != *value
    {
        *value = new;
        return true;
    }
    false
}
const SUGGESTION_HEIGHT: f32 = 63.;
const SEASONS: [&str; 4] = ["WINTER", "SPRING", "SUMMER", "FALL"];
const FORMATS: [&str; 6] = ["TV", "TV_SHORT", "MOVIE", "SPECIAL", "OVA", "ONA"];
const STATUSES: [&str; 5] = [
    "RELEASING",
    "FINISHED",
    "NOT_YET_RELEASED",
    "CANCELLED",
    "HIATUS",
];

pub(super) fn parse_query(input: &str) -> (String, catalog::Filters) {
    use std::sync::LazyLock;
    static TERMS: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(
            r#"(?i)\b(genre|tag|year|season|format|status):(?:"([^"]+)"|([^\s]+))"#,
        )
        .unwrap()
    });
    let mut filters = catalog::Filters::default();
    let mut text = String::new();
    let mut offset = 0;
    for term in TERMS.captures_iter(input) {
        let token = term.get(0).unwrap();
        let value = term.get(2).or_else(|| term.get(3)).unwrap().as_str();
        let upper = value.to_ascii_uppercase().replace('-', "_");
        match term[1].to_ascii_lowercase().as_str() {
            "genre" => filters.genre = value.into(),
            "tag" => filters.tag = value.into(),
            "year" if value.len() == 4 && matches!(value.parse::<u16>(), Ok(1900..=2200)) => {
                filters.year = value.into()
            }
            "season" if SEASONS.contains(&upper.as_str()) => filters.season = upper,
            "format" if FORMATS.contains(&upper.as_str()) => filters.format = upper,
            "status" if STATUSES.contains(&upper.as_str()) => filters.status = upper,
            _ => continue,
        }
        text.push_str(&input[offset..token.start()]);
        offset = token.end();
    }
    text.push_str(&input[offset..]);
    (
        text.split_whitespace().collect::<Vec<_>>().join(" "),
        filters,
    )
}
impl catalog::Filters {
    pub(super) fn query(&self, search: &str) -> String {
        let mut query = search.to_owned();
        for (key, value) in [
            ("genre", &self.genre),
            ("tag", &self.tag),
            ("year", &self.year),
            ("season", &self.season),
            ("format", &self.format),
            ("status", &self.status),
        ] {
            if value.is_empty() {
                continue;
            }
            if !query.is_empty() {
                query.push(' ');
            }
            query.push_str(key);
            query.push(':');
            if value.contains(char::is_whitespace) {
                query.push('"');
                query.push_str(value);
                query.push('"');
            } else {
                query.push_str(value);
            }
        }
        query
    }
}

fn page_numbers(page: u32, last: u32) -> Vec<u32> {
    let mut numbers = vec![1];
    for n in page.saturating_sub(2).max(2)..=(page + 2).min(last) {
        numbers.push(n);
    }
    if numbers.last() != Some(&last) && last > 1 {
        numbers.push(last);
    }
    numbers
}

impl App {
    pub(super) fn catalog_page(&mut self, ui: &mut Ui) {
        self.episode_hits(ui);
        if self.loading || (self.results.is_empty() && self.discover.episodes_pending) {
            ui.horizontal(|ui| {
                ui.label(dialogs::loading_marker(ui.ctx()));
                ui.weak("Loading…");
            });
            return;
        }
        if self.discover.failed {
            ui.weak("The catalog could not load. Use Refresh to try again.");
            return;
        }
        if self.results.is_empty() {
            if !self.discover.episodes.is_empty() {
                return;
            }
            library_tools::empty(
                ui,
                "Search",
                "No titles found",
                "Try another title or change the filters.",
            );
        } else if self.access.browse == 0 && self.picks.limit == 0 {
            self.cards(ui, &Arc::clone(&self.results), "", true);
        } else {
            let matches = |a: &Anime| {
                self.picks.matches(a)
                    && (self.access.browse == 0
                        || self.lib.availability.matches(
                            a,
                            self.access.browse,
                            &self.access.language,
                        ))
            };
            let mut rows = self
                .results
                .iter()
                .filter(|a| matches(a))
                .cloned()
                .collect::<Vec<_>>();
            if self.pageno == 1
                && self.access.browse != 0
                && self.access.browse != 3
                && self.search.is_empty()
                && self.discover.filters == catalog::Filters::default()
                && !self.lib.private
            {
                for entry in self.lib.entries.values() {
                    let a = &entry.anime;
                    if matches(a)
                        && !a.adult
                        && (self.lib.show_adult || !a.genres.iter().any(|g| g == "Ecchi"))
                        && !rows.iter().any(|r| r.id == a.id)
                    {
                        rows.push(a.clone())
                    }
                }
            }
            if rows.is_empty() {
                library_tools::empty(
                    ui,
                    "Search",
                    "No matches on this page",
                    if self.discover.more || self.pageno > 1 {
                        "Try another page or change the filters."
                    } else {
                        "Try changing the filters."
                    },
                );
            } else {
                self.cards(ui, &rows, "", true);
            }
        }
        let page = self.pageno;
        if page == 1 && !self.discover.more && self.discover.last <= 1 {
            return;
        }
        let numbers = page_numbers(page, self.discover.last);
        let mut buttons = vec![(
            "Previous".to_owned(),
            page.saturating_sub(1).max(1),
            page > 1,
            77.,
        )];
        let mut prev = 0;
        for n in numbers {
            if n > prev + 1 {
                buttons.push(("…".to_owned(), 0, false, 10.));
            }
            buttons.push((n.to_string(), n, true, if n < 100 { 36. } else { 48. }));
            prev = n;
        }
        buttons.push(("Next".to_owned(), page + 1, self.discover.more, 56.));
        let total = buttons.iter().map(|b| b.3).sum::<f32>() + 7. * (buttons.len() - 1) as f32;
        let left = ((ui.available_width() - total) * 0.5).max(0.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            ui.add_space(left);
            for (text, n, enabled, width) in buttons {
                if n == 0 {
                    let (r, _) = ui.allocate_exact_size(vec2(width, 36.), Sense::hover());
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        text,
                        FontId::proportional(12.),
                        ui.visuals().weak_text_color(),
                    );
                    continue;
                }
                let mut label = egui::RichText::new(text).size(12.5);
                if enabled && n == page {
                    label = label.color(if self.lib.light {
                        Color32::WHITE
                    } else {
                        Color32::from_rgb(36, 32, 46)
                    });
                }
                let mut button = egui::Button::new(label).min_size(vec2(width, 36.));
                if enabled && n == page {
                    button = button
                        .fill(ui.visuals().hyperlink_color)
                        .stroke(egui::Stroke::NONE);
                }
                if ui.add_enabled(enabled, button).clicked() && n != page {
                    self.pageno = n;
                    self.load_catalog(ui.ctx());
                }
            }
        });
        if self.pageno != page {
            ui.scroll_to_rect(
                egui::Rect::from_min_size(ui.min_rect().min, vec2(1., 1.)),
                Some(egui::Align::TOP),
            );
        }
        ui.add_space(10.);
    }
}
