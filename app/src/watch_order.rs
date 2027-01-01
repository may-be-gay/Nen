//! TV episode groups and a read-only guide to titles in a series.
use super::*;
use egui::{Align2, FontId, Rect, RichText, Sense, vec2};

#[path = "watch_guide.rs"]
mod guide;
#[path = "tv_arcs.rs"]
pub(super) mod tv_arcs;
use guide::{Guide, Role, Row, TRAIN_FILM, TRAIN_TV};

#[derive(Default)]
pub(super) struct View {
    pub(super) arc: Option<u32>,
    pub(super) story: bool,
    pub(super) path: Option<usize>,
    // A jump within the same title is a navigation target, never progress.
    pub(super) target: Option<u32>,
    series_filter: String,
    expanded_arcs: Option<u64>,
    revealed: HashSet<u64>,
    picker: tv_arcs::Picker,
    key: Option<(u64, bool, bool)>,
    guide: Arc<Guide>,
    pending: Option<mpsc::Receiver<Result<Arc<Guide>>>>,
    failed: bool,
    jump: bool,
    body_height: Option<f32>,
}

impl View {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    fn load(
        &mut self,
        ctx: &Context,
        root: PathBuf,
        private: bool,
        adult: bool,
        offline: catalog::offline::Store,
    ) {
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.failed = false;
        let mut guide = Arc::clone(&self.guide);
        thread::spawn(move || {
            // Bound the number of lookups per click. A dropped receiver means
            // the guide was closed or the active series or profile changed.
            for _ in 0..4 {
                if !guide.has_more() {
                    break;
                }
                let page = Arc::make_mut(&mut guide)
                    .advance(adult, (!private).then_some(root.as_path()), &offline)
                    .map(|()| Arc::clone(&guide));
                let failed = page.is_err();
                if tx.send(page).is_err() || failed {
                    break;
                }
                ctx.request_repaint();
            }
            drop(tx);
            ctx.request_repaint();
        });
    }

    fn can_load_more(&self) -> bool {
        self.pending.is_none()
            && self.guide.has_more()
            && (!self.story || self.guide.missing_parts(self.path))
    }

    fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        loop {
            match rx.try_recv() {
                Ok(Ok(guide)) => {
                    self.guide = guide;
                    self.jump = true;
                }
                Ok(Err(_)) => self.failed = true,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    break;
                }
            }
        }
    }
}

fn completed(lib: &Library, id: u64) -> bool {
    lib.entries.get(&id).is_some_and(|e| {
        e.status == "COMPLETED"
            || e.completed.is_some()
            || e.history.iter().any(|run| run.completed.is_some())
    })
}

fn watched(row: &Row<'_>, lib: &Library) -> bool {
    let id = row.anime.id;
    completed(lib, id)
        || row.part.is_some_and(|part| {
            part.last > 0
                && lib.entries.get(&id).is_some_and(|e| {
                    e.progress >= part.last || (part.first..=part.last).all(|n| e.is_watched(n))
                })
        })
}

fn current_row(rows: &[Row<'_>], id: u64, episode: u32) -> Option<usize> {
    rows.iter()
        .position(|r| r.anime.id == id && r.contains(episode))
        .or_else(|| rows.iter().position(|r| r.anime.id == id))
}

fn next(rows: &[Row<'_>], current: usize, lib: &Library) -> Option<usize> {
    let here = rows.get(current)?;
    let mut offset = current + 1;
    for step in rows[offset..].chunk_by(|a, b| a.number == b.number) {
        let i = offset;
        offset += step.len();
        if step[0].gap {
            break;
        }
        if step[0].number == here.number
            || !step[0].is_main()
            || step.iter().any(|row| watched(row, lib))
        {
            continue;
        }
        // Release order lists each adaptation by its own date.
        if step[0].part.is_none() {
            let other = match step[0].anime.id {
                TRAIN_FILM => Some(TRAIN_TV),
                TRAIN_TV => Some(TRAIN_FILM),
                _ => None,
            };
            if other.is_some_and(|id| here.anime.id == id || completed(lib, id)) {
                continue;
            }
        }
        let available = step
            .iter()
            .position(|row| !row.anime.upcoming(row.start().unwrap_or(1), now()))?;
        return Some(i + available);
    }
    None
}

fn subtitle(item: &Row<'_>) -> String {
    let mut parts = Vec::new();
    if let Some(label) = item.range_label() {
        parts.push(label);
    } else {
        parts.push(discover::format_name(&item.anime.format).to_owned());
        if item.anime.year > 0 {
            parts.push(item.anime.year.to_string());
        }
    }
    if item.anime.upcoming(item.start().unwrap_or(1), now()) {
        parts.push("Upcoming".into());
    }
    if let Some(part) = item.part {
        if part.optional {
            parts.push("Optional".into());
        }
        if !part.note.is_empty() {
            parts.push(part.note.into());
        }
        return parts.join(" · ");
    }
    let info = match item.anime.id {
        TRAIN_FILM => "Covers TV episodes 2–7",
        TRAIN_TV => "7 episodes · New opening episode",
        20691 => "Recap · Season 1 episodes 1–13",
        20692 => "Recap · Season 1 episodes 14–25",
        100465 => "Recap · Season 2",
        119113 => "Recap · Seasons 1–3",
        161802 => "Between seasons 1 and 2",
        139498 => "Optional · After season 2",
        182206 => "Optional · After season 3",
        _ => match item.role {
            Role::Main => "",
            Role::Recap => "Optional recap",
            Role::Alternate => "Alternate version",
            Role::Side => "Optional side story",
            Role::SpinOff => "Optional spin-off",
            Role::Other => "Optional",
        },
    };
    if !info.is_empty() {
        parts.push(info.to_owned());
    }
    parts.join(" · ")
}

pub(super) const ORDER_HEADER: f32 = 70.;
const ROW_HEIGHT: f32 = 78.;

impl App {
    pub(super) fn has_watch_order(&self, a: &Anime) -> bool {
        guide::available(a, self.lib.show_adult)
    }

    pub(super) fn open_watch_order(&mut self) {
        self.watch_order.jump = true;
        self.open_dialog(Dialog::WatchOrder);
    }

    pub(super) fn order_art_visible(&self, id: u64) -> bool {
        !self.lib.spoiler_protection
            || completed(&self.lib, id)
            || self.lib.entries.get(&id).is_some_and(|e| e.progress > 0)
    }

    pub(super) fn close_order(&mut self) {
        let view = &mut self.watch_order;
        // Dropping the receiver stops the worker after its current request.
        if view.pending.take().is_some() {
            view.key = None;
        }
    }

    pub(super) fn prepare_order(&mut self, ctx: &Context) -> bool {
        let (private, adult) = (self.lib.private, self.lib.show_adult);
        let Some(a) = self
            .visible_series()
            .cloned()
            .filter(|a| guide::available(a, adult))
        else {
            self.close_order();
            return false;
        };
        let view = &mut self.watch_order;
        let key = (a.id, private, adult);
        if view.key != Some(key) {
            view.key = Some(key);
            view.guide = Arc::new(Guide::new(&a, adult));
            view.jump = true;
            view.load(ctx, self.root.clone(), private, adult, self.offline.clone());
        }
        view.poll();
        if !view.guide.has_story() {
            view.story = false;
        }
        true
    }

    pub(super) fn order_size(&self, ctx: &Context) -> egui::Vec2 {
        let limit = ctx.content_rect().size() * vec2(0.94, 0.88);
        let height = self
            .watch_order
            .body_height
            .unwrap_or(60. + 7. * ROW_HEIGHT);
        vec2(688., ORDER_HEADER + 2. + height).min(limit)
    }

    pub(super) fn order_heading(&self, ui: &Ui, bounds: Rect, title: &str) {
        let inset = if bounds.width() < 310. { 16. } else { 26. };
        let fg = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let painter = ui.painter().with_clip_rect(bounds);
        painter.text(
            bounds.min + vec2(inset, 15.),
            Align2::LEFT_TOP,
            title,
            chrome::bold(22.),
            fg,
        );
        if let Some(a) = self.selected.as_ref() {
            let subtitle = if self.dialog == Some(Dialog::Panel(Panel::Credits))
                && a.is_series()
                && self.credits.episode_tab()
            {
                let episode = if self.edition.shown {
                    "Original episode"
                } else {
                    "Episode"
                };
                format!("{} · {episode} {}", a.title, self.ep.max(1))
            } else {
                a.title.clone()
            };
            let mut job =
                egui::text::LayoutJob::simple_singleline(subtitle, FontId::proportional(12.), weak);
            job.wrap =
                egui::text::TextWrapping::truncate_at_width((bounds.width() - inset).max(1.));
            let label = painter.layout_job(job);
            painter.galley(bounds.min + vec2(inset, 45.), label, weak);
        }
    }

    pub(super) fn order_panel(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = self.visible_series().cloned() else {
            return true;
        };
        let view = &mut self.watch_order;
        let data = Arc::clone(&view.guide);
        let paths = data.paths();
        let narrow = ui.available_width() < 480.;
        let pad = if ui.available_width() < 375. { 8. } else { 18. };
        let dropdown_open = egui::Popup::is_any_open(ui.ctx());
        let mut selected = None;
        let mut retry_in_header = false;
        let retry_label = if view.failed { "Retry" } else { "Load more" };
        let mut request_page = false;
        let track = ui.available_rect_before_wrap();
        ui.spacing_mut().item_spacing.y = 0.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(pad);
            if data.has_story() {
                for (story, label) in [(false, "Release order"), (true, "Story order")] {
                    if chrome::tab(ui, label, story == view.story)
                        && !dropdown_open
                        && story != view.story
                    {
                        view.story = story;
                        view.jump = true;
                    }
                    ui.add_space(4.);
                }
            } else {
                ui.add_space(8.);
                ui.add_sized(
                    [95., 32.],
                    egui::Label::new(RichText::new("Release order").font(chrome::bold(13.))),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(pad + 6.);
                if view.story && !paths.is_empty() && !narrow {
                    path_picker(ui, view, &data);
                } else if view.pending.is_some() && ui.available_width() > 23. {
                    ui.add(
                        egui::Spinner::new()
                            .size(14.)
                            .color(ui.visuals().weak_text_color()),
                    );
                } else if view.can_load_more() && ui.available_width() >= 90. {
                    retry_in_header = true;
                    request_page = chrome::quiet_button(ui, retry_label, false);
                }
            });
        });
        if narrow && view.story && !paths.is_empty() {
            ui.add_space(7.);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                path_picker(ui, view, &data);
            });
        }
        let rows = data.order(view.story, view.path);
        let current = current_row(&rows, a.id, self.ep);
        let next = current.and_then(|i| next(&rows, i, &self.lib));
        let missing = view.story && data.missing_parts(view.path);
        let retry_below = !retry_in_header && view.can_load_more();
        if view.pending.is_none() && (view.failed || missing || retry_below) {
            let message = if view.failed {
                "Some titles could not load."
            } else if missing {
                "Some steps are unavailable."
            } else {
                "More titles available."
            };
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(pad);
                ui.label(RichText::new(message).weak().size(11.5));
                if retry_below {
                    request_page = chrome::quiet_button(ui, retry_label, false);
                }
            });
        }
        if request_page && !dropdown_open {
            view.load(
                ui.ctx(),
                self.root.clone(),
                self.lib.private,
                self.lib.show_adult,
                self.offline.clone(),
            );
        }
        ui.add_space(10.);
        let top = ui.cursor().top();
        ui.painter()
            .hline(track.x_range(), top, ui.visuals().window_stroke);
        ui.add_space(8.);
        let story = view.story;
        // Fit short timelines and real, wrapped controls. Keep a stable height
        // while metadata arrives and scroll only the list on long timelines.
        let count = if view.pending.is_some() {
            7
        } else {
            rows.len().clamp(1, 7)
        };
        let chrome_height = ui.cursor().top() - track.top() + 12.;
        let target = (chrome_height + count as f32 * ROW_HEIGHT).ceil();
        if view.body_height != Some(target) {
            view.body_height = Some(target);
            if (track.height() - target).abs() > 1. {
                ui.ctx()
                    .request_discard("Fit watch order to the selected timeline");
            }
        }
        let height = (track.height() - chrome_height).max(1.);
        let mut scroll = chrome::vertical_scroll()
            .id_salt(("order", a.id, story, view.path))
            .max_height(height)
            .auto_shrink([false, false]);
        if std::mem::take(&mut view.jump) {
            let offset = current.map_or(0., |i| {
                (i as f32 * ROW_HEIGHT - (height - ROW_HEIGHT).clamp(0., ROW_HEIGHT)).max(0.)
            });
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let bar = &mut ui.spacing_mut().scroll;
        bar.floating = true;
        bar.floating_width = 5.;
        bar.bar_width = 5.;
        bar.floating_allocated_width = 0.;
        bar.bar_outer_margin = 4.;
        bar.dormant_handle_opacity = 0.8;
        ui.spacing_mut().item_spacing.y = 0.;
        scroll.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, visible| {
            for i in visible {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                let row = rect.shrink2(vec2(pad, 2.));
                if self.order_row(ui, row, &rows, i, Some(i) == current, Some(i) == next)
                    && !dropdown_open
                {
                    selected = Some(i);
                }
            }
        });
        if let Some(i) = selected {
            let row = &rows[i];
            let anime = if row.anime.id == a.id {
                &*a
            } else {
                &row.anime
            };
            // Keep the active route when visiting its shared prequel.
            let path = story
                .then(|| self.watch_order.path.or_else(|| data.default_path()))
                .flatten();
            self.select(anime.clone());
            self.watch_order.story = story;
            self.watch_order.path = path;
            if let Some(n) = row.start() {
                self.jump_to_story(n);
            }
            return true;
        }
        false
    }
    pub(super) fn jump_to_story(&mut self, n: u32) {
        self.watch_order.target = Some(n);
        self.edition.shown = false;
        self.episodes_open = true;
        if let Some(a) = self.selected.as_ref() {
            if self
                .tv_arc_bounds(a)
                .is_some_and(|(start, last)| !(start..=last).contains(&n))
            {
                self.watch_order.arc = None;
            }
            if self.hide_filler
                && self.episode_data.badge(
                    n,
                    self.lib.episode_offsets.get(&a.id).copied(),
                    a.original,
                ) == "Filler"
            {
                self.hide_filler = false;
            }
        }
        self.ep = n;
        self.set_query();
        self.show_all_episodes = self.descending || n > 50;
        self.episode_data.scroll_to = Some(n);
    }

    fn order_row(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        rows: &[Row<'_>],
        i: usize,
        current: bool,
        next: bool,
    ) -> bool {
        if !ui.is_rect_visible(rect) {
            return false;
        }
        let item = &rows[i];
        let anime = &item.anime;
        let watched = watched(item, &self.lib);
        let clickable = !current || item.start().is_some();
        let status = if current {
            "Current"
        } else if watched {
            "Watched"
        } else {
            ""
        };
        let response = ui.interact(
            rect,
            ui.id().with(("order-title", anime.id, item.start())),
            if clickable {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let active = clickable && (response.hovered() || response.has_focus());
        let hover = chrome::transition(ui.ctx(), response.id.with("order"), active, 0.13);
        let fg = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let accent = ui.visuals().hyperlink_color;
        let base = ui.visuals().window_fill;
        let line = ui.visuals().window_stroke;
        let p = ui.painter();
        let origin = rect.left_center();
        let compact = rect.width() < 380.;
        let center = origin + vec2(if compact { 17. } else { 23. }, 0.);
        let card = rect.with_min_x(center.x + if compact { 17. } else { 24. });
        let background = if current {
            base.lerp_to_gamma(accent, 0.12)
        } else {
            base
        };
        let selected = background.lerp_to_gamma(ui.visuals().widgets.hovered.bg_fill, hover);
        if current || hover > 0. {
            p.rect_filled(card, 6., selected);
        }
        // The same step can have two versions, such as a film and a TV cut.
        // Only connect alternatives when both are in the visible catalog.
        let alternative = i > 0 && rows[i - 1].number == item.number;
        if i > 0 {
            let top = rect.top() - 2.;
            let gap = if alternative { 9. } else { 0. };
            p.vline(center.x, top + gap..=center.y - 13., line);
            if alternative {
                p.text(
                    egui::pos2(center.x, top),
                    Align2::CENTER_CENTER,
                    "or",
                    chrome::bold(11.),
                    weak,
                );
            }
        }
        if let Some(after) = rows.get(i + 1) {
            let gap = if after.number == item.number { 9. } else { 0. };
            p.vline(center.x, center.y + 13. ..=rect.bottom() + 2. - gap, line);
        }
        if current {
            p.circle_filled(center, 13., accent);
        } else {
            p.circle_stroke(
                center,
                13.,
                if next || watched {
                    egui::Stroke::new(1_f32, accent)
                } else {
                    line
                },
            );
        }
        p.text(
            center,
            Align2::CENTER_CENTER,
            item.number,
            chrome::bold(11.),
            if current {
                base
            } else if next || watched {
                accent
            } else {
                weak
            },
        );
        let mut x = card.left() + 10.;
        if !compact {
            let poster = Rect::from_min_size(egui::pos2(x, center.y - 30.), vec2(40., 60.));
            // Show the same placeholder for unavailable and protected artwork.
            p.rect_filled(poster, 4., base.lerp_to_gamma(weak, 0.10));
            chrome::icon(ui, "Player", poster.center(), weak);
            if !anime.cover.is_empty() && (current || next || self.order_art_visible(anime.id)) {
                self.poster(ui, anime, poster, 1.);
            }
            x = poster.right() + 14.;
        }
        let mut right = rect.right() - if compact { 6. } else { 14. };
        if clickable && !compact {
            chrome::icon(
                ui,
                "Next",
                egui::pos2(right - 5., center.y),
                weak.lerp_to_gamma(fg, hover),
            );
            right -= 25.;
        }
        if !status.is_empty() {
            let color = if current { accent } else { weak };
            let label = p.layout_no_wrap(status.into(), chrome::bold(11.), color);
            let size = label.size() + vec2(16., 6.);
            let tag = Rect::from_center_size(egui::pos2(right - size.x * 0.5, center.y), size);
            if !compact {
                p.rect_filled(tag, 4., selected.lerp_to_gamma(color, 0.11));
            }
            p.galley(tag.center() - label.size() * 0.5, label, color);
            right = tag.left() - if compact { 0. } else { 10. };
        }
        let width = (right - x).max(1.);
        let meta = subtitle(item);
        let layout = |label: &str, font, color, lines| {
            let mut job = egui::text::LayoutJob::simple(label.to_owned(), font, color, width);
            job.wrap.max_rows = lines;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let title = layout(&anime.title, chrome::bold(13.), fg, 2);
        let details = layout(&meta, FontId::proportional(11.5), weak, 1);
        let elided = title.elided || details.elided;
        let top = egui::pos2(x, origin.y - (title.size().y + details.size().y + 4.) * 0.5);
        let second = top + vec2(0., title.size().y + 4.);
        p.galley(top, title, fg);
        p.galley(second, details, weak);
        if elided {
            response
                .clone()
                .on_hover_text(format!("{}\n{meta}", anime.title));
        }
        response.widget_info(|| {
            let prefix = if alternative { "Alternative · " } else { "" };
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                clickable,
                format!("{prefix}{} · {meta} {status}", anime.title),
            )
        });
        clickable
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
    }
}

fn path_picker(ui: &mut Ui, view: &mut View, data: &Guide) {
    let paths = data.paths();
    let Some(index) = view.path.or_else(|| data.default_path()) else {
        return;
    };
    let Some((name, _)) = paths.get(index) else {
        return;
    };
    ui.allocate_ui_with_layout(
        vec2(ui.available_width().min(187.), 32.),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            if let Some(i) = chrome::select_value(
                ui,
                "Story timeline",
                name,
                FontId::proportional(12.),
                32.,
                paths.iter().enumerate().map(|(i, (name, _))| (i, *name)),
                index,
            ) {
                view.path = Some(i);
                view.jump = true;
            }
        },
    );
}

impl App {
    pub(super) fn open_series(&mut self) {
        self.watch_order.series_filter.clear();
        self.watch_order.revealed.clear();
        self.watch_order.expanded_arcs = None;
        self.open_dialog(Dialog::Panel(Panel::Series));
    }
    pub(super) fn series_panel(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = self.visible_series().cloned() else {
            return true;
        };
        if !self.prepare_order(ui.ctx()) {
            return true;
        }
        let guide = self.watch_order.guide.clone();
        let width = ui.available_width();
        let action = self.follow_action(&a);
        let reserve = action.map_or(0., |(_, label, _)| {
            panels::action_width(ui, label) + ui.spacing().item_spacing.x
        });
        let inline = width - reserve >= 132.;
        ui.horizontal_wrapped(|ui| {
            panels::filter(
                ui,
                &mut self.watch_order.series_filter,
                "Season, film, special or arc",
                if inline { width - reserve } else { width },
            );
            if let Some((icon, label, follow)) = action
                && panels::sized_action(
                    ui,
                    icon,
                    label,
                    false,
                    vec2(if inline { 0. } else { width }, 0.),
                )
                .clicked()
            {
                self.set_following(&a, follow);
            }
        });
        let q = self.watch_order.series_filter.trim().to_lowercase();
        ui.separator();
        panels::body(ui, ("series", a.id, egui::Id::new(&q)), |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            if self.watch_order.pending.is_some() && guide.titles.is_empty() {
                panels::caption(
                    ui,
                    format!("{} Loading series", dialogs::loading_marker(ui.ctx())),
                );
            }
            let recent = guide
                .titles
                .iter()
                .filter_map(|r| self.lib.entries.get(&r.anime.id))
                .filter(|e| {
                    e.anime.id != a.id
                        && !e.hidden_continue
                        && (e.last_played().is_some() || e.last_edit().is_some())
                })
                .max_by_key(|e| e.updated);
            if let Some(e) = recent
                && !self.lib.private
                && q.is_empty()
            {
                let edit = e.last_edit();
                let n = e.continue_episode();
                let next = match edit {
                    Some(edit) => format!(
                        "{} · {}",
                        edits::name(e.anime.id).unwrap_or("Edit"),
                        edit.label(false)
                    ),
                    None if e.anime.format == "MOVIE" => "Film".into(),
                    None => format!("Episode {n}"),
                };
                let anime = e.anime.clone();
                if self.title_choice(ui, &anime, &format!("Last watched · {next}")) {
                    self.select(anime);
                    if let Some(edit) = edit {
                        self.focus_edit(edit)
                    } else {
                        self.jump_to_story(n)
                    }
                    return true;
                }
                ui.separator();
            }
            let mut count = 0;
            for row in &guide.titles {
                let title = &row.anime;
                let here = title.id == a.id;
                let label = match title.format.as_str() {
                    "TV" | "TV_SHORT" => "Series",
                    "MOVIE" => "Film",
                    "SPECIAL" => "Special",
                    other => discover::format_name(other),
                };
                let year = if title.year == 0 {
                    String::new()
                } else {
                    format!(" · {}", title.year)
                };
                let hidden = !here
                    && !self.order_art_visible(title.id)
                    && !self.watch_order.revealed.contains(&title.id);
                let name = if hidden { "Reveal title" } else { &title.title };
                let matches = |s: &str| s.to_lowercase().contains(&q);
                let arcs = tv_arcs::ranges(
                    title.id,
                    if here {
                        a.row_count()
                    } else {
                        title.row_count()
                    },
                )
                .filter(|(first, _, arc)| {
                    !hidden && !self.hide_episode(title.id, *first) && matches(arc)
                })
                .collect::<Vec<_>>();
                if arcs.is_empty() && !matches(name) && !matches(label) && !matches(&year) {
                    continue;
                }
                count += 1;
                let mut detail = format!("{label}{year}");
                if here {
                    detail.push_str(" · Current");
                } else if let Some(e) = self.lib.entries.get(&title.id)
                    && e.progress > 0
                {
                    detail.push_str(&format!(" · {} watched", e.progress));
                }
                if hidden {
                    if panels::choice(ui, name, &detail) {
                        self.watch_order.revealed.insert(title.id);
                    }
                    continue;
                }
                let mut expanded = self.watch_order.expanded_arcs == Some(title.id);
                let expandable = q.is_empty() && !arcs.is_empty();
                let mut toggle = false;
                if self.title_row(
                    ui,
                    title,
                    &detail,
                    here,
                    (here && expandable).then_some(expanded),
                ) {
                    if here && expandable {
                        toggle = true;
                    } else {
                        if !here {
                            self.select(title.clone())
                        }
                        return true;
                    }
                }
                if expandable && !here {
                    toggle = ui
                        .horizontal(|ui| {
                            ui.add_space(52.);
                            chrome::disclosure(ui, "Show arcs", "Hide arcs", expanded)
                        })
                        .inner;
                }
                if toggle {
                    expanded = !expanded;
                    self.watch_order.expanded_arcs = expanded.then_some(title.id);
                }
                if expandable && !expanded {
                    continue;
                }
                for (first, last, arc) in arcs {
                    if arc_option(ui, first, last, arc) {
                        if !here {
                            self.select(title.clone())
                        }
                        self.watch_order.arc = Some(first);
                        self.jump_to_story(first);
                        return true;
                    }
                }
            }
            if count == 0 && self.watch_order.pending.is_none() {
                panels::caption(ui, "No matching entries.")
            }
            if self.watch_order.pending.is_none()
                && guide.has_more()
                && ui.button("Load more").clicked()
            {
                self.watch_order.load(
                    ui.ctx(),
                    self.root.clone(),
                    self.lib.private,
                    self.lib.show_adult,
                    self.offline.clone(),
                )
            }
            false
        })
    }

    fn story_boundary(&self, a: &Anime, n: u32) -> (std::ops::RangeInclusive<u32>, bool) {
        let mut last = n;
        while last < a.episodes && !a.upcoming(last + 1, now()) && self.skip_as_filler(a, last + 1)
        {
            last += 1;
        }
        (
            n..=last,
            a.airing_status == "FINISHED" && last == a.episodes,
        )
    }
    pub(super) fn story_stop(&self, item: &Item) -> bool {
        if !self.lib.player.story_prompt
            || self.together.connected()
            || self.first_queued().is_some()
        {
            return false;
        }
        let Item::Series(a, n) = item else {
            return false;
        };
        let (covered, end) = self.story_boundary(a, *n);
        !guide::following(a.id, covered, end, self.watch_order.path).is_empty()
            || end
                && a.related
                    .iter()
                    .any(|(kind, b)| kind == "SEQUEL" && b.id != 0 && !b.adult)
    }
    pub(super) fn story_panel(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = self.selected.clone() else {
            return true;
        };
        let n = self.ep;
        let (covered, end) = self.story_boundary(&a, n);
        let steps = guide::following(a.id, covered, end, self.watch_order.path);
        panels::caption(ui, format!("{} · Episode {n}", a.title));
        ui.separator();
        if !self.prepare_order(ui.ctx()) {
            return true;
        }
        let data = self.watch_order.guide.clone();
        let mut picks = vec![];
        if steps.is_empty() {
            for (kind, b) in &a.related {
                if kind == "SEQUEL" && !b.adult && !b.upcoming(1, now()) {
                    picks.push((b, 1, "Sequel"))
                }
            }
        } else {
            for step in &steps {
                if let Some(next) = data.titles.iter().find(|e| e.anime.id == step.id) {
                    let desc = if step.optional {
                        "Optional"
                    } else if step.alternate {
                        "Alternate version"
                    } else {
                        "Continue"
                    };
                    picks.push((&next.anime, step.first.max(1), desc));
                }
            }
        }
        if self.watch_order.pending.is_some() {
            panels::caption(ui, "Checking story order…");
        }
        if picks.is_empty() && self.watch_order.pending.is_none() {
            panels::caption(ui, "The next entry is unavailable.")
        }
        for (b, ep, role) in picks {
            if self.lib.spoiler_protection
                && b.id != a.id
                && !self.order_art_visible(b.id)
                && !self.watch_order.revealed.contains(&b.id)
            {
                if panels::choice(ui, "Reveal title", role) {
                    self.watch_order.revealed.insert(b.id);
                }
                continue;
            }
            let mut subtitle = format!("{role} · {}", discover::format_name(&b.format));
            if b.format == "MOVIE" || b.episode_total() == Some(1) {
                if b.year > 0 {
                    subtitle.push_str(&format!(" · {}", b.year));
                }
            } else {
                subtitle.push_str(&format!(" · Episode {ep}"));
            }
            if self.title_choice(ui, b, &subtitle) {
                let path = self.watch_order.path;
                if b.id != a.id {
                    self.select(b.clone())
                }
                self.watch_order.path = path;
                self.watch_order.story = true;
                self.jump_to_story(ep);
                return true;
            }
        }
        ui.separator();
        if chrome::quiet_button(ui, "Full watch order", true) {
            self.watch_order.story = true;
            self.open_dialog(Dialog::WatchOrder);
        }
        false
    }
}

pub(super) fn intermission(id: u64, n: u32) -> bool {
    !guide::following(id, n..=n, false, None).is_empty()
}

fn arc_option(ui: &mut Ui, first: u32, last: u32, name: &str) -> bool {
    let w = ui.available_width();
    let (r, response) = ui.allocate_exact_size(vec2(w, 32.), Sense::click());
    let numbers = format!("{first}–{last}");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            true,
            format!("{name} · Episodes {numbers}"),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if ui.is_rect_visible(r) {
        let hot = response.hovered() || response.has_focus();
        if hot {
            ui.painter()
                .rect_filled(r, 4., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let fg = ui.visuals().text_color();
        let muted = ui.visuals().weak_text_color();
        let start = r.left_center() + vec2(if w >= 380. { 52. } else { 10. }, 0.);
        ui.painter().text(
            start,
            Align2::LEFT_CENTER,
            numbers,
            FontId::proportional(12.),
            muted,
        );
        let label = r.with_min_x(start.x + 80.).with_max_x(r.right() - 31.);
        if chrome::text_line(ui, label, name, FontId::proportional(13.), fg) {
            response.clone().on_hover_text(name);
        }
        chrome::icon(
            ui,
            "Next",
            r.right_center() - vec2(17., 0.),
            if hot { fg } else { muted },
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
