use super::*;
use egui::{Align2, FontId, Rect, RichText, Sense, vec2};
impl App {
    pub(super) fn episode_title(&self, id: u64, n: u32) -> Option<&str> {
        if self.hide_episode(id, n) {
            return None;
        }
        self.selected
            .as_ref()
            .filter(|a| a.id == id)
            .and_then(|_| self.episode_data.rows.get(&n))
            .and_then(|row| crate::episodes::valid_title(&row.title))
            .or_else(|| crate::episodes::saved_title(self.lib.entries.get(&id)?, n))
    }

    pub(super) fn request_cached_title(&mut self, ctx: &Context, a: &Anime, resume: bool) {
        if self.lib.private || self.title_jobs >= 2 {
            return;
        }
        let Some(e) = self.lib.entries.get(&a.id) else {
            return;
        };
        let Some(ep) = e.last_played() else { return };
        if self.hide_episode(a.id, ep)
            || crate::episodes::saved_title(e, ep).is_some()
            || self.checked_titles.contains(&(a.id, ep, true))
            || !self.checked_titles.insert((a.id, ep, resume))
        {
            return;
        }
        let (id, mal, adult) = (a.id, a.mal, self.lib.show_adult);
        let root = self.root.clone();
        self.title_jobs += 1;
        self.work(ctx, move || {
            Msg::CachedTitle(
                id,
                ep,
                crate::episodes::cached_title(&root, id, mal, ep, adult).or_else(|| {
                    if !resume || id == 0 {
                        return None;
                    }
                    let mal = if mal == 0 {
                        let (a, rows) =
                            catalog::cached(&root, &format!("media-{id}-{adult}"), 300, || {
                                catalog::details(id, adult)
                            })
                            .ok()?;
                        if crate::episodes::fits_title(&a, &rows)
                            && let Some(title) = crate::episodes::find_title(rows, ep)
                        {
                            return Some(title);
                        }
                        a.mal
                    } else {
                        mal
                    };
                    if mal == 0 {
                        return None;
                    }
                    crate::episodes::find_title(
                        crate::episodes::page(&root, mal, ep.div_ceil(100)).ok()?,
                        ep,
                    )
                }),
            )
        });
    }

    // Resuming from a shelf and auto-advancing can skip the entire detail page.
    // Fetch the episode's own page even if it is outside the visible rows.
    pub(super) fn request_playing_title(&mut self, ctx: &Context) {
        let Some(a) = self.selected.clone() else {
            return;
        };
        if self.hide_episode(a.id, self.ep) || self.episode_title(a.id, self.ep).is_some() {
            return;
        }
        if a.mal == 0 {
            self.request_details(ctx, a.id, None);
        } else {
            self.episode_page(ctx, &a, self.ep.div_ceil(100), true);
        }
    }

    pub(super) fn receive_episodes(&mut self, id: u64, rows: Vec<crate::episodes::Episode>) {
        self.receive_episode_rows(id, rows, true);
    }

    pub(super) fn receive_episode_rows(
        &mut self,
        id: u64,
        rows: Vec<crate::episodes::Episode>,
        season_specific: bool,
    ) {
        if !self.lib.private
            && let Some(entry) = self.lib.entries.get_mut(&id)
        {
            for row in &rows {
                if season_specific
                    && entry.positions.contains_key(&row.number)
                    && let Some(title) = crate::episodes::valid_title(&row.title)
                    && crate::episodes::saved_title(entry, row.number) != Some(title)
                {
                    entry.episode_titles.insert(row.number, title.to_owned());
                    self.dirty = true;
                } else {
                    self.dirty |= crate::episodes::save_title(entry, row.number, &row.title);
                }
            }
        }
        if self.selected.as_ref().is_some_and(|a| a.id == id) {
            if season_specific {
                self.episode_data.merge(rows);
            } else {
                self.episode_data.merge_fallback(rows);
            }
            self.refresh_batch();
            self.refresh_play_plan();
            self.send_video_heading();
            if let Some(start) = self
                .playing
                .as_ref()
                .and_then(|p| p.episode_panel_start)
                .filter(|&start| start > 0)
            {
                self.episode_panel(&self.repaint.clone(), start);
            }
        }
    }
    pub(super) fn request_details(&mut self, ctx: &Context, id: u64, continuing: Option<u64>) {
        self.load_details(ctx, id, continuing, false);
    }
    pub(super) fn load_details(
        &mut self,
        ctx: &Context,
        id: u64,
        continuing: Option<u64>,
        force: bool,
    ) {
        // Every playback request needs a response tagged with its own generation.
        // Episode metadata may already be loaded for a previous queue item.
        if (force || continuing.is_some() || !self.episode_data.requested) && id > 0 {
            self.episode_data.requested = true;
            let adult = self.lib.show_adult;
            let root = self.root.clone();
            let private = self.lib.private;
            self.work(ctx, move || {
                let load = || catalog::details(id, adult);
                Msg::Details(
                    id,
                    continuing,
                    if private {
                        load()
                    } else {
                        catalog::cached(
                            &root,
                            &format!("media-{id}-{adult}"),
                            if force { 0 } else { 300 },
                            load,
                        )
                    },
                )
            });
        }
    }
    pub(super) fn detail(&mut self, ui: &mut Ui, a: Arc<Anime>) {
        self.request_details(ui.ctx(), a.id, None);
        let narrow = ui.ctx().content_rect().width() <= 959. || ui.available_width() < 380.;
        let poster_width = if narrow {
            (ui.available_width() - 140.).clamp(113., 146.)
        } else {
            187.
        };
        let guide_below = ui.available_width() < poster_width + 150.;
        let (rect, back) = ui.allocate_exact_size(vec2(52., 32.), Sense::click());
        let color = if back.hovered() || back.has_focus() {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        chrome::icon(ui, "Previous", rect.left_center() + vec2(9., 3.), color);
        let text = ui.painter().text(
            rect.left_center() + vec2(21., 3.),
            Align2::LEFT_CENTER,
            "Back",
            FontId::proportional(11.),
            color,
        );
        if back.hovered() || back.has_focus() {
            ui.painter().hline(
                text.x_range(),
                text.bottom(),
                egui::Stroke::new(1_f32, color),
            );
        }
        if back
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            if !self.visit(ui.ctx(), false) {
                self.selected = None;
                self.cancel_source();
            }
            return;
        }
        ui.add_space(26.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = if narrow { 21. } else { 29. };
            ui.vertical(|ui| {
                ui.set_width(poster_width);
                let cover = self.cover(ui, &a, vec2(poster_width, (poster_width * 1.5).round()));
                self.card_menu(&cover, &a, "");
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    let trailer = !a.trailer.is_empty()
                        && a.trailer
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
                    let settings = !self.lib.private && a.id != 0;
                    let count = 2.
                        + f32::from(!self.lib.private)
                        + f32::from(settings)
                        + f32::from(trailer);
                    let gap = ((poster_width - 33. * count) / (count - 1.))
                        .floor()
                        .clamp(4., 7.);
                    let side = ((poster_width + gap) / count - gap).floor().clamp(25., 33.);
                    ui.spacing_mut().item_spacing.x = gap;
                    let button =
                        |ui: &mut Ui, key, label| chrome::square_sized(ui, key, label, true, side);
                    let entry = self.lib.entries.get(&a.id);
                    let favorite = entry.is_some_and(|e| e.favorite);
                    let saved = entry.is_some_and(|e| e.status == "PLANNING");
                    let save = button(ui, if saved { "Saved" } else { "Bookmark" }, "Save");
                    self.card_menu(&save, &a, "");
                    if save.clicked() {
                        self.save_to_list(&a);
                    }

                    let heart = button(
                        ui,
                        if favorite { "Favorite" } else { "Heart" },
                        if favorite {
                            "Remove from favorites"
                        } else {
                            "Add to favorites"
                        },
                    );
                    self.card_menu(&heart, &a, "");
                    if heart.clicked() {
                        self.lib.entry(&a).favorite = !favorite;
                        self.accounts
                            .favorite_changed(a.id, !favorite, self.lib.private);
                        self.dirty = true;
                    }
                    if !self.lib.private && button(ui, "Note", "Personal note").clicked() {
                        self.open_note(&a, 0);
                    }
                    if settings && button(ui, "Settings", "Anime settings").clicked() {
                        self.open_anime_settings(&a);
                    }
                    if trailer {
                        let trailer = button(ui, "Player", "View trailer");
                        self.card_menu(&trailer, &a, "");
                        if trailer.clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                                "https://www.youtube.com/watch?v={}",
                                a.trailer
                            )));
                        }
                    }
                });
            });
            ui.vertical(|ui| {
                ui.set_width(ui.available_width().min(750.));
                ui.label(
                    RichText::new(format!(
                        "{} / {}",
                        if a.format.is_empty() {
                            "Anime"
                        } else {
                            discover::format_name(&a.format)
                        },
                        if a.year > 0 {
                            a.year.to_string()
                        } else {
                            "TBA".to_owned()
                        }
                    ))
                    .font(chrome::bold(10.5))
                    .extra_letter_spacing(1.45)
                    .weak(),
                );
                ui.add_space(5.);
                ui.label(
                    RichText::new(&a.title)
                        .font(chrome::bold(if narrow { 25.5 } else { 31. }))
                        .extra_letter_spacing(-0.7),
                );
                ui.add_space(12.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.;
                    let count =
                        if a.total_known || a.airing_status == "FINISHED" && a.row_count() > 0 {
                            format!("{} episodes", a.row_count().min(a.episodes.max(1)))
                        } else if a.episodes > 0 {
                            format!("{} episodes aired", a.episodes)
                        } else {
                            "Episode count not announced".into()
                        };
                    ui.label(RichText::new(count).size(11.));
                    if !a.airing_status.is_empty() {
                        ui.label(
                            RichText::new(discover::format_name(&a.airing_status).to_lowercase())
                                .size(11.),
                        );
                    }
                    if a.score > 0 {
                        ui.label(RichText::new(format!("{}% score", a.score)).size(11.));
                    }
                });
                ui.add_space(18.);
                let hide_synopsis = self.lib.spoiler_protection
                    && !a.description.is_empty()
                    && !self.lib.entries.get(&a.id).is_some_and(|e| {
                        e.status == "COMPLETED" || e.completed.is_some() || !e.history.is_empty()
                    });
                let text = clean_synopsis(if hide_synopsis && !self.description_open {
                    ""
                } else if a.description.is_empty() {
                    "No synopsis available."
                } else {
                    &a.description
                });
                let mut job = egui::text::LayoutJob::default();
                let fmt = egui::TextFormat {
                    font_id: FontId::proportional(12.),
                    line_height: Some(21.),
                    color: ui.visuals().text_color(),
                    ..Default::default()
                };
                job.append(&text, 0., fmt);
                job.wrap.max_width = ui.available_width();
                if !self.description_open {
                    job.wrap.max_rows = 6;
                }
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let truncated = galley.elided;
                if !text.is_empty() {
                    ui.label(galley);
                }
                let show_toggle = hide_synopsis || truncated || self.description_open;
                let inline_order = show_toggle && !guide_below && ui.available_width() >= 225.;
                if show_toggle {
                    ui.add_space(6.);
                    let (collapsed, expanded) = if hide_synopsis {
                        ("Show synopsis", "Hide synopsis")
                    } else {
                        ("Show more", "Show less")
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 15.;
                        if chrome::disclosure(ui, collapsed, expanded, self.description_open) {
                            self.description_open = !self.description_open;
                        }
                        if inline_order {
                            self.order_link(ui, &a);
                        }
                    });
                }
                ui.add_space(14.);
                ui.label(RichText::new(a.genres.join(" / ")).weak().size(10.));
                if !guide_below && !inline_order {
                    self.order_link(ui, &a);
                }
            });
        });

        if guide_below {
            self.order_link(ui, &a);
        }
        ui.add_space(if narrow { 50. } else { 39. });
        let edition = edits::name(a.id);
        let tv_arcs = edition.is_some() && !self.edition.shown && a.row_count() > 0;
        if tv_arcs
            && let Some((first, last)) = self.tv_arc_bounds(&a)
            && self
                .episode_data
                .scroll_to
                .is_some_and(|n| !(first..=last).contains(&n))
        {
            // An explicit jump from an edited episode takes priority.
            self.watch_order.arc = None;
        }
        let batch = self.offers_batch(&a);
        let width = ui.available_width();
        let show_filter = !self.edition.shown
            && !a.original
            && (self.episode_data.labels.has_filler()
                || self.episode_data.rows.values().any(|row| row.filler));
        // Keep the edition tabs in the same place when switching versions.
        // Move downloads up first so the arc, sort and filler controls stay together.
        let separate_batch = batch && width < if edition.is_some() { 615. } else { 510. };
        let stack_controls =
            separate_batch || (edition.is_some() && width < 930.) || (show_filter && width < 355.);
        let compact_selector = edition.is_some() && width < 490.;
        let split_filters = show_filter && tv_arcs && width < 355.;
        if a.row_count() == 0 && edition.is_none() {
            ui.weak(if a.format.is_empty() {
                "Loading series…"
            } else {
                "No episodes here yet"
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding = vec2(14., 8.);
                ui.spacing_mut().item_spacing = vec2(7., 11.);
                ui.add_sized(
                    vec2(if a.format == "MOVIE" { 42. } else { 80. }, 36.),
                    egui::Label::new(
                        RichText::new(if a.format == "MOVIE" {
                            "Film"
                        } else {
                            "Episodes"
                        })
                        .font(chrome::bold(21.))
                        .extra_letter_spacing(-0.5),
                    )
                    .extend(),
                );
                if !compact_selector && let Some(name) = edition {
                    ui.add_space(12.);
                    self.edition_selector(ui, &a, name);
                }
                if stack_controls {
                    if separate_batch {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.batch_button(ui, &a);
                        });
                    }
                    ui.end_row();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if episode_toggle(ui, self.episodes_open) {
                        self.episodes_open = !self.episodes_open;
                    }
                    if show_filter && !split_filters {
                        self.filler_filter(ui);
                    }
                    if ui
                        .add(
                            egui::Button::new(if self.descending {
                                "Descending"
                            } else {
                                "Ascending"
                            })
                            .min_size(vec2(89., 36.)),
                        )
                        .clicked()
                    {
                        self.descending = !self.descending;
                        self.episode_data.scroll_to = None;
                    }
                    if self.edition.shown {
                        self.arc_selector(ui, a.id, if separate_batch { 0. } else { 137. });
                    } else if tv_arcs {
                        self.tv_arc_selector(
                            ui,
                            &a,
                            if batch && !separate_batch { 157. } else { 0. },
                        );
                    }
                    if batch && !separate_batch {
                        self.batch_button(ui, &a);
                    }
                });
            });
            if compact_selector {
                ui.add_space(5.);
                ui.horizontal_wrapped(|ui| {
                    if let Some(name) = edition {
                        self.edition_selector(ui, &a, name);
                    }
                    if split_filters {
                        if ui.available_width() < 100. {
                            ui.end_row();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.filler_filter(ui);
                        });
                    }
                });
            }
            ui.add_space(12.);
            ui.painter().hline(
                ui.available_rect_before_wrap().x_range(),
                ui.cursor().top(),
                egui::Stroke::new(2_f32, ui.visuals().window_stroke.color),
            );
            let open = chrome::transition(
                ui.ctx(),
                ui.id().with(("episodes", a.id)),
                self.episodes_open,
                0.24,
            );
            if open > 0. && edition.is_some() && self.edition.shown {
                self.edition_rows(ui, &a, open);
            } else if open > 0. {
                if self.episode_data.labels.needs_mapping
                    && !a.original
                    && !self.lib.episode_offsets.contains_key(&a.id)
                    && chrome::quiet_button(ui, "Set episode numbering for filler labels", false)
                {
                    self.watch = watch::Action::Mapping {
                        id: a.id,
                        offset: self.episode_data.offset.to_string(),
                    };
                    self.open_dialog(Dialog::Watch);
                }
                self.episode_rows(ui, &a, open);
            }
        }
        for (direct, heading) in [(true, "Related Titles"), (false, "Other titles")] {
            let mut edges: Vec<_> = a
                .related
                .iter()
                .filter(|(kind, other)| {
                    other.format != "MUSIC"
                        && (self.lib.show_adult || !other.adult)
                        && matches!(kind.as_str(), "PREQUEL" | "SEQUEL") == direct
                })
                .collect();
            if edges.is_empty() {
                continue;
            }
            edges.sort_by_key(|(kind, _)| kind == "SEQUEL");
            ui.add_space(36.);
            ui.label(
                RichText::new(heading)
                    .font(chrome::bold(21.))
                    .extra_letter_spacing(-0.5),
            );
            ui.add_space(12.);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(11., 11.);
                for (kind, other) in edges {
                    let cover = !other.cover.is_empty()
                        && !self.failed.contains(&other.id)
                        && (kind == "PREQUEL" || self.order_art_visible(other.id));
                    let inset = if cover { 55. } else { 0. };
                    let width = ui.max_rect().width().min(256.);
                    let text_width = (width - inset - 34.).max(1.);
                    let caption = format!(
                        "{} · {}",
                        kind.replace('_', " "),
                        discover::format_name(&other.format)
                    );
                    let mut job = egui::text::LayoutJob::simple(
                        caption,
                        FontId::proportional(8.5),
                        ui.visuals().weak_text_color(),
                        text_width,
                    );
                    job.sections[0].format.extra_letter_spacing = 0.55;
                    let label = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    let title = ui.painter().layout(
                        other.title.clone(),
                        FontId::proportional(13.),
                        ui.visuals().text_color(),
                        text_width,
                    );
                    let text_height = label.size().y + 7. + title.size().y;
                    let height = text_height.max(if cover { 64. } else { 0. }) + 27.;
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    self.card_menu(&resp, other, "");
                    let fill = if resp.hovered() || resp.has_focus() {
                        ui.visuals().widgets.hovered.bg_fill
                    } else {
                        ui.visuals().window_fill
                    };
                    ui.painter().rect(
                        rect,
                        4,
                        fill,
                        ui.visuals().window_stroke,
                        egui::StrokeKind::Inside,
                    );
                    if cover {
                        self.poster(
                            ui,
                            other,
                            Rect::from_min_size(
                                rect.left_center() + vec2(17., -32.),
                                vec2(44., 64.),
                            ),
                            1.,
                        );
                    }
                    let origin = rect.left_center() + vec2(17. + inset, -text_height * 0.5);
                    let text_top = origin + vec2(0., label.size().y + 7.);
                    ui.painter()
                        .galley(origin, label, ui.visuals().weak_text_color());
                    ui.painter()
                        .galley(text_top, title, ui.visuals().text_color());
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.select(other.clone());
                    }
                }
            });
        }
    }

    pub(super) fn episode_page(&mut self, ctx: &Context, a: &Anime, page: u32, compact: bool) {
        let id = a.id;
        let mal = a.mal;
        if mal == 0
            || self.episode_data.pages.contains(&(mal, page, false))
            || !self.episode_data.pages.insert((mal, page, compact))
        {
            return;
        }
        let root = self.root.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.work(ctx, move || {
            // Display a cached page while the providers check for new episodes.
            for suffix in ["", "-images"] {
                let path = root
                    .join("episodes")
                    .join(format!("{mal}-{page}{suffix}.json"));
                if let Ok(bytes) = std::fs::read(path)
                    && let Ok(rows) = serde_json::from_slice(&bytes)
                {
                    let _ = tx.send(Msg::Episodes(id, rows));
                    repaint.request_repaint();
                }
            }
            let rows = crate::episodes::page(&root, mal, page).unwrap_or_default();
            let missing = rows.is_empty() || rows.iter().any(|e| e.thumbnail.is_empty());
            let _ = tx.send(Msg::Episodes(id, rows));
            repaint.request_repaint();
            let images = if missing && !compact {
                crate::episodes::thumbnails(&root, mal, page).unwrap_or_default()
            } else {
                vec![]
            };
            Msg::Episodes(id, images)
        });
    }
    pub(super) fn episode_size(&self, ui: &Ui) -> (f32, egui::Vec2) {
        if self.lib.compact {
            (48.75, egui::Vec2::ZERO)
        } else if ui.ctx().content_rect().width() <= 548. {
            (68., vec2(73., 41.))
        } else {
            (73., vec2(102., 57.))
        }
    }

    pub(super) fn episode_preview(
        &mut self,
        ui: &Ui,
        rect: Rect,
        id: u64,
        url: &str,
        watched: bool,
    ) -> bool {
        let blur = (self.lib.blur_unwatched || self.lib.spoiler_protection) && !watched;
        let key = if blur { id | (1u64 << 62) } else { id };
        if !self.covers.contains_key(&key) {
            chrome::icon(ui, "Player", rect.center(), ui.visuals().weak_text_color());
        }
        if self.failed.contains(&key) {
            return false;
        }
        self.picture_zoom(ui, key, url, rect, 4, if blur { 1.2 } else { 1. });
        true
    }

    pub(super) fn tv_preview(&mut self, ui: &Ui, rect: Rect, a: &Anime, n: u32, watched: bool) {
        let id = (1u64 << 63) | ((a.id & 0x3fff_ffff) << 32) | n as u64;
        let url = self
            .episode_data
            .rows
            .get(&n)
            .map(|row| row.thumbnail.clone())
            .unwrap_or_default();
        self.episode_preview(ui, rect, id, &url, watched);
    }

    fn filler_filter(&mut self, ui: &mut Ui) {
        if ui
            .add(
                egui::Button::new(if self.hide_filler {
                    "Show filler"
                } else {
                    "Hide filler"
                })
                .min_size(vec2(84., 36.)),
            )
            .clicked()
        {
            self.hide_filler = !self.hide_filler;
        }
    }

    pub(super) fn episode_badge(
        ui: &Ui,
        painter: &egui::Painter,
        text: &str,
        right: &mut f32,
        y: f32,
    ) -> Rect {
        let color = if text == "Watched" {
            ui.visuals().hyperlink_color
        } else {
            ui.visuals().weak_text_color()
        };
        let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(9.), color);
        let width = galley.size().x + 18.;
        let pill = Rect::from_center_size(egui::pos2(*right - width / 2., y), vec2(width, 21.));
        painter.rect_stroke(
            pill,
            2,
            ui.visuals().window_stroke,
            egui::StrokeKind::Inside,
        );
        painter.galley(pill.center() - galley.size() / 2., galley, color);
        *right -= width + 7.;
        pill
    }

    /// Paint the same number column on TV and edited rows. Return the start of the title.
    pub(super) fn episode_number(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        pos: egui::Pos2,
        number: usize,
    ) -> egui::Pos2 {
        painter.text(
            pos,
            Align2::LEFT_CENTER,
            format!("{number:02}"),
            FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        );
        let width = if self.lib.compact {
            60.
        } else if ui.ctx().content_rect().width() <= 548. {
            33.
        } else {
            44.
        };
        pos + vec2(width, 0.)
    }

    fn episode_rows(&mut self, ui: &mut Ui, a: &Anime, open: f32) {
        let popup_open = egui::Popup::is_any_open(ui.ctx());
        let arc = self.tv_arc_bounds(a);
        let (start, last) = arc.unwrap_or((1, a.row_count().min(100_000)));
        let count = last + 1 - start;
        let limit = if self.show_all_episodes || arc.is_some() {
            count
        } else {
            count.min(50)
        };
        let offset = self.lib.episode_offsets.get(&a.id).copied();
        let compact = self.lib.compact;
        let small_preview = !compact && ui.ctx().content_rect().width() <= 548.;
        let (height, size) = self.episode_size(ui);
        // A long series needs only the rows in the viewport. The filler filter
        // is the one case where display indices don't map directly to episodes.
        let descending = self.descending;
        let number = |i: u32| if descending { last - i } else { start + i };
        let filtered = self.hide_filler.then(|| {
            (0..limit)
                .map(number)
                .filter(|&n| self.episode_data.badge(n, offset, a.original) != "Filler")
                .collect::<Vec<_>>()
        });
        let row_count = filtered.as_ref().map_or(limit as usize, Vec::len);
        if row_count == 0 && arc.is_some() && open >= 1. {
            ui.add_space(14.);
            ui.weak("All episodes in this arc are hidden by the filler filter.");
        }
        let width = ui.available_width();
        let (panel, _) = ui.allocate_exact_size(
            vec2(width, row_count as f32 * height * open),
            Sense::hover(),
        );
        let row = |i: usize| {
            Rect::from_min_size(panel.min + vec2(0., i as f32 * height), vec2(width, height))
        };
        if let Some(n) = self.episode_data.scroll_to
            && (n <= last || self.watch_order.target != Some(n))
        {
            self.episode_data.scroll_to = None;
            let index = match &filtered {
                Some(rows) => rows.iter().position(|&k| k == n),
                None if (start..=last).contains(&n) => {
                    let i = if descending { last - n } else { n - start };
                    (i < limit).then_some(i as usize)
                }
                None => None,
            };
            if let Some(i) = index {
                let target = row(i);
                if !ui.clip_rect().contains_rect(target) {
                    ui.scroll_to_rect(target, Some(egui::Align::Center));
                }
            }
        }
        let clip = panel.intersect(ui.clip_rect());
        let first = ((clip.top() - panel.top()) / height).floor() as usize;
        let end = ((clip.bottom() - panel.top()) / height).ceil() as usize;
        let now = now();
        for i in first..end.min(row_count) {
            let n = filtered
                .as_ref()
                .map_or_else(|| number(i as u32), |rows| rows[i]);
            self.episode_page(ui.ctx(), a, n.div_ceil(100), compact);
            let r = row(i);
            let future = a.upcoming(n, now);
            let enabled = !future && self.episodes_open;
            let resp = ui.interact(
                r.intersect(panel),
                ui.id().with(("ep", a.id, n)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let p = ui.painter().with_clip_rect(clip);
            let fg = ui.visuals().text_color();
            let weak = ui.visuals().weak_text_color();
            let targeted = self.watch_order.target == Some(n) && self.ep == n;
            if enabled && (resp.hovered() || resp.has_focus()) {
                p.rect_filled(r, 0, ui.visuals().widgets.hovered.bg_fill);
            } else if targeted {
                p.rect_filled(r, 0, ui.visuals().window_fill);
            }
            if targeted {
                let bar = Rect::from_min_max(
                    r.left_top() + egui::vec2(0., 5.),
                    r.left_bottom() + egui::vec2(3., -5.),
                );
                p.rect_filled(bar, 1., ui.visuals().hyperlink_color);
            }
            p.hline(r.x_range(), r.bottom(), ui.visuals().window_stroke);
            let entry = self.lib.entries.get(&a.id);
            let watched = entry.is_some_and(|e| e.is_watched(n));
            let progress = entry
                .and_then(|e| {
                    Some((
                        e.positions.get(&n).copied().unwrap_or(0.),
                        *e.durations.get(&n)?,
                    ))
                })
                .filter(|(_, total)| *total > 0.);
            let mut x = r.left() + if compact { 13. } else { 7. };
            let y = r.center().y;
            let title = if self.lib.episode_names {
                self.episode_title(a.id, n)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Episode {n}"))
            } else {
                String::new()
            };
            if !compact {
                let rect = Rect::from_min_size(egui::pos2(x, y - (size.y * 0.5).floor()), size);
                p.rect_filled(rect, 4, ui.visuals().window_fill);
                if open >= 1. || panel.contains_rect(rect) {
                    self.tv_preview(ui, rect, a, n, watched);
                }
                x += size.x + 11.;
            }
            x = self.episode_number(ui, &p, egui::pos2(x, y), n as usize).x;
            let mut badge = if future {
                "Upcoming"
            } else {
                self.episode_data.badge(n, offset, a.original)
            }
            .to_string();
            if future
                && a.next_episode == n
                && let Some(date) = crate::episodes::air_date(a.next_airing)
            {
                badge.push_str(&format!(" · {date}"));
            }
            let has_note = !self.lib.private
                && !self.lib.notes.is_empty()
                && self.lib.notes.contains_key(&format!("{}:{n}", a.id));
            let stacked = small_preview && (!badge.is_empty() || watched || has_note);
            let mut right = r.right() - 8.;
            for text in [
                badge.as_str(),
                if watched { "Watched" } else { "" },
                if has_note { "Note" } else { "" },
            ] {
                if text.is_empty() {
                    continue;
                }
                let pill = Self::episode_badge(
                    ui,
                    &p,
                    text,
                    &mut right,
                    if stacked { r.bottom() - 15. } else { y },
                );
                if enabled && resp.hovered() && ui.rect_contains_pointer(pill) {
                    let hint = match text {
                        "Filler" => {
                            "Not canon. This episode is not adapted from the original story."
                        }
                        "Mixed" => "Contains both canon story and filler material.",
                        "Note" => "Right-click this episode to edit the note.",
                        _ => "",
                    };
                    if !hint.is_empty() {
                        resp.clone().on_hover_text(hint);
                    }
                }
            }
            resp.widget_info(|| {
                let text = if title.is_empty() {
                    format!("Episode {n}")
                } else {
                    format!("Episode {n}: {title}")
                };
                egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text)
            });
            let y = if stacked {
                right = r.right() - 8.;
                y - 12.
            } else {
                y
            };
            let mut job = egui::text::LayoutJob::simple(
                title,
                FontId::proportional(12.),
                fg,
                (right - x).max(1.),
            );
            job.wrap.max_rows = 1;
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            p.galley(
                egui::pos2(
                    x,
                    y - galley.size().y / 2. - if progress.is_some() { 8. } else { 0. },
                ),
                galley,
                fg,
            );
            if let Some((pos, total)) = progress {
                p.text(
                    egui::pos2(x, y + 10.),
                    Align2::LEFT_CENTER,
                    format!("{} / {}", stamp(pos), stamp(total)),
                    FontId::proportional(10.),
                    weak,
                );
            }
            if !enabled {
                if future {
                    p.rect_filled(r, 0, ui.visuals().panel_fill.gamma_multiply(0.4));
                }
                continue;
            }
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);

            if !popup_open && resp.clicked() {
                self.ep = n;
                self.set_query();
                self.play_episode(ui.ctx());
            }
            self.episode_menu(&resp, a, n);
        }
        if limit < count && open >= 1. {
            ui.add_space(18.);
            if ui
                .add(egui::Button::new("Load more").min_size(vec2(90., 36.)))
                .clicked()
            {
                self.show_all_episodes = true;
            }
        }
    }
    pub(super) fn source_picker(&mut self, ui: &mut Ui, dialog: Dialog) {
        use dialogs::SourceView;
        ui.spacing_mut().item_spacing.y = 0.;
        if let Some(edit) = self.edition.pending
            && let Some(id) = self.selected.as_ref().map(|a| a.id)
            && let Some(name) = edits::name(id)
        {
            source_heading(ui, name);
            let label = edit.label(self.edit_titles(id, edit));
            if matches!(dialog, Dialog::Finding | Dialog::Resuming) {
                source_loading(ui, &format!("Opening {label}…"), false);
                return;
            }
            source_message(ui, &label);
            if dialog == Dialog::SourceError {
                source_message(ui, &self.notice);
            }
            let current = self.current_edit_source();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                for i in edit
                    .release
                    .iter()
                    .map(|_| edition::RELEASE)
                    .chain(0..edit.sources.len())
                {
                    let label = edition::source_name(id, i);
                    let label = if current == Some(i) {
                        format!("{label} · Playing")
                    } else {
                        label.to_owned()
                    };
                    if source_button(ui, &label) {
                        if current == Some(i) {
                            self.return_to_source();
                        } else {
                            self.try_edit_source(ui.ctx(), Some(i));
                        }
                    }
                }
            });
            if dialog == Dialog::SourceError && id == edits::ONE_PIECE {
                ui.add_space(11.);
                ui.hyperlink_to(
                    "Open the One Pace release page",
                    "https://onepace.net/en/watch",
                );
            }
            return;
        }
        let name = self.selected.as_ref().map_or("", |a| &a.title);
        match dialog {
            Dialog::Continuing => {
                source_heading(ui, "Continue watching");
                source_loading(ui, "Loading episode details…", true);
            }
            Dialog::Finding => {
                source_heading(ui, name);
                let message = if self.recovery.failed.is_empty() {
                    format!("Finding a source for episode {}…", self.ep)
                } else {
                    format!(
                        "Stream interrupted. Finding another source for episode {}…",
                        self.ep
                    )
                };
                source_loading(ui, &message, false);
            }
            Dialog::Resuming => {
                if self.from_shelf {
                    source_heading(ui, name);
                } else {
                    source_heading(ui, &format!("Resuming {name}"));
                }
                let episode = self
                    .selected
                    .as_ref()
                    .and_then(|a| self.episode_title(a.id, self.ep))
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("episode {}", self.ep));
                source_loading(ui, &format!("Opening {episode}…"), true);
            }
            Dialog::SourceError => {
                source_heading(ui, "Could not load this episode");
                source_message(ui, &self.notice);
                if self.together.connected() && !self.together.can_advance() {
                    source_message(ui, "Ask the host to choose another source.");
                    return;
                }
                source_message(
                    ui,
                    "Automatic source loading failed. Pick a source manually to continue.",
                );
                ui.horizontal_wrapped(|ui| {
                    if source_button(ui, "Choose a source manually") {
                        if self.results_rel.is_empty() {
                            self.sources(ui.ctx());
                        } else {
                            self.show_releases();
                        }
                    }
                    if !self.together.connected() && source_button(ui, "Try again") {
                        self.set_query();
                        self.search_sources(ui.ctx(), Dialog::Finding);
                    }
                });
            }
            Dialog::Sources => match &self.source_view {
                SourceView::Inspecting(title) | SourceView::Failed(Some(title)) => {
                    let failed = matches!(self.source_view, SourceView::Failed(_));
                    let heading = if failed {
                        "Could not open this source"
                    } else if self.files.is_empty() {
                        "Opening source"
                    } else {
                        "Choose episode file"
                    };
                    source_heading(ui, heading);
                    source_message(ui, title);
                    if failed {
                        source_message(ui, &self.notice);
                        ui.horizontal_wrapped(|ui| {
                            if source_button(ui, "Choose another source") {
                                self.show_releases();
                            }
                            if self.source_switch.is_some() && source_button(ui, "Return to video")
                            {
                                self.return_to_source();
                            }
                        });
                    } else if self.files.is_empty() {
                        source_loading(ui, "Connecting…", true);
                    } else {
                        self.file_selector(ui);
                    }
                }
                view => {
                    ui.label(
                        RichText::new(name)
                            .font(chrome::bold(22.))
                            .extra_letter_spacing(-0.5)
                            .line_height(Some(27.)),
                    );
                    if let Some(a) = &self.selected
                        && a.format != "MOVIE"
                    {
                        let mut episode = format!("Episode {}", self.ep);
                        if self.lib.episode_names
                            && let Some(title) = self.episode_title(a.id, self.ep)
                        {
                            episode.push_str(" · ");
                            episode.push_str(title);
                        }
                        ui.add_space(4.);
                        ui.add(
                            egui::Label::new(RichText::new(episode).size(12.).weak()).truncate(),
                        );
                    }
                    ui.add_space(16.);
                    if self.source_switch.as_ref().is_some_and(|s| s.wrong) {
                        source_message(ui, "Source excluded for this episode.");
                    }
                    match view {
                        SourceView::Searching => source_loading(ui, "Finding sources…", true),
                        SourceView::Failed(_) => {
                            source_message(ui, &self.notice);
                            if source_button(ui, "Try again") {
                                self.sources(ui.ctx());
                            }
                        }
                        _ => self.release_list(ui),
                    }
                }
            },
            _ => {}
        }
    }

    // Keep the search results while abandoning a failed worker. A late response
    // to the old request cannot start playback after the user goes back.
    pub(super) fn show_releases(&mut self) {
        let mut rows = std::mem::take(&mut self.results_rel);
        let matched = self.matched_releases;
        // Keep the requested groups first within exact matches. Other results
        // must stay in their own section even when a preferred group is found.
        let policy = self
            .lib
            .source_policy(self.selected.as_ref().map_or(0, |a| a.id), self.ep);
        rows[..matched]
            .sort_by_cached_key(|r| (policy.rank(r), std::cmp::Reverse((r.quality(), r.seeds))));
        self.cancel_source();
        self.notice.clear();
        self.results_rel = rows;
        self.matched_releases = matched;
        self.source_view = dialogs::SourceView::Releases;
        self.dialog = Some(Dialog::Sources);
    }

    fn file_selector(&mut self, ui: &mut Ui) {
        ui.add_space(9.);
        ui.label(
            RichText::new(format!("File for episode {}", self.ep))
                .font(chrome::bold(11.))
                .line_height(Some(17.)),
        );
        ui.add_space(7.);
        let current = self
            .files
            .iter()
            .find(|(i, _)| Some(*i) == self.file_choice)
            .map_or("Choose a file", |(_, name)| name.as_str());
        let file_field = ui.make_persistent_id(("options", "file"));
        if let Some(file) = chrome::select_value(
            ui,
            "file",
            current,
            chrome::bold(11.),
            37.,
            self.files
                .iter()
                .map(|(index, name)| (Some(*index), name.as_str())),
            self.file_choice,
        ) {
            self.file_choice = file;
        }
        ui.add_space(17.);
        ui.spacing_mut().button_padding.x = 14.;
        let pressed = ui
            .add(
                egui::Button::new(RichText::new("Play").size(13.).color(if self.lib.light {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(36, 32, 46)
                }))
                .min_size(vec2(52., 36.))
                .fill(ui.visuals().hyperlink_color)
                .stroke(egui::Stroke::NONE)
                .corner_radius(5),
            )
            .clicked();
        if pressed {
            if let Some(i) = self.file_choice {
                self.stream(ui.ctx(), i);
            } else {
                egui::Popup::open_id(ui.ctx(), file_field);
            }
        }
    }

    fn release_list(&mut self, ui: &mut Ui) {
        if source_tools(ui, &mut self.source_language, &mut self.source_query) {
            self.sources(ui.ctx());
            return;
        }
        let language = self.source_language.as_str();
        let applies = |r: &&Release| {
            language.is_empty()
                || language == "Not specified" && r.audio.names.is_empty()
                || r.audio.names.contains(&language)
        };
        let current = self.switching_hash();
        let (matched, other) = self.results_rel.split_at(self.matched_releases);
        let mut visible = matched.iter().filter(applies).peekable();
        if visible.peek().is_none() {
            ui.painter().hline(
                ui.available_rect_before_wrap().x_range(),
                ui.cursor().top(),
                ui.visuals().window_stroke,
            );
            ui.add_space(20.);
            ui.label(RichText::new("No matching sources").font(chrome::bold(15.)));
            ui.add_space(5.);
            ui.label(
                RichText::new(if language.is_empty() {
                    "Use Search manually to try another title or episode number."
                } else {
                    "Select All languages to see more sources."
                })
                .size(12.)
                .weak(),
            );
            ui.add_space(12.);
        }
        let mut choice = None;
        for r in visible {
            if release_row(ui, r, current) {
                choice = Some(r);
            }
        }
        let extra = other.iter().filter(applies).count();
        if extra > 0 {
            ui.add_space(6.);
            egui::CollapsingHeader::new(
                RichText::new(format!("Other search results ({extra})")).font(chrome::bold(12.)),
            )
            .id_salt(("other sources", self.generation))
            .show_unindented(ui, |ui| {
                for r in other.iter().filter(applies) {
                    if release_row(ui, r, current) {
                        choice = Some(r);
                    }
                }
            });
        }
        if let Some(r) = choice {
            let hash = r.hash.clone();
            let id = r.download_id;
            self.source_view = dialogs::SourceView::Inspecting(r.title.clone());
            self.prepare(&hash, id, None);
        }
    }
}

fn source_tools(ui: &mut Ui, language: &mut String, query: &mut String) -> bool {
    let width = ui.available_width();
    let mut search = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        ui.make_persistent_id("manual source search"),
        false,
    );
    let mut focus = false;
    let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
    ui.allocate_ui_with_layout(vec2(width, 34.), layout, |ui| {
        ui.label(
            RichText::new(if width < 415. {
                "Audio"
            } else {
                "Audio language"
            })
            .font(chrome::bold(12.)),
        );
        let field_width = (width - 158.).clamp(134., 172.);
        ui.allocate_ui_with_layout(
            vec2(field_width, 34.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let label = if language.is_empty() {
                    "All languages"
                } else {
                    language.as_str()
                };
                let languages = std::iter::once(("", "All languages"))
                    .chain(
                        catalog::sources::LANGUAGES
                            .iter()
                            .map(|&(_, name)| (name, name)),
                    )
                    .chain(std::iter::once(("Not specified", "Not specified")));
                if let Some(new) = chrome::select(
                    ui,
                    "source-language",
                    label,
                    FontId::proportional(12.),
                    34.,
                    languages,
                    language,
                ) {
                    *language = new;
                }
            },
        );
        let label = if search.is_open() {
            "Hide search"
        } else {
            "Search manually"
        };
        let button = ui.allocate_ui_with_layout(
            vec2(ui.available_size_before_wrap().x.max(104.), 34.),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| chrome::quiet_button(ui, label, false),
        );
        if button.inner {
            search.toggle(ui);
            focus = search.is_open();
        }
    });
    let mut submit = false;
    search.show_body_unindented(ui, |ui| {
        ui.add_space(10.);
        ui.horizontal(|ui| {
            let edit = ui.add(chrome::input(
                egui::TextEdit::singleline(query)
                    .hint_text("Title or episode number")
                    .margin(egui::Margin::symmetric(12, 10))
                    .desired_width((ui.available_width() - 110.).max(40.)),
            ));
            if focus {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let button = ui.add_enabled(
                !query.trim().is_empty(),
                egui::Button::new("Search").min_size(vec2(78., 37.)),
            );
            submit = (button.clicked() || enter) && !query.trim().is_empty();
        });
    });
    ui.add_space(12.);
    submit
}

#[test]
fn source_filter_and_manual_search_work_at_both_widths() {
    use egui::{Event, Key, Modifiers, PointerButton};
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    for width in [600., 300.] {
        let ctx = Context::default();
        chrome::fonts(&ctx);
        let mut language = String::new();
        let mut query = String::new();
        let mut frame = |events| {
            let mut submitted = false;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 480.))),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = vec2(8., 0.);
                        submitted |= source_tools(ui, &mut language, &mut query);
                    });
            });
            let labels = output
                .shapes
                .into_iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = shape.shape else {
                        return None;
                    };
                    Some((
                        text.galley.text().to_owned(),
                        Rect::from_min_size(text.pos, text.galley.size()),
                    ))
                })
                .collect::<std::collections::HashMap<_, _>>();
            (submitted, labels)
        };
        let click = |pos| {
            [true, false].map(|pressed| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]
            })
        };
        let (_, labels) = frame(vec![]);
        let audio = labels["All languages"];
        let search = labels["Search manually"];
        assert!(search.right() <= width + 1. && !search.intersects(audio));
        for events in click(audio.center()) {
            assert!(!frame(events).0);
        }
        frame(vec![key(Key::ArrowDown)]);
        assert!(!frame(vec![key(Key::Enter)]).0);
        let (_, labels) = frame(vec![]);
        assert!(labels.contains_key("Japanese"));
        for events in click(labels["Search manually"].center()) {
            assert!(!frame(events).0);
        }
        for _ in 0..12 {
            frame(vec![]);
        }
        frame(vec![Event::Text("Episode 3".into())]);
        assert!(frame(vec![key(Key::Enter)]).0);
        assert_eq!(query, "Episode 3");
        assert_eq!(language, "Japanese");
    }
}

fn episode_toggle(ui: &mut Ui, expanded: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(35., 36.), Sense::click());
    let c = rect.center();
    let line = egui::Stroke::new(1.5_f32, ui.visuals().text_color());
    let fill = if response.hovered() || response.has_focus() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect(
        rect,
        4,
        fill,
        ui.visuals().window_stroke,
        egui::StrokeKind::Inside,
    );
    ui.painter().hline((c.x - 5.)..=(c.x + 5.), c.y, line);
    if !expanded {
        ui.painter().vline(c.x, (c.y - 5.)..=(c.y + 5.), line);
    }
    let label = if expanded {
        "Collapse episodes"
    } else {
        "Expand episodes"
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

fn source_heading(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(chrome::bold(24.))
            .extra_letter_spacing(-0.65)
            .line_height(Some(28.)),
    );
    ui.add_space(15.);
}

fn source_message(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.).line_height(Some(18.)));
    ui.add_space(9.);
}

fn source_loading(ui: &mut Ui, message: &str, muted: bool) {
    let color = if muted {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().text_color()
    };
    if muted {
        ui.add_space(22.);
    }
    ui.horizontal(|ui| {
        ui.add_sized(
            vec2(14., 19.),
            egui::Label::new(
                RichText::new(dialogs::loading_marker(ui.ctx()))
                    .monospace()
                    .size(12.)
                    .color(color),
            ),
        );
        ui.label(
            RichText::new(message)
                .size(12.)
                .color(color)
                .line_height(Some(19.)),
        );
    });
    ui.add_space(if muted { 31. } else { 10. });
}

fn source_button(ui: &mut Ui, text: &str) -> bool {
    ui.spacing_mut().button_padding.x = 14.;
    ui.add(
        egui::Button::new(RichText::new(text).size(13.))
            .min_size(vec2(0., 37.))
            .corner_radius(5),
    )
    .clicked()
}

fn release_row(ui: &mut Ui, r: &Release, current: Option<&str>) -> bool {
    let active = current.is_some_and(|hash| r.hash.eq_ignore_ascii_case(hash));
    let wide = ui.available_width() >= 400.;
    let inset = if wide { 65. } else { 9. };
    let trailing = if active { 66. } else { 34. };
    let width = (ui.available_width() - inset - trailing).max(1.);
    let fg = ui.visuals().text_color();
    let muted = ui.visuals().weak_text_color();
    let accent = ui.visuals().hyperlink_color;
    let mut title = egui::text::LayoutJob::simple(r.title.clone(), chrome::bold(12.5), fg, width);
    title.sections[0].format.line_height = Some(18.);
    title.wrap.max_rows = 2;
    let quality = r.quality().map(|q| format!("{q}p"));
    let mut meta = r.provider.to_owned();
    if !wide && let Some(q) = &quality {
        meta.push_str(" · ");
        meta.push_str(q);
    }
    if !r.size.is_empty() {
        meta.push_str(" · ");
        meta.push_str(&r.size);
    }
    let unit = if r.seeds == 1 { "seed" } else { "seeds" };
    meta.push_str(&format!(" · {} {unit} · {}", r.seeds, r.audio.label()));
    let mut meta = egui::text::LayoutJob::simple(meta, FontId::proportional(11.), muted, width);
    meta.sections[0].format.line_height = Some(15.);
    let (title, meta) = ui.fonts_mut(|fonts| (fonts.layout_job(title), fonts.layout_job(meta)));
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 30. + title.size().y + meta.size().y),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let hover = chrome::transition(
            ui.ctx(),
            response.id.with("release"),
            response.hovered() || response.has_focus(),
            0.12,
        );
        let painter = ui.painter();
        painter.hline(rect.x_range(), rect.top(), ui.visuals().window_stroke);
        if active || hover > 0. {
            let base = if active { 0.55 } else { 0. };
            painter.rect_filled(
                rect.shrink2(vec2(0., 3.)),
                5,
                ui.visuals()
                    .widgets
                    .hovered
                    .bg_fill
                    .gamma_multiply(base + (1. - base) * hover),
            );
        }
        if wide {
            painter.text(
                rect.left_center() + vec2(31., 0.),
                Align2::CENTER_CENTER,
                quality.as_deref().unwrap_or("Unknown"),
                chrome::bold(if quality.is_some() { 12. } else { 10.5 }),
                if quality.is_some() { accent } else { muted },
            );
        }
        let pos = rect.min + vec2(inset, 12.);
        painter.galley(pos + vec2(0., title.size().y + 5.), meta, muted);
        if title.elided {
            response.clone().on_hover_text(&r.title);
        }
        painter.galley(pos, title, fg);
        if active {
            painter.text(
                rect.right_center() - vec2(11., 0.),
                Align2::RIGHT_CENTER,
                "Current",
                chrome::bold(11.5),
                accent,
            );
        } else {
            chrome::icon(
                ui,
                "Next",
                rect.right_center() - vec2(17., 0.),
                muted.lerp_to_gamma(fg, hover),
            );
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, &r.title)
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn clean_synopsis(mut s: &str) -> String {
    let mut text = String::with_capacity(s.len());
    while let Some((before, after)) = s.split_once('<') {
        text.push_str(before);
        if let Some((tag, rest)) = after.split_once('>')
            && tag.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
            && !tag.contains('<')
        {
            let tag = tag.trim_end_matches('/').trim();
            if tag.eq_ignore_ascii_case("br") || tag.eq_ignore_ascii_case("/p") {
                text.push('\n');
            }
            s = rest;
        } else {
            text.push('<');
            s = after;
        }
    }
    text.push_str(s);
    text.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

#[test]
fn synopsis_preserves_line_breaks_and_comparisons() {
    assert_eq!(
        clean_synopsis("A<br/>B<BR />C<p> &amp; <b>D</b></p>2 < 3 &gt; 1"),
        "A\nB\nC & D\n2 < 3 > 1"
    );
}
