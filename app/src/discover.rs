use super::*;
use egui::{Align2, FontId, Rect, Sense, pos2, vec2};

#[derive(Default)]
pub(super) struct Discover {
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
}

impl App {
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
    fn choose_search(&mut self, ctx: &Context, anime: Option<Anime>, recent: Option<usize>) {
        if let Some(a) = &anime {
            self.query.clone_from(&a.title);
        } else if let Some(text) = recent.and_then(|i| self.lib.recent_searches.get(i)) {
            self.query.clone_from(text);
        }
        self.query = self.query.trim().to_owned();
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
                    for (i, text) in self.lib.recent_searches.iter().enumerate() {
                        let (r, row) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::click());
                        if row.hovered() || self.discover.active == Some(i) {
                            ui.painter()
                                .rect_filled(r, 5., ui.visuals().widgets.hovered.bg_fill);
                        }
                        chrome::icon(
                            ui,
                            "Changelog",
                            r.left_center() + vec2(17., 0.),
                            ui.visuals().weak_text_color(),
                        );
                        let title = ui.painter().with_clip_rect(r).text(
                            r.left_center() + vec2(39., 0.),
                            Align2::LEFT_CENTER,
                            text,
                            FontId::proportional(12.5),
                            ui.visuals().text_color(),
                        );
                        if title.right() > r.right() {
                            row.clone().on_hover_text(text);
                        }
                        if row
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            recent = Some(i);
                        }
                    }
                    return;
                }
                let matches = self.discover.matches.take();
                match &matches {
                    Some(Ok(rows)) if rows.is_empty() => {
                        ui.weak("No matches.");
                    }
                    Some(Ok(rows)) => {
                        let gap = ui.spacing().item_spacing.y;
                        let height = ((67.5 + gap) * rows.len() as f32 - gap).min(max_height - 12.);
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
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 67.5), Sense::click());
        if response.hovered() || active {
            ui.painter()
                .rect_filled(r, 4, ui.visuals().widgets.hovered.bg_fill);
        }
        let cover = Rect::from_center_size(pos2(r.left() + 34., r.center().y), vec2(51., 51.));
        self.poster(ui, anime, cover, 1.);
        let painter = ui.painter().with_clip_rect(r);
        let x = cover.right() + 13.;
        painter.text(
            pos2(x, r.center().y - 9.),
            Align2::LEFT_CENTER,
            &anime.title,
            chrome::bold(12.),
            ui.visuals().text_color(),
        );
        let mut details = vec![format_name(&anime.format).to_owned()];
        details.push(if anime.year > 0 {
            anime.year.to_string()
        } else {
            "TBA".into()
        });
        if !anime.genres.is_empty() {
            details.push(
                anime
                    .genres
                    .iter()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        painter.text(
            pos2(x, r.center().y + 10.),
            Align2::LEFT_CENTER,
            details.join(" · "),
            FontId::proportional(11.),
            ui.visuals().weak_text_color(),
        );
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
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
        if !self.discover.options_attempted {
            self.load_filter_options(ui.ctx());
        }
        let mut changed = false;
        let empty = Vec::new();
        let (genres, tags) = self
            .discover
            .options
            .as_ref()
            .map(|(g, t)| (g, t))
            .unwrap_or((&empty, &empty));
        let year = catalog::calendar().0;
        let cols = if ui.available_width() < 325. {
            2
        } else if ui.ctx().content_rect().width() <= 1004. {
            3
        } else {
            6
        };
        let w = (ui.available_width() - 12. * (cols - 1) as f32) / cols as f32;
        ui.add_space(8.);
        let f = &mut self.discover.filters;
        egui::Grid::new("browse filters")
            .num_columns(cols)
            .spacing(vec2(12., 8.))
            .show(ui, |ui| {
                changed |= choice(
                    ui,
                    "Genre",
                    &mut f.genre,
                    genres.iter().map(String::as_str),
                    w,
                );
                changed |= choice(ui, "Tag", &mut f.tag, tags.iter().map(String::as_str), w);
                if cols == 2 {
                    ui.end_row();
                }
                let years: Vec<_> = (1940..=year + 1).rev().map(|v| v.to_string()).collect();
                changed |= choice(ui, "Year", &mut f.year, years.iter().map(String::as_str), w);
                if cols == 3 {
                    ui.end_row();
                }
                changed |= choice(ui, "Season", &mut f.season, SEASONS, w);
                if cols == 2 {
                    ui.end_row();
                }
                changed |= choice(ui, "Format", &mut f.format, FORMATS, w);
                changed |= choice(ui, "Airing status", &mut f.status, STATUSES, w);
                ui.end_row();
            });
        if changed {
            f.this_season = false;
            let (title, _) = parse_query(&self.search);
            self.search = f.query(&title);
            self.query.clone_from(&self.search);
        }
        ui.add_space(19.);
        let searching = !self.search.is_empty();
        let (bar, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), if searching { 34. } else { 32. }),
            Sense::hover(),
        );
        ui.painter().hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            ui.visuals().window_stroke,
        );
        let mut x = bar.left();
        for (label, season, width) in [
            ("Trending", false, 46.),
            ("This season", true, 60.),
            ("Search", false, 35.),
        ] {
            let search = label == "Search";
            if search && !searching {
                break;
            }
            let active = if searching {
                search
            } else {
                f.this_season == season
            };
            let area = Rect::from_min_size(pos2(x, bar.top()), vec2(width, bar.height() - 1.));
            let response = ui.interact(
                area,
                ui.id().with(label),
                if search {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            );
            let fg = ui.visuals().text_color();
            ui.painter().text(
                area.left_top() + vec2(0., 1.),
                Align2::LEFT_TOP,
                label,
                FontId::proportional(12.),
                if active || response.hovered() {
                    fg
                } else {
                    ui.visuals().weak_text_color()
                },
            );
            if active {
                ui.painter().hline(
                    area.x_range(),
                    area.bottom() - 1.,
                    egui::Stroke::new(1.8_f32, fg),
                );
            }
            if !search
                && response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                self.search.clear();
                self.query.clear();
                self.discover.has_title = false;
                *f = catalog::Filters {
                    this_season: season,
                    ..Default::default()
                };
                changed = true;
            }
            x += width + 25.5;
        }
        ui.add_space(14.);
        if !self.search.is_empty() {
            ui.label(
                egui::RichText::new(format!("Results for {}", self.search))
                    .weak()
                    .size(11.)
                    .line_height(Some(17.)),
            );
            ui.add_space(18.);
        }
        if changed {
            self.pageno = 1;
            self.load_catalog(ui.ctx());
        }
    }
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
    w: f32,
) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        ui.set_width(w);
        ui.weak(egui::RichText::new(label).size(11.));
        ui.add_space(7.);
        let items = std::iter::once("")
            .chain(options)
            .map(|v| (v, format_name(v)));
        if let Some(new) = chrome::select(
            ui,
            label,
            format_name(value),
            egui::FontId::proportional(11.),
            37.,
            items,
            value,
        ) && new != *value
        {
            *value = new;
            changed = true;
        }
    });
    changed
}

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
        if self.loading {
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
            ui.add_space(51.);
            ui.label(egui::RichText::new("No titles found").font(chrome::bold(20.)));
            ui.add_space(8.);
            ui.weak("Try another title.");
            ui.add_space(104.);
        } else {
            self.cards(ui, &Arc::clone(&self.results), "", true);
        }
        let page = self.pageno;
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
