use super::*;
use egui::{Align2, FontId, Rect, Sense, StrokeKind, UiBuilder, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Dialog {
    Settings,
    Help,
    Shelves,
    NewList,
    Watch,
    WatchOrder,
    Batch,
    Sources,
    Continuing,
    Finding,
    Resuming,
    SourceError,
}

impl Dialog {
    pub(super) fn is_source(self) -> bool {
        matches!(
            self,
            Self::Sources | Self::Continuing | Self::Finding | Self::Resuming | Self::SourceError
        )
    }
}

#[derive(Default)]
pub(super) enum SourceView {
    #[default]
    Searching,
    Releases,
    Inspecting(String),
    Failed(Option<String>),
}

impl SourceView {
    pub(super) fn fail(&mut self) {
        let old = std::mem::take(self);
        *self = Self::Failed(match old {
            Self::Inspecting(title) | Self::Failed(Some(title)) => Some(title),
            _ => None,
        });
    }
}

pub(super) fn loading_marker(ctx: &Context) -> &'static str {
    if chrome::reduced_motion() {
        return "|";
    }
    ctx.request_repaint_after(Duration::from_millis(160));
    ["|", "/", "\u{2014}", "\\"][(ctx.input(|i| i.time) / 0.16) as usize % 4]
}

// Let an open dropdown or colour picker consume the first outside click,
// just as it consumes Escape. The next click can dismiss its parent.
pub(super) fn dismiss_modal(modal: &egui::ModalResponse<()>) -> bool {
    modal.should_close() && !(modal.any_popup_open && modal.backdrop_response.clicked())
}

impl App {
    pub(super) fn open_dialog(&mut self, dialog: Dialog) {
        self.dismiss_search();
        self.quality_open = false;
        self.shortcuts = Default::default();
        if dialog == Dialog::Settings {
            self.network.open(self.profiles.network.clone());
        }
        self.delete_profile = None;
        self.data_action = None;
        self.tab = if dialog == Dialog::Help { "FAQ" } else { "App" };
        self.dialog = Some(dialog);
    }

    pub(super) fn list_order(&self) -> Vec<String> {
        let mut defaults: Vec<String> = [
            "Continue watching",
            "Watch Later",
            "Friends watching",
            "Paused",
            "Dropped",
            "Favorites",
            "Completed",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        defaults.extend(self.lib.lists.iter().cloned());
        let mut ordered = Vec::new();
        for name in self.lib.list_order.iter().chain(&defaults) {
            if defaults.contains(name) && !ordered.contains(name) {
                ordered.push(name.clone());
            }
        }
        ordered
    }

    pub(super) fn show_dialog(&mut self, ctx: &Context, dialog: Dialog) {
        if dialog == Dialog::Settings && self.settings_confirmation(ctx) {
            return;
        }
        let order = dialog == Dialog::WatchOrder;
        if order && !self.prepare_order(ctx) {
            self.dialog = None;
            return;
        }
        let tabbed = matches!(dialog, Dialog::Settings | Dialog::Help);
        let editor = dialog == Dialog::Shelves;
        let batch = dialog == Dialog::Batch;
        let record = matches!(dialog, Dialog::Watch | Dialog::NewList | Dialog::Batch);
        let library = editor || record;
        let finding = dialog.is_source();
        let source_size = egui::Id::new((
            "source-height",
            dialog,
            std::mem::discriminant(&self.source_view),
        ));
        let source_limit = ctx.content_rect().size() * vec2(0.9, 0.85);
        let size = if order {
            self.order_size(ctx)
        } else if dialog == Dialog::Help {
            // Keep the same size across Help tabs. Leave room for wrapped answers.
            vec2(748., 480.).min(ctx.content_rect().size() * 0.94)
        } else if tabbed {
            vec2(748., 639.).min(ctx.content_rect().size() * vec2(0.94, 0.8))
        } else if batch {
            let height = ctx.data(|d| d.get_temp::<f32>(source_size)).unwrap_or(400.);
            vec2(516., height).min(source_limit)
        } else if finding {
            let height = ctx.data(|d| d.get_temp::<f32>(source_size)).unwrap_or(154.);
            vec2(658., height).min(source_limit)
        } else if editor {
            vec2(658., 154. + ctx.content_rect().height() * 0.55).min(source_limit)
        } else if dialog == Dialog::NewList {
            vec2(658., 242.)
        } else if dialog == Dialog::Watch {
            self.watch.size()
        } else {
            vec2(450., 470.)
        };
        let size = size.min(ctx.content_rect().size() - vec2(32., 32.));
        let watch_title;
        let title = match dialog {
            Dialog::Sources if self.source_switch.is_some() => "Change source",
            Dialog::Sources => "Choose a source",
            Dialog::Continuing | Dialog::Finding | Dialog::Resuming | Dialog::SourceError => "Nen",
            Dialog::Settings => "Settings",
            Dialog::WatchOrder => "Watch order",
            Dialog::Help => "Help & support",
            Dialog::Shelves => "Edit shelves",
            Dialog::Batch
                if self.edition.shown
                    || self
                        .selected
                        .as_deref()
                        .is_some_and(|a| self.tv_arc_bounds(a).is_some()) =>
            {
                "Download arc"
            }
            Dialog::Batch => "Download season",
            Dialog::NewList => {
                if self.rename_list.is_some() {
                    "Rename list"
                } else {
                    "New list"
                }
            }
            Dialog::Watch => {
                watch_title = self.watch.title();
                &watch_title
            }
        };
        // Watch titles can be full series names. Move the form down with each
        // extra title line and leave room to scroll on small windows.
        let mut size = size;
        let mut extra_title = 0.;
        let mut record_title = None;
        let record_label = match (&self.watch, dialog) {
            (watch::Action::Note { id, scope, .. }, Dialog::Watch) => {
                Some(match scope.label(*id) {
                    Some(label) => format!("Personal note · {label}"),
                    None => "Personal note".to_owned(),
                })
            }
            (watch::Action::Preferences { .. }, Dialog::Watch) => Some("Anime settings".to_owned()),
            _ => None,
        };
        let compact_heading = record_label.is_some();
        let mut record_caption = None;
        if record {
            size = size.min(source_limit);
            let reserved = if compact_heading { 92. } else { 58. };
            let width = (size.x - reserved).max(1.);
            let mut job = egui::text::LayoutJob::simple(
                title.to_owned(),
                chrome::bold(if compact_heading { 22. } else { 24. }),
                ctx.style().visuals.text_color(),
                width,
            );
            job.sections[0].format.extra_letter_spacing = -0.75;
            job.sections[0].format.line_height = Some(29.);
            job.wrap.max_rows = ((source_limit.y - 164.) / 29.).max(1.) as usize;
            if compact_heading {
                job.wrap.max_rows = job.wrap.max_rows.min(2);
            }
            let title = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            extra_title = (title.size().y - 29.).max(0.);
            if let Some(label) = record_label {
                let muted = ctx.style().visuals.weak_text_color();
                let font = FontId::proportional(13.);
                let caption =
                    ctx.fonts_mut(|f| f.layout_no_wrap(format!("•  {label}"), font.clone(), muted));
                // Keep the episode number with the caption on long titles.
                record_caption =
                    if title.rows.len() == 1 && title.size().x + 10. + caption.size().x <= width {
                        Some((
                            vec2(38. + title.size().x, 38. - caption.size().y / 2.),
                            caption,
                        ))
                    } else {
                        let caption =
                            ctx.fonts_mut(|f| f.layout(label, font, muted, (size.x - 58.).max(1.)));
                        extra_title += caption.size().y + 4.;
                        Some((vec2(28., 26. + title.size().y), caption))
                    };
            }
            size.y = (size.y + extra_title).min(source_limit.y);
            record_title = Some(title);
        }
        let mut close = false;
        let frame = egui::Frame::new()
            .corner_radius(7)
            .fill(ctx.style().visuals.window_fill)
            .shadow(egui::epaint::Shadow {
                offset: [0, 18],
                blur: 82,
                spread: 0,
                color: Color32::from_black_alpha(if self.lib.light { 51 } else { 153 }),
            })
            .stroke(ctx.style().visuals.window_stroke);
        let id = egui::Id::new(("dialog", dialog));
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, vec2(-5., 0.)))
            .frame(frame)
            .backdrop_color(Color32::from_rgba_unmultiplied(8, 11, 8, 166))
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(size - vec2(2., 2.), Sense::hover());
                let line = ui.visuals().window_stroke;
                let fg = ui.visuals().text_color();
                let compact_help = dialog == Dialog::Help && size.y < 460.;
                let short = compact_help || (tabbed && size.y < 300.);
                let footer_height = if short { 25. } else { 44. };
                let header_height = if order {
                    watch_order::ORDER_HEADER
                } else if short {
                    45.
                } else if tabbed {
                    71.
                } else if finding {
                    69.
                } else if compact_heading {
                    65. + extra_title
                } else if library {
                    101. + extra_title
                } else {
                    55.
                };
                let top = r.top() + header_height;
                let bottom = r.bottom() - if tabbed { footer_height } else { 0. };
                let title_area = Rect::from_min_max(r.min, pos2(r.right() - 64., top));
                if (record && !compact_heading) || finding || editor {
                    let muted = ui.visuals().weak_text_color();
                    let mut label = egui::text::LayoutJob::simple_singleline(
                        if finding { title } else { "Nen" }.into(),
                        chrome::bold(9.),
                        muted,
                    );
                    label.sections[0].format.extra_letter_spacing = 1.6;
                    let label = ui.fonts_mut(|fonts| fonts.layout_job(label));
                    ui.painter().galley(
                        r.min + vec2(28., 34.5 - label.size().y / 2.),
                        label,
                        muted,
                    );
                }
                if let Some(heading) = record_title {
                    let y = if compact_heading { 22. } else { 55. };
                    ui.painter().galley(r.min + vec2(28., y), heading, fg);
                    if let Some((offset, caption)) = record_caption {
                        ui.painter().galley(
                            r.min + offset,
                            caption,
                            ui.visuals().weak_text_color(),
                        );
                    }
                } else if order {
                    self.order_heading(ui, title_area, title);
                } else if !finding {
                    let inset = if library { 28. } else { 27. };
                    ui.painter().with_clip_rect(title_area).text(
                        pos2(
                            r.left() + inset,
                            r.top() + if library { 72. } else { header_height * 0.5 },
                        ),
                        Align2::LEFT_CENTER,
                        title,
                        chrome::bold(24.),
                        fg,
                    );
                }
                let x = Rect::from_center_size(
                    pos2(
                        r.right() - if finding || library { 40. } else { 38. },
                        r.top()
                            + if finding || library {
                                37.
                            } else {
                                header_height * 0.5
                            },
                    ),
                    vec2(34., 34.),
                );
                if dialog == Dialog::Sources
                    && self.edition.pending.is_none()
                    && self.playing.is_none()
                    && self.source_switch.is_none()
                    && !self.together.connected()
                    && matches!(
                        self.source_view,
                        SourceView::Searching | SourceView::Releases | SourceView::Failed(None)
                    )
                    && let Some(a) = self.selected.as_deref()
                    && open_local_button(ui, x, r.width())
                    && let Some(path) = pick_video()
                {
                    let video = Item::Series(a.clone(), self.ep);
                    // Invalidate any outstanding search only once a file has been chosen.
                    self.cancel_source();
                    self.play(video, path.as_os_str());
                    return;
                }
                let close_button = ui
                    .interact(x, id.with("close"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Close");
                if close_button.hovered() || close_button.has_focus() {
                    ui.painter()
                        .rect_filled(x, 5., ui.visuals().widgets.hovered.bg_fill);
                }
                chrome::icon(ui, "Close", x.center(), fg);
                close |= close_button.clicked();
                let mut left = r.left();
                if tabbed {
                    let compact = ctx.content_rect().width() <= 548.;
                    let nav = Rect::from_min_max(
                        pos2(left, top),
                        pos2(
                            left + if r.width() < 430. {
                                50.
                            } else if compact {
                                119.
                            } else {
                                155.
                            },
                            bottom,
                        ),
                    );
                    let color = if self.lib.light {
                        Color32::from_rgb(233, 229, 238)
                    } else {
                        Color32::from_rgb(28, 32, 42)
                    };
                    ui.painter().rect_filled(nav, 0, color);
                    ui.painter().vline(nav.right(), nav.y_range(), line);
                    let tabs: &[&str] = if dialog == Dialog::Settings {
                        &[
                            "App",
                            "Player",
                            "Subtitles",
                            "Account",
                            "Local files",
                            "Storage",
                            "Shortcuts",
                            "Changelog",
                        ]
                    } else {
                        &["FAQ", "Contact", "Donate"]
                    };
                    let fit_tabs = dialog == Dialog::Settings && nav.height() < 409.;
                    let inset = if short || fit_tabs { 5. } else { 20. };
                    let mut side = ui.new_child(
                        UiBuilder::new()
                            .id_salt("tabs")
                            .max_rect(nav.shrink2(vec2(if compact { 6. } else { 11. }, inset))),
                    );
                    side.set_clip_rect(nav.intersect(ui.clip_rect()));
                    let gap = if fit_tabs {
                        2.
                    } else if short {
                        3.
                    } else {
                        7.
                    };
                    let row = ((side.available_height() + gap) / tabs.len() as f32 - gap).floor();
                    side.spacing_mut().item_spacing.y = gap;
                    side.spacing_mut().interact_size.y = row.clamp(26., 40.);
                    chrome::vertical_scroll()
                        .id_salt("settings-tabs")
                        .show(&mut side, |side| {
                            let mut buttons = Vec::with_capacity(tabs.len());
                            let mut next = None;
                            for (index, &name) in tabs.iter().enumerate() {
                                let button = chrome::nav_row(side, name, self.tab == name, true);
                                if button.clicked() {
                                    next = Some(index);
                                }
                                if button.has_focus() {
                                    side.memory_mut(|m| {
                                        m.set_focus_lock_filter(
                                            button.id,
                                            egui::EventFilter {
                                                vertical_arrows: true,
                                                ..Default::default()
                                            },
                                        )
                                    });
                                    let len = tabs.len();
                                    for (key, dest) in [
                                        (egui::Key::ArrowDown, (index + 1) % len),
                                        (egui::Key::ArrowUp, (index + len - 1) % len),
                                        (egui::Key::Home, 0),
                                        (egui::Key::End, len - 1),
                                    ] {
                                        if side.input_mut(|i| {
                                            i.consume_key(egui::Modifiers::NONE, key)
                                        }) {
                                            next = Some(dest);
                                        }
                                    }
                                }
                                buttons.push(button);
                            }
                            if let Some(index) = next {
                                self.shortcuts = Default::default();
                                self.tab = tabs[index];
                                buttons[index].request_focus();
                                buttons[index].scroll_to_me(None);
                            }
                        });
                    left = nav.right();
                    ui.painter().hline(r.x_range(), bottom, line);
                    let label = ui.painter().layout_no_wrap(
                        self.updates.build_label(),
                        FontId::proportional(11.5),
                        ui.visuals().weak_text_color(),
                    );
                    ui.painter().galley(
                        pos2(
                            r.left() + 27.,
                            bottom + footer_height * 0.5 - label.size().y / 2.,
                        ),
                        label,
                        fg,
                    );
                }
                if !finding && !library && !order {
                    ui.painter().hline(r.x_range(), top, line);
                }
                let body = if editor {
                    ui.painter().text(
                        pos2(left + 28., top + 12.),
                        Align2::LEFT_CENTER,
                        "Drag shelves to change their order or move them to Hidden.",
                        FontId::proportional(12.),
                        fg,
                    );
                    Rect::from_min_max(
                        pos2(left + 28., top + 30.),
                        pos2(r.right() - 28., bottom - 22.),
                    )
                } else if finding {
                    Rect::from_min_max(
                        pos2(left + 28., r.top() + 57.),
                        pos2(r.right() - 28., bottom - 23.),
                    )
                } else if library {
                    Rect::from_min_max(pos2(left + 28., top), pos2(r.right() - 28., bottom - 15.))
                } else {
                    Rect::from_min_max(pos2(left, top), pos2(r.right(), bottom))
                };
                let mut content =
                    ui.new_child(UiBuilder::new().id_salt(("body", self.tab)).max_rect(body));
                content.set_clip_rect(body.intersect(ui.clip_rect()));
                content.spacing_mut().item_spacing = vec2(8., 8.);
                content.spacing_mut().button_padding = vec2(12., 7.);
                if tabbed || editor {
                    let bar = &mut content.spacing_mut().scroll;
                    bar.floating = true;
                    bar.floating_width = 6.;
                    bar.bar_width = 6.;
                    bar.floating_allocated_width = if editor { 0. } else { 10. };
                    bar.bar_outer_margin = 2.;
                    bar.dormant_handle_opacity = if editor { 0. } else { 1. };
                }
                let mut scroll = chrome::vertical_scroll()
                    .id_salt(self.tab)
                    .auto_shrink([false, false]);
                if tabbed {
                    scroll = scroll.scroll_bar_rect(body.shrink2(vec2(0., 12.)));
                }
                if editor {
                    scroll = scroll.id_salt((dialog, &self.page));
                }
                if finding {
                    scroll = scroll.id_salt((dialog, self.generation, source_size));
                } else if record {
                    scroll = scroll.id_salt((dialog, title));
                }
                let mut draw_contents = |ui: &mut Ui| {
                    let margin = if tabbed {
                        egui::Margin::symmetric(
                            if ctx.content_rect().width() <= 548. {
                                15
                            } else {
                                22
                            },
                            if compact_help { 14 } else { 20 },
                        )
                    } else {
                        egui::Margin::ZERO
                    };
                    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match dialog {
                            Dialog::Continuing
                            | Dialog::Finding
                            | Dialog::Resuming
                            | Dialog::SourceError
                            | Dialog::Sources => self.source_picker(ui, dialog),
                            Dialog::Help => self.help_tab(ui, compact_help),
                            Dialog::Settings => self.settings_tab(ui),
                            Dialog::Shelves => self.shelves_tab(ui),
                            Dialog::Watch => close |= self.watch_contents(ui),
                            Dialog::WatchOrder => close |= self.order_panel(ui),
                            Dialog::Batch => close |= self.batch_contents(ui),
                            Dialog::NewList => {
                                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                                ui.spacing_mut().item_spacing.y = 0.;
                                ui.add_space(1.);
                                watch::form_label(ui, "List name");
                                let edit = ui.add(chrome::input(
                                    egui::TextEdit::singleline(&mut self.new_list)
                                        .id(egui::Id::new("new list name"))
                                        .char_limit(60)
                                        .font(chrome::bold(11.))
                                        .min_size(vec2(0., 38.))
                                        .margin(egui::Margin::symmetric(12, 11))
                                        .desired_width(f32::INFINITY),
                                ));

                                if !enter && ui.memory(|m| m.focused().is_none()) {
                                    edit.request_focus();
                                }
                                let name = self.new_list.trim();
                                let allowed = !name.is_empty()
                                    && !self.list_order().iter().any(|v| {
                                        Some(v) != self.rename_list.as_ref()
                                            && v.to_lowercase() == name.to_lowercase()
                                    });
                                let label = if self.rename_list.is_some() {
                                    "Save"
                                } else {
                                    "Create"
                                };
                                ui.add_space(17.);
                                let submit = ui
                                    .horizontal(|ui| {
                                        let button = ui
                                            .add(egui::Button::new(label).min_size(vec2(66., 36.)));
                                        if !allowed && !name.is_empty() {
                                            ui.weak("A list with this name already exists.");
                                        }
                                        button.clicked() || enter
                                    })
                                    .inner;
                                if allowed && submit {
                                    if let Some(old) = &self.rename_list {
                                        self.lib.change_list(old, Some(name));
                                        if self.expanded_lists.remove(old) {
                                            self.expanded_lists.insert(name.to_owned());
                                        }
                                        self.offsets.remove(&("Lists".into(), old.clone()));
                                    } else {
                                        self.lib.lists.push(name.to_owned());
                                    }
                                    self.dirty = true;
                                    close = true;
                                } else if submit {
                                    edit.request_focus();
                                }
                            }
                        }
                    });
                };
                // The guide keeps its tabs fixed and scrolls only visible rows.
                if order {
                    draw_contents(&mut content);
                    return;
                }
                let result = scroll.show(&mut content, draw_contents);
                let content_size = result.content_size;
                if tabbed && content_size.y > body.height() {
                    for up in [true, false] {
                        let c = pos2(
                            body.right() - 5.,
                            if up {
                                body.top() + 5.
                            } else {
                                body.bottom() - 5.
                            },
                        );
                        let direction = if up { -1. } else { 1. };
                        ui.painter().add(egui::Shape::convex_polygon(
                            vec![
                                c + vec2(0., direction * 2.5),
                                c + vec2(-3., -direction * 2.),
                                c + vec2(3., -direction * 2.),
                            ],
                            ui.visuals().weak_text_color(),
                            egui::Stroke::NONE,
                        ));
                        if ui
                            .interact(
                                Rect::from_center_size(c, vec2(10., 11.)),
                                result.id.with(("scroll-arrow", up)),
                                Sense::click(),
                            )
                            .clicked()
                        {
                            let mut state = result.state;
                            state.offset.y = (state.offset.y + direction * 40.)
                                .clamp(0., content_size.y - body.height());
                            state.store(ctx, result.id);
                        }
                    }
                }
                if finding || batch {
                    let height = (content_size.y + if batch { 124. } else { 82. }).ceil();
                    ctx.data_mut(|d| d.insert_temp(source_size, height));
                    if (height.min(source_limit.y) - size.y).abs() > 1. {
                        ctx.request_discard("Fit source dialog to its contents");
                    }
                }
            });
        if close || dismiss_modal(&modal) {
            if order {
                self.close_order();
            }
            if batch {
                self.dismiss_batch();
            }
            if dialog == Dialog::Watch {
                if self.dialog == Some(dialog) && matches!(self.watch, watch::Action::Rewatch) {
                    self.edition.pending = None;
                }
                self.finish_watch_edit();
            }
            if dialog == Dialog::NewList {
                self.rename_list = None;
            }
            if finding {
                if self.source_switch.is_some() {
                    self.return_to_source();
                    return;
                }
                self.cancel_source();
                self.notice.clear();
            }
            if self.dialog == Some(dialog) {
                self.dialog = None;
            }
        }
    }

    pub(super) fn appearance(&mut self, ui: &mut Ui) {
        ui.label(egui::RichText::new("Appearance").font(chrome::bold(11.5)));
        let theme = if self.lib.system_theme {
            "Use system theme"
        } else if self.lib.light {
            "Light"
        } else {
            "Dark"
        };
        let options = ["Use system theme", "Light", "Dark"].map(|s| (s, s));
        if let Some(value) = chrome::select(
            ui,
            "Appearance",
            theme,
            chrome::bold(11.5),
            36.,
            options,
            theme,
        ) {
            self.lib.system_theme = value == "Use system theme";
            self.lib.light = value == "Light";
            self.last_light = None;
            self.dirty = true;
        }
    }

    fn settings_tab(&mut self, ui: &mut Ui) {
        match self.tab {
            "App" => {
                ui.add_space(4.);
                self.network_settings(ui);
                ui.add_space(9.);
                self.auto_updates_switch(ui);
                if switch(ui, "Show NSFW content", &mut self.lib.show_adult) {
                    self.dirty = true;
                    self.refresh_home(ui.ctx());
                    if self.catalog_id > 0 {
                        self.pageno = 1;
                        self.load_catalog(ui.ctx());
                    }
                }
                self.dirty |= switch(
                    ui,
                    "Show what I’m watching on Discord",
                    &mut self.lib.discord_presence,
                );
                self.dirty |= switch(ui, "Use compact view", &mut self.lib.compact);
                self.dirty |= switch(ui, "Show episode name", &mut self.lib.episode_names);
                self.dirty |= switch(
                    ui,
                    "Blur unwatched episode images",
                    &mut self.lib.blur_unwatched,
                );
                if switch_response(ui, "Spoiler protection", &mut self.lib.spoiler_protection)
                    .on_hover_text(
                        "Hide unwatched episode titles, descriptions and future season artwork.",
                    )
                    .changed()
                {
                    self.local_shelves.clear();
                    self.dirty = true;
                }
                if switch(ui, "Private session", &mut self.lib.private) {
                    self.playback = Default::default();
                    self.dirty = true;
                    if let Some(p) = &mut self.playing {
                        p.private |= self.lib.private;
                    }
                }
                self.dirty |= switch(
                    ui,
                    "Hide Open on AniList button",
                    &mut self.lib.hide_anilist,
                );
                self.dirty |= switch(
                    ui,
                    "Hide Open on MyAnimeList button",
                    &mut self.lib.hide_mal,
                );
                ui.add_space(11.);
                ui.separator();
                ui.add_space(12.);
                self.update_actions(ui);
            }
            "Account" => self.account_settings(ui),
            "Local files" => self.local_settings(ui),
            "Storage" => self.storage_settings(ui),
            "Shortcuts" => self.shortcut_settings(ui),
            "Player" => self.player_preferences(ui),
            "Subtitles" => self.subtitle_preferences(ui),
            "Changelog" => self.changelog_tab(ui),
            _ => {}
        }
    }
    fn help_tab(&self, ui: &mut Ui, compact: bool) {
        ui.add_space(2.);
        ui.spacing_mut().item_spacing = vec2(7., 9.);
        ui.spacing_mut().button_padding = vec2(14., 8.);
        let muted = ui.visuals().weak_text_color();
        let paragraph = |s: &str| {
            egui::RichText::new(s)
                .size(12.5)
                .line_height(Some(19.))
                .color(muted)
        };
        match self.tab {
            "Contact" => {
                ui.label(egui::RichText::new("Contact support").font(chrome::bold(15.)));
                ui.label(paragraph("Include your Nen version, the title and episode, and the steps to repeat the problem."));
                ui.horizontal_wrapped(|ui| {
                    for (i, (label, url)) in [
                        ("Discord server", "https://discord.gg/rYgwUYSNRg"),
                        ("GitHub issues", "https://github.com/may-be-gay/Nen/issues"),
                        ("Email support", "mailto:nen@crygup.com"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        link_button(ui, i, label, url);
                    }
                });
            }
            "FAQ" => {
                ui.spacing_mut().item_spacing.y = 0.;
                let gap = if compact { 9. } else { 16. };
                for (index, (question, answer)) in [
                    (
                        "Why can't I find a stream?",
                        "If no one is sharing this release, right-click the episode and choose another source.",
                    ),
                    (
                        "Do I need an AniList account?",
                        "No. Nen saves your lists and progress on this device.",
                    ),
                    (
                        "When does Nen mark an episode as watched?",
                        "When playback passes 85% of the episode. Private sessions do not save progress.",
                    ),
                    (
                        "How do I update Nen?",
                        "Open Settings, go to App and select Check for updates. You can also enable auto updates there.",
                    ),
                ].into_iter().enumerate() {
                    if index > 0 {
                        ui.add_space(gap);
                        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
                        ui.painter().hline(line.x_range(), line.center().y, ui.visuals().window_stroke);
                        ui.add_space(gap);
                    }
                    ui.label(egui::RichText::new(question).font(chrome::bold(14.)).line_height(Some(20.)));
                    ui.add_space(5.);
                    ui.label(paragraph(answer));
                }
            }
            _ => {
                ui.label(egui::RichText::new("Support Nen").font(chrome::bold(15.)));
                link_button(ui, 3, "Donate on Ko-fi", "https://ko-fi.com/crygup");
            }
        }
    }
}

fn open_local_button(ui: &mut Ui, close: Rect, available: f32) -> bool {
    let label = "Open local file";
    let compact = available < 340.;
    let width = if compact { 34. } else { 123. };
    let rect = Rect::from_min_size(
        close.min - vec2(width + 5., 0.),
        vec2(width, close.height()),
    );
    let button = ui
        .interact(rect, ui.id().with("local source"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let active = button.hovered() || button.has_focus();
    let color = if active {
        ui.painter()
            .rect_filled(rect, 5., ui.visuals().widgets.hovered.bg_fill);
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    chrome::icon(ui, "Local files", rect.left_center() + vec2(17., 0.), color);
    if compact {
        button.clone().on_hover_text(label);
    } else {
        ui.painter().text(
            rect.left_center() + vec2(32., 0.),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(12.),
            color,
        );
    }
    button.clicked()
}

fn link_button(ui: &mut Ui, index: usize, label: &str, url: &str) {
    // Upload the four monochrome masks once, only when Help is first opened.
    let key = egui::Id::new("support icons");
    let atlas = ui
        .ctx()
        .data(|d| d.get_temp::<egui::TextureHandle>(key))
        .unwrap_or_else(|| {
            let texture = chrome::icon_atlas(
                ui.ctx(),
                "Support icons",
                include_bytes!("support-icons.png"),
            );
            ui.ctx().data_mut(|d| d.insert_temp(key, texture.clone()));
            texture
        });
    let u = index as f32 / 4.;
    let icon = egui::Image::new((atlas.id(), vec2(17., 17.)))
        .uv(Rect::from_min_max(pos2(u, 0.), pos2(u + 0.25, 1.)))
        .tint(ui.visuals().text_color());
    let button = egui::Button::image_and_text(icon, label).min_size(vec2(0., 36.));
    if ui
        .add(button)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}
pub(super) fn switch(ui: &mut Ui, label: &str, value: &mut bool) -> bool {
    switch_response(ui, label, value).changed()
}

pub(super) fn switch_response(ui: &mut Ui, label: &str, value: &mut bool) -> egui::Response {
    let galley = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(11.5),
        ui.visuals().text_color(),
        (ui.available_width() - 40.).max(1.),
    );
    let width = if ui.layout().is_vertical() {
        ui.available_width()
    } else {
        40. + galley.size().x
    };
    let (r, response) =
        ui.allocate_exact_size(vec2(width, galley.size().y.max(21.2)), Sense::click());
    let mut response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *value, label)
    });
    let track = Rect::from_center_size(pos2(r.left() + 15.5, r.center().y), vec2(31., 18.));
    let accent = ui.visuals().hyperlink_color;
    let fraction = chrome::transition(ui.ctx(), response.id, *value, 0.16);
    let hover = chrome::transition(
        ui.ctx(),
        response.id.with("track-hover"),
        response.hovered() || response.has_focus(),
        0.16,
    );
    let off = if ui.visuals().dark_mode {
        Color32::from_rgb(28, 32, 42)
    } else {
        Color32::from_rgb(233, 229, 238)
    };
    let thumb = if ui.visuals().dark_mode {
        Color32::from_rgb(36, 32, 46)
    } else {
        Color32::WHITE
    };
    let off = off.lerp_to_gamma(ui.visuals().widgets.hovered.bg_fill, hover);
    let on = accent.lerp_to_gamma(ui.visuals().text_color(), 0.22 * hover);
    ui.painter().rect(
        track,
        9,
        off.lerp_to_gamma(on, fraction),
        egui::Stroke::new(
            1_f32,
            ui.visuals()
                .window_stroke
                .color
                .lerp_to_gamma(accent, fraction),
        ),
        StrokeKind::Inside,
    );
    ui.painter().circle_filled(
        pos2(track.left() + 9. + fraction * 13., r.center().y),
        6.,
        ui.visuals()
            .weak_text_color()
            .lerp_to_gamma(thumb, fraction),
    );
    ui.painter().galley(
        pos2(r.left() + 39., r.center().y - galley.size().y / 2.),
        galley,
        ui.visuals().text_color(),
    );
    response
}

#[cfg(test)]
mod source_tests {
    use super::*;

    fn app(root: &std::path::Path) -> App {
        let mut app = App::initial(
            root.to_owned(),
            File::create(root.join("test.lock")).unwrap(),
            Library::default(),
            crate::library::Profiles::read(root).unwrap(),
            0,
        );
        app.select(Anime {
            id: 21,
            title: "ONE PIECE".into(),
            episodes: 1180,
            format: "TV".into(),
            ..Default::default()
        });
        app
    }

    fn measure(app: &mut App, ctx: &Context, dialog: Dialog) -> (Rect, Vec<(String, Rect)>) {
        measure_at(app, ctx, dialog, vec2(1280., 780.))
    }

    fn measure_at(
        app: &mut App,
        ctx: &Context,
        dialog: Dialog,
        size: egui::Vec2,
    ) -> (Rect, Vec<(String, Rect)>) {
        app.dialog = Some(dialog);
        let mut output = egui::FullOutput::default();
        for _ in 0..5 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)),
                ..Default::default()
            };
            output = ctx.run(input, |ctx| app.show_dialog(ctx, dialog));
        }
        let rect = ctx
            .memory(|m| m.area_rect(egui::Id::new(("dialog", dialog))))
            .unwrap();
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    Some((
                        t.galley.text().to_owned(),
                        Rect::from_min_size(t.pos - rect.min.to_vec2(), t.galley.size()),
                    ))
                } else {
                    None
                }
            })
            .collect();
        (rect, labels)
    }

    fn click(app: &mut App, ctx: &Context, pos: egui::Pos2) {
        click_button(app, ctx, pos, egui::PointerButton::Primary)
    }

    fn click_button(app: &mut App, ctx: &Context, pos: egui::Pos2, button: egui::PointerButton) {
        for pressed in [true, false] {
            let input = egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.show_dialog(ctx, app.dialog.unwrap()));
        }
    }

    #[test]
    fn local_menu_dismissal_does_not_activate_settings_underneath() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app(tmp.path());
        let ctx = Context::default();
        chrome::fonts(&ctx);
        app.tab = "Local files";
        let (panel, labels) = measure(&mut app, &ctx, Dialog::Settings);
        let at = |name: &str| {
            panel.min
                + labels
                    .iter()
                    .find(|(s, _)| s == name)
                    .unwrap()
                    .1
                    .center()
                    .to_vec2()
        };
        let enabled = app.lib.local_enabled;
        click_button(
            &mut app,
            &ctx,
            at("Add source"),
            egui::PointerButton::Secondary,
        );
        let (_, popup) = measure(&mut app, &ctx, Dialog::Settings);
        assert!(popup.iter().any(|(s, _)| s == "Open video"));
        click(&mut app, &ctx, at("Enable local files"));
        assert!(!egui::Popup::is_any_open(&ctx));
        assert_eq!(app.dialog, Some(Dialog::Settings));
        assert_eq!(app.lib.local_enabled, enabled);
    }

    #[test]
    fn help_sections_have_distinct_headings_and_actions() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = Context::default();
        chrome::fonts(&ctx);
        app.open_dialog(Dialog::Help);
        assert_eq!(app.tab, "FAQ");
        let (panel, labels) = measure(&mut app, &ctx, Dialog::Help);
        let row = |prefix: &str| {
            labels
                .iter()
                .find(|(s, _)| s.starts_with(prefix))
                .unwrap()
                .1
        };
        let question = row("Do I need an AniList");
        let answer = row("No. Nen saves");
        assert!(question.height() > answer.height());
        assert!((4.0..=6.0).contains(&(answer.top() - question.bottom())));
        assert!(question.top() - row("If no one").bottom() >= 30.);
        assert!(row("When does Nen").top() - answer.bottom() >= 30.);
        assert!(row("Open Settings").bottom() < panel.height() - 44.);
        assert_eq!(labels.iter().filter(|(s, _)| s.ends_with('?')).count(), 4);

        let contact = panel.min + row("Contact").center().to_vec2();
        click(&mut app, &ctx, contact);
        assert_eq!(app.tab, "Contact");
        let (contact_panel, labels) = measure(&mut app, &ctx, Dialog::Help);
        assert_eq!(contact_panel, panel);
        for name in ["Discord server", "GitHub issues", "Email support"] {
            assert!(labels.iter().any(|(s, _)| s == name));
        }
        let donate = panel.min + row("Donate").center().to_vec2();
        click(&mut app, &ctx, donate);
        assert_eq!(app.tab, "Donate");
        let (donate_panel, labels) = measure(&mut app, &ctx, Dialog::Help);
        assert_eq!(donate_panel, panel);
        assert!(labels.iter().any(|(s, _)| s == "Donate on Ko-fi"));
    }

    #[test]
    fn all_faq_answers_fit_at_minimum_window_size() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = Context::default();
        chrome::fonts(&ctx);
        app.open_dialog(Dialog::Help);
        for step in [-1, 0] {
            let size = vec2(720., 480.) / chrome::scale(step);
            let (panel, labels) = measure_at(&mut app, &ctx, Dialog::Help, size);
            let (_, answer) = labels
                .iter()
                .find(|(s, _)| s.starts_with("Open Settings"))
                .unwrap();
            let (_, footer) = labels.iter().find(|(s, _)| s.starts_with("Nen ")).unwrap();
            assert!(
                answer.bottom() < footer.top() - 6.,
                "step {step}: {answer:?} {footer:?}"
            );
            assert!(answer.right() < panel.width());
        }
    }

    #[test]
    fn settings_switch_responds_across_the_row() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = Context::default();
        chrome::fonts(&ctx);
        app.tab = "App";
        let (dialog, labels) = measure(&mut app, &ctx, Dialog::Settings);
        let (_, name) = labels
            .iter()
            .find(|(s, _)| s == "Use compact view")
            .unwrap();
        let before = app.lib.compact;
        let point = pos2(dialog.right() - 60., dialog.top() + name.center().y);
        assert!(point.x > dialog.left() + name.right());
        click(&mut app, &ctx, point);
        assert_ne!(before, app.lib.compact);
    }

    #[test]
    fn outside_click_closes_panels_and_cancels_pending_sources() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = Context::default();
        chrome::fonts(&ctx);
        for dialog in [
            Dialog::Settings,
            Dialog::Help,
            Dialog::Shelves,
            Dialog::Continuing,
            Dialog::Finding,
            Dialog::Resuming,
            Dialog::Sources,
            Dialog::SourceError,
        ] {
            app.open_dialog(dialog);
            let request = app.generation;
            if dialog.is_source() {
                app.auto_source = true;
                app.waiting = Some(Instant::now());
            }
            let (rect, _) = measure(&mut app, &ctx, dialog);
            click(&mut app, &ctx, rect.min + vec2(15., 15.));
            assert!(app.dialog == Some(dialog));
            click(&mut app, &ctx, rect.right_center() + vec2(40., 0.));
            assert!(app.dialog.is_none());
            if dialog.is_source() {
                assert_ne!(app.generation, request);
                assert!(app.waiting.is_none() && !app.auto_source);
                app.tx
                    .send(Msg::Files(request, Ok(vec![(8, "late.mkv".into())])))
                    .unwrap();
                app.tick(&ctx);
                assert!(app.files.is_empty() && app.dialog.is_none() && app.playing.is_none());
            }
        }
    }

    #[test]
    fn manual_file_mismatch_and_retry_preserve_the_release_list() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = Context::default();
        app.dialog = Some(Dialog::Sources);
        app.source_view = SourceView::Inspecting("Episode pack".into());
        let generation = app.generation;
        app.tx
            .send(Msg::Files(
                generation,
                Ok(vec![(0, "ONE PIECE - 53.mkv".into())]),
            ))
            .unwrap();
        app.tick(&ctx);
        assert!(matches!(app.source_view, SourceView::Failed(Some(_))));
        assert!(app.file_choice.is_none());
        app.show_releases();
        // A late file response from the failed source must not reopen the picker.
        app.tx
            .send(Msg::Files(generation, Ok(vec![(0, "unknown.mkv".into())])))
            .unwrap();
        app.tick(&ctx);
        assert!(app.files.is_empty());
        assert!(matches!(app.source_view, SourceView::Releases));
        app.source_view = SourceView::Inspecting("Episode pack".into());
        app.tx
            .send(Msg::Files(
                app.generation,
                Ok(vec![(8, "unknown.mkv".into())]),
            ))
            .unwrap();
        app.tick(&ctx);
        assert_eq!(app.files, vec![(8, "unknown.mkv".into())]);
        assert!(app.file_choice.is_none());
        app.waiting = Some(Instant::now() - Duration::from_secs(5));
        app.tx
            .send(Msg::Files(
                app.generation,
                Err("Unexpected torrent response".into()),
            ))
            .unwrap();
        app.tick(&ctx);
        assert!(app.waiting.is_none());
        assert!(matches!(app.source_view, SourceView::Failed(Some(_))));
    }

    // Source chooser at 1280 × 780 and zoom level -0.5, with single and wrapped titles.
    #[test]
    fn manual_picker_layout() {
        let ctx = Context::default();
        chrome::fonts(&ctx);
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let title = "[Test] ONE PIECE (Season 01) East Blue [1080p][Dual Audio][Eng Sub]";
        let (rect, labels) = measure(&mut app, &ctx, Dialog::Finding);
        assert_eq!(rect.size(), vec2(658., 154.));
        assert!(!labels.iter().any(|(s, _)| s == "Open local file"));
        assert!(
            labels
                .iter()
                .any(|(s, r)| s.starts_with("Finding a source") && r.top() == 101.)
        );
        click(&mut app, &ctx, pos2(50., 50.));
        assert!(app.dialog.is_none());
        let row = Release {
            title: title.into(),
            provider: "Nyaa",
            seeds: 126,
            size: "16.4 GiB".into(),
            hash: "a".repeat(40),
            audio: catalog::sources::Audio::parse(title),
            download_id: None,
            target: None,
        };
        app.results_rel = vec![
            row.clone(),
            Release {
                title: title.repeat(2),
                ..row.clone()
            },
            row,
        ];
        app.matched_releases = 3;
        app.source_view = SourceView::Releases;
        let (rect, labels) = measure(&mut app, &ctx, Dialog::Sources);
        assert_eq!(rect.size(), vec2(658., 398.));
        assert!(
            labels
                .iter()
                .any(|(s, r)| s == "Open local file" && r.right() < 588. && r.bottom() < 68.)
        );
        let rows: Vec<_> = labels
            .iter()
            .filter(|(s, _)| s.starts_with("[Test]"))
            .map(|(_, r)| r.top())
            .collect();
        assert_eq!(rows, [179., 242., 323.]);
        let metadata: Vec<_> = labels
            .iter()
            .filter(|(s, _)| s.starts_with("Nyaa"))
            .map(|(_, r)| r.top())
            .collect();
        assert_eq!(metadata, [202., 283., 346.]);
        app.source_language = "Not specified".into();
        let (_, labels) = measure(&mut app, &ctx, Dialog::Sources);
        assert!(labels.iter().any(|(s, _)| s == "No matching sources"));
        app.source_language.clear();
        app.source_view = SourceView::Inspecting(title.into());
        app.files = vec![(8, "Episode.mkv".into())];
        let (rect, labels) = measure(&mut app, &ctx, Dialog::Sources);
        assert_eq!(rect.size(), vec2(658., 275.));
        assert!(
            labels
                .iter()
                .any(|(s, r)| s == "File for episode 1" && r.top() == 137.)
        );
        click(&mut app, &ctx, rect.min + vec2(60., 232.));
        assert!(egui::Popup::is_any_open(&ctx));
        let (rect, labels) = measure(&mut app, &ctx, Dialog::Sources);
        let file = labels
            .iter()
            .find(|(s, _)| s == "Episode.mkv")
            .expect("file option");
        click(&mut app, &ctx, file.1.center() + rect.min.to_vec2());
        assert_eq!(app.file_choice, Some(8));
        assert!(app.dialog == Some(Dialog::Sources));
        app.source_error("This source does not contain a clear match for the selected episode. Choose another source.".into());
        let (rect, labels) = measure(&mut app, &ctx, Dialog::Sources);
        assert_eq!(rect.size(), vec2(658., 216.));
        assert!(
            labels
                .iter()
                .any(|(s, _)| s == "Could not open this source")
        );
        assert!(labels.iter().any(|(s, _)| s == "Choose another source"));
        click(&mut app, &ctx, rect.min + vec2(100., 175.));
        assert!(matches!(app.source_view, SourceView::Releases));
        assert_eq!(app.matched_releases, 3);
        assert!(app.files.is_empty());
        app.dialog = Some(Dialog::Finding);
        app.source_error("No available sources.".into());
        assert!(app.dialog == Some(Dialog::SourceError));
        let (rect, labels) = measure(&mut app, &ctx, Dialog::SourceError);
        let manual = labels
            .iter()
            .find(|(s, _)| s == "Choose a source manually")
            .expect("manual fallback");
        click(&mut app, &ctx, manual.1.center() + rect.min.to_vec2());
        assert!(app.dialog == Some(Dialog::Sources));
        assert!(app.notice.is_empty());
        assert_eq!(app.results_rel.len(), 3);
        app.results_rel = vec![app.results_rel[0].clone(); 25];
        app.matched_releases = 25;
        let (rect, _) = measure(&mut app, &ctx, Dialog::Sources);
        assert_eq!(rect.size(), vec2(658., 663.));
    }
}
