use super::*;
use crate::options::Choices;
use dialogs::switch;
use egui::{RichText, vec2};

fn caption(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).font(chrome::bold(11.5)));
}
fn choices(ui: &mut Ui, label: &str, value: &mut String, options: &[(&str, &str)]) -> bool {
    caption(ui, label);
    let text = options
        .iter()
        .find(|(v, _)| *v == value)
        .map_or(value.as_str(), |(_, text)| *text);
    if let Some(new) = chrome::select(
        ui,
        label,
        text,
        chrome::bold(11.5),
        37.,
        options.iter().copied(),
        value,
    ) && new != *value
    {
        *value = new;
        return true;
    }
    false
}
const PROVIDERS: &[(&str, &str)] = &[
    ("all", "All providers"),
    ("Nyaa", "Nyaa"),
    ("Bangumi Moe", "Bangumi Moe"),
];

fn languages(subtitles: bool) -> Vec<(&'static str, &'static str)> {
    let mut items = Vec::with_capacity(catalog::sources::LANGUAGES.len() + 2);
    if subtitles {
        items.push(("off", "Off"));
    }
    items.push(("", "Use file default"));
    items.extend_from_slice(catalog::sources::LANGUAGES);
    items
}

fn language(ui: &mut Ui, label: &str, value: &mut String, subtitles: bool) -> bool {
    choices(ui, label, value, &languages(subtitles))
}

// None follows the player default. The empty language is a deliberate request
// to let the file choose, even when the player has a preferred language.
fn anime_option(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<String>,
    default: &str,
    options: &[(&str, &str)],
) -> bool {
    let name = |code: &str| {
        options
            .iter()
            .find(|&&(k, _)| code == k)
            .map(|&(_, name)| name)
    };
    let inherited = format!("Default · {}", name(default).unwrap_or(default));
    let current = value.as_deref();
    let display = current.map_or(inherited.as_str(), |code| name(code).unwrap_or(code));
    let items = std::iter::once((None, inherited.as_str()))
        .chain(options.iter().map(|&(key, text)| (Some(key), text)));
    caption(ui, label);
    if let Some(selected) =
        chrome::select_value(ui, label, display, chrome::bold(11.5), 37., items, current)
    {
        // Re-selecting a preferred language also clears a track chosen in the player.
        *value = selected.map(str::to_owned);
        return true;
    }
    false
}

fn group_field(ui: &mut Ui, label: &str, groups: &mut String) -> bool {
    caption(ui, label);
    let hint = RichText::new("Group names").color(ui.visuals().text_color().gamma_multiply(0.58));
    ui.add(chrome::input(
        egui::TextEdit::singleline(groups)
            .char_limit(512)
            .margin(egui::Margin::symmetric(11, 10))
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    ))
    .changed()
}

fn paired_settings(
    ui: &mut Ui,
    left: impl FnOnce(&mut Ui) -> bool,
    right: impl FnOnce(&mut Ui) -> bool,
) -> (bool, bool) {
    if ui.available_width() >= 392. {
        ui.columns(2, |cols| (left(&mut cols[0]), right(&mut cols[1])))
    } else {
        (left(ui), right(ui))
    }
}

impl App {
    pub(super) fn player_preferences(&mut self, ui: &mut Ui) {
        ui.add_space(4.);
        ui.spacing_mut().item_spacing = vec2(17., 6.);
        ui.columns(2, |cols| {
            if language(&mut cols[0], "Preferred audio", &mut self.lib.audio, false) {
                self.lib.player.global.audio = None;
                self.playback.audio = None;
                self.dirty = true;
            }
            self.subtitle_language(&mut cols[1], "Preferred subtitles");
        });
        ui.add_space(20.);
        let mut mode = if self.lib.manual_source {
            "manual"
        } else {
            "auto"
        }
        .to_owned();
        if choices(
            ui,
            "Choose a source",
            &mut mode,
            &[
                ("auto", "Find the best source automatically"),
                ("manual", "Always let me choose"),
            ],
        ) {
            self.lib.manual_source = mode == "manual";
            self.dirty = true;
        }
        ui.add_space(11.);
        caption(ui, "Preferred quality");
        ui.add_space(11.);
        let text = self
            .lib
            .qualities
            .iter()
            .map(|q| format!("{q}p"))
            .collect::<Vec<_>>()
            .join(", ");
        let id = ui.id().with("quality choices");
        let mut open = self.quality_open;
        let header =
            egui::Rect::from_min_size(ui.next_widget_position(), vec2(ui.available_width(), 39.));
        let response = ui
            .interact(header, id, egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, &text)
        });
        if response.clicked() {
            open = !open;
            self.quality_open = open;
        }
        let fraction = chrome::transition(ui.ctx(), id.with("expand"), open, 0.18);
        let (_, panel) = ui.allocate_space(header.size() + vec2(0., 112. * fraction));
        let style = ui.style().interact(&response);
        ui.painter().rect(
            panel,
            4.,
            ui.visuals().panel_fill,
            style.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let mid = header.left_center();
        let arrow = egui::emath::Rot2::from_angle(fraction * std::f32::consts::FRAC_PI_2);
        ui.painter().add(egui::Shape::line(
            [vec2(-2., -4.), vec2(2., 0.), vec2(-2., 4.)]
                .map(|v| mid + vec2(15., 0.) + arrow * v)
                .to_vec(),
            egui::Stroke::new(1_f32, ui.visuals().text_color()),
        ));
        ui.painter().text(
            mid + vec2(28., 0.),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(12.5),
            ui.visuals().text_color(),
        );
        if fraction > 0. {
            let clip = panel.intersect(ui.clip_rect());
            let width = (panel.width() - 28.) * 0.5;
            for (index, q) in [2160, 1440, 1080, 720, 480, 360].into_iter().enumerate() {
                let pos = header.left_bottom()
                    + vec2(
                        14. + width * (index % 2) as f32,
                        7. + 34.5 * (index / 2) as f32,
                    );
                let mut cell = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt((id, q))
                        .max_rect(egui::Rect::from_min_size(pos, vec2(width, 21.))),
                );
                cell.set_clip_rect(clip);
                let mut enabled = self.lib.qualities.contains(&q);
                let label = if q == 2160 {
                    "2160p (4K)".to_owned()
                } else {
                    format!("{q}p")
                };
                if switch(&mut cell, &label, &mut enabled) {
                    if enabled {
                        self.lib.qualities.push(q);
                        self.lib.qualities.sort_unstable_by(|a, b| b.cmp(a));
                    } else if self.lib.qualities.len() > 1 {
                        self.lib.qualities.retain(|v| *v != q);
                    } else {
                        self.notice = "Select at least one quality.".into();
                    }
                    self.dirty = true;
                }
            }
        }
        ui.add_space(2.);
        let l = &mut self.lib;
        for (name, v) in [
            ("Auto play next episode", &mut l.auto_next),
            ("Automatically skip intros and outros", &mut l.skip_themes),
            ("Automatically skip recaps", &mut l.skip_recaps),
            (
                "Prepare next episode when current episode is complete",
                &mut l.prepare_next,
            ),
            ("Hide videos with 0 seeders", &mut l.hide_zero_seeds),
            ("Show playback speed slider", &mut l.speed_slider),
        ] {
            self.dirty |= switch(ui, name, v);
        }
        ui.add_space(10.);
        self.dirty |= stepper(
            ui,
            "Arrow key seek interval",
            &mut l.seek_seconds,
            1,
            60,
            1,
            " s",
        );
        ui.add_space(6.);
        self.dirty |= stepper(
            ui,
            "Rewind on resume",
            &mut l.player.resume_seconds,
            0,
            60,
            1,
            " s",
        );
        ui.label(
            RichText::new("Set to 0 to resume at the saved position.")
                .weak()
                .size(11.5),
        );
        ui.add_space(8.);
        self.preference_scope(ui);
        ui.separator();
        ui.label(RichText::new("Sources").font(chrome::bold(14.)));
        self.dirty |= switch(
            ui,
            "Automatically recover stalled streams",
            &mut self.lib.player.recovery,
        );
        if self.lib.player.recovery {
            let mut n = self.lib.player.stall_interval();
            if stepper(ui, "Retry after", &mut n, 10, 120, 5, " s") {
                self.lib.player.stall_seconds = n;
                self.dirty = true;
            }
        }
        self.dirty |= choices(
            ui,
            "Source provider",
            &mut self.lib.source_provider,
            PROVIDERS,
        );
        self.dirty |= group_field(
            ui,
            "Preferred release groups",
            &mut self.lib.player.global.groups,
        );
        self.dirty |= group_field(
            ui,
            "Excluded release groups",
            &mut self.lib.player.blocked_groups,
        );
        ui.label(
            RichText::new("Separate group names with commas. Put your preferred group first.")
                .weak()
                .size(11.5),
        );
        if !self.lib.player.reported.is_empty() {
            ui.collapsing("Wrong episode reports", |ui| {
                ui.label(
                    RichText::new(
                        "Reports stay in this profile. Restore a source to allow it again.",
                    )
                    .weak(),
                );
                let mut restore = None;
                for (&id, episodes) in &self.lib.player.reported {
                    for (&ep, hashes) in episodes {
                        for hash in hashes {
                            let name = self
                                .lib
                                .entries
                                .get(&id)
                                .map(|e| e.anime.title.clone())
                                .unwrap_or_else(|| format!("Title {id}"));
                            ui.horizontal(|ui| {
                                if ui.button("Restore").clicked() {
                                    restore = Some((id, ep, hash.clone()));
                                }
                                ui.vertical(|ui| {
                                    ui.label(format!("{name} · Episode {ep}"));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                self.lib
                                                    .player
                                                    .release_names
                                                    .get(hash)
                                                    .unwrap_or(hash),
                                            )
                                            .weak()
                                            .size(11.),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                        }
                    }
                }
                if let Some((id, ep, hash)) = restore
                    && let Some(rows) = self.lib.player.reported.get_mut(&id)
                {
                    if let Some(hashes) = rows.get_mut(&ep) {
                        hashes.remove(&hash);
                    }
                    rows.retain(|_, h| !h.is_empty());
                    if rows.is_empty() {
                        self.lib.player.reported.remove(&id);
                    }
                    self.dirty = true;
                }
            });
        }
    }
    fn preference_scope(&mut self, ui: &mut Ui) {
        let mut mode = if self.lib.scoped() {
            "series"
        } else {
            "global"
        }
        .to_owned();
        if choices(
            ui,
            "Remember playback preferences",
            &mut mode,
            &[("global", "Global"), ("series", "Per anime")],
        ) {
            self.lib.player.per_anime = Some(mode == "series");
            self.dirty = true;
        }
        ui.label(
            RichText::new("Anime settings on a title’s page take priority.")
                .size(11.5)
                .weak(),
        );
    }

    pub(super) fn series_preferences(&mut self, ui: &mut Ui, id: u64, series: bool, filler: bool) {
        let mut audio = self.lib.anime_audio(id).map(str::to_owned);
        let local = self.lib.anime_choices(id);
        let can_reset = local.is_some() || audio.is_some() || self.lib.skip_filler.contains(&id);
        let mut settings = local.cloned().unwrap_or_default();
        ui.spacing_mut().item_spacing = vec2(16., 6.);
        let reset = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                for tab in ["Playback", "Subtitles"] {
                    if chrome::tab(ui, tab, self.tab == tab) {
                        self.tab = tab;
                    }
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
            })
            .inner;
        if reset {
            self.lib.reset_anime_choices(id);
            self.dirty = true;
            settings = Choices::default();
            audio = None;
        }
        ui.add_space(7.);
        let changed = if self.tab == "Subtitles" {
            self.anime_subtitles(ui, &mut settings)
        } else {
            self.anime_playback(ui, id, series, filler, &mut settings, &mut audio)
        };
        if changed {
            self.lib.set_anime_choices(id, settings, audio);
            self.dirty = true;
        }
    }

    fn anime_playback(
        &mut self,
        ui: &mut Ui,
        id: u64,
        series: bool,
        filler: bool,
        settings: &mut Choices,
        audio: &mut Option<String>,
    ) -> bool {
        let (audio_changed, sub_changed) = paired_settings(
            ui,
            |ui| {
                anime_option(
                    ui,
                    "Preferred audio",
                    audio,
                    &self.lib.audio,
                    &languages(false),
                )
            },
            |ui| {
                anime_option(
                    ui,
                    "Preferred subtitles",
                    &mut settings.subtitle_language,
                    &self.lib.subtitle_language,
                    &languages(true),
                )
            },
        );
        if audio_changed {
            settings.audio = None;
        }
        if sub_changed {
            settings.subtitle = None;
        }
        ui.add_space(9.);
        let (source_changed, groups_changed) = paired_settings(
            ui,
            |ui| {
                anime_option(
                    ui,
                    "Source provider",
                    &mut settings.provider,
                    &self.lib.source_provider,
                    PROVIDERS,
                )
            },
            |ui| group_field(ui, "Preferred release groups", &mut settings.groups),
        );
        ui.add_space(8.);
        ui.separator();
        ui.add_space(6.);
        let mut speed = (settings
            .speed
            .or(self.lib.player.global.speed)
            .unwrap_or(1.)
            * 100.)
            .round()
            .clamp(25., 10000.) as u16;
        let (speed_changed, skip_changed) = paired_settings(
            ui,
            |ui| stepper(ui, "Playback speed", &mut speed, 25, 10000, 5, "%"),
            |ui| {
                if !series {
                    return false;
                }
                if filler {
                    self.filler_toggle(ui, id);
                }
                let mut themes = settings.skip_themes.unwrap_or(self.lib.skip_themes);
                let mut recaps = settings.skip_recaps.unwrap_or(self.lib.skip_recaps);
                let intros = switch(ui, "Skip intros and outros", &mut themes);
                let recap = switch(ui, "Skip recaps", &mut recaps);
                if intros {
                    settings.skip_themes = Some(themes);
                }
                if recap {
                    settings.skip_recaps = Some(recaps);
                }
                intros || recap
            },
        );
        if speed_changed {
            settings.speed = Some(speed as f64 / 100.);
        }
        audio_changed
            || sub_changed
            || source_changed
            || groups_changed
            || speed_changed
            || skip_changed
    }

    fn anime_subtitles(&self, ui: &mut Ui, settings: &mut Choices) -> bool {
        let mut size = settings.size.unwrap_or_else(|| self.lib.subtitle_percent());
        let mut pos = u16::from(
            settings
                .position
                .unwrap_or(self.lib.subtitle_position)
                .min(100),
        );
        let mut delay = settings
            .delay
            .unwrap_or(self.lib.subtitle_delay)
            .clamp(-3600., 3600.);
        let mut text = settings.colour.unwrap_or(self.lib.subtitle_colour);
        let mut outline = settings.outline.unwrap_or(self.lib.subtitle_outline);
        let mut shadow = settings.shadow.unwrap_or(self.lib.subtitle_shadow);
        let mut changed = false;
        let gap = ((ui.available_width() - 3. * 140.) / 2.).floor().max(12.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 12.);
            if stepper(ui, "Size", &mut size, 50, 250, 5, "%") {
                changed |= settings.adjust("size", size.into());
            }
            if stepper(ui, "Vertical position", &mut pos, 0, 100, 1, "%") {
                changed |= settings.adjust("position", pos.into());
            }
            let offset = step_buttons(
                ui,
                "Subtitle delay",
                format!("{delay:.1} s"),
                delay > -3600.,
                delay < 3600.,
            );
            if offset != 0 {
                delay = (delay + f64::from(offset) * 0.1).clamp(-3600., 3600.);
                changed |= settings.adjust("delay", delay);
            }
        });
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 12.);
            if colour(ui, "Colour", &mut text) {
                settings.colour = Some(text);
                changed = true;
            }
            if colour(ui, "Outline colour", &mut outline) {
                settings.outline = Some(outline);
                changed = true;
            }
            ui.vertical(|ui| {
                ui.set_width(140.);
                ui.add_space(33.);
                if switch(ui, "Drop shadow", &mut shadow) {
                    settings.shadow = Some(shadow);
                    changed = true;
                }
            });
        });
        ui.add_space(13.);
        subtitle_preview(ui, size, pos, text, outline, shadow);
        changed
    }

    fn subtitle_language(&mut self, ui: &mut Ui, label: &str) {
        if language(ui, label, &mut self.lib.subtitle_language, true) {
            self.playback.subtitle = None;
            self.lib.player.global.subtitle = None;
            self.dirty = true;
        }
    }
    pub(super) fn subtitle_preferences(&mut self, ui: &mut Ui) {
        ui.add_space(4.);
        self.subtitle_language(ui, "Preferred subtitle language");
        ui.add_space(25.);
        ui.with_layout(
            if ui.available_width() < 302. {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                egui::Layout::left_to_right(egui::Align::Min)
            },
            |ui| {
                ui.spacing_mut().item_spacing.x = 22.;
                let mut size = self.lib.subtitle_percent();
                if stepper(ui, "Size", &mut size, 50, 250, 5, "%") {
                    self.lib.subtitle_scale = Some(size);
                    self.dirty = true;
                }
                let mut pos = self.lib.subtitle_position.min(100).into();
                if stepper(ui, "Vertical position", &mut pos, 0, 100, 1, "%") {
                    self.lib.subtitle_position = pos as u8;
                    self.dirty = true;
                }
            },
        );
        ui.add_space(7.);
        ui.with_layout(
            if ui.available_width() < 302. {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                egui::Layout::left_to_right(egui::Align::Min)
            },
            |ui| {
                ui.spacing_mut().item_spacing.x = 22.;
                self.dirty |= colour(ui, "Colour", &mut self.lib.subtitle_colour);
                self.dirty |= colour(ui, "Outline colour", &mut self.lib.subtitle_outline);
            },
        );
        ui.add_space(2.);
        self.dirty |= switch(ui, "Drop shadow", &mut self.lib.subtitle_shadow);
    }
}
fn stepper(
    ui: &mut Ui,
    label: &str,
    value: &mut u16,
    min: u16,
    max: u16,
    step: u16,
    unit: &str,
) -> bool {
    let old = *value;
    match step_buttons(
        ui,
        label,
        format!("{value}{unit}"),
        *value > min,
        *value < max,
    ) {
        -1 => *value = value.saturating_sub(step).max(min),
        1 => *value = value.saturating_add(step).min(max),
        _ => {}
    }
    old != *value
}

fn step_buttons(ui: &mut Ui, label: &str, text: String, decrease: bool, increase: bool) -> i8 {
    let mut change = 0;
    ui.vertical(|ui| {
        ui.set_width(140.);
        caption(ui, label);
        let (r, _) = ui.allocate_exact_size(vec2(140., 32.), egui::Sense::hover());
        ui.painter().rect_filled(r, 16, ui.visuals().panel_fill);
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            text,
            chrome::bold(11.),
            ui.visuals().text_color(),
        );
        for (left, text) in [(true, "−"), (false, "+")] {
            let rect = egui::Rect::from_min_size(
                if left {
                    r.min
                } else {
                    r.right_top() - vec2(32., 0.)
                },
                vec2(32., 32.),
            );
            let enabled = if left { decrease } else { increase };
            let response = ui.interact(
                rect,
                ui.make_persistent_id((label, left)),
                if enabled {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            let amount = chrome::transition(
                ui.ctx(),
                response.id.with("over"),
                enabled && response.hovered(),
                0.16,
            );
            let visuals = ui.visuals();
            let colour = visuals
                .widgets
                .hovered
                .bg_fill
                .lerp_to_gamma(visuals.hyperlink_color, amount);
            let intensity = if enabled { 1. } else { 0.45 };
            let ink = if visuals.dark_mode {
                Color32::from_rgb(36, 32, 46)
            } else {
                Color32::WHITE
            };
            ui.painter()
                .circle_filled(rect.center(), 16., colour.gamma_multiply(intensity));
            let stroke = egui::Stroke::new(
                1_f32,
                visuals
                    .text_color()
                    .lerp_to_gamma(ink, amount)
                    .gamma_multiply(intensity),
            );
            for v in [vec2(4.5, 0.), vec2(0., 4.5)] {
                ui.painter()
                    .line_segment([rect.center() - v, rect.center() + v], stroke);
                if left {
                    break;
                }
            }
            if !enabled {
                continue;
            }
            let name = format!("{label} {text}");
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(name)
                .clicked()
            {
                change = if left { -1 } else { 1 };
            }
        }
    });
    change
}

fn subtitle_preview(
    ui: &mut Ui,
    size: u16,
    position: u16,
    text: [u8; 3],
    outline: [u8; 3],
    shadow: bool,
) {
    let (panel, _) = ui.allocate_exact_size(vec2(ui.available_width(), 76.), egui::Sense::hover());
    let paint = ui.painter().with_clip_rect(panel);
    paint.rect_filled(panel, 4., Color32::from_rgb(28, 32, 42));
    let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    let bounds = panel.shrink(6.);
    let font_size = (15. * size.clamp(50, 250) as f32 / 100.).min(bounds.width() / 8.);
    let label = paint.layout_no_wrap(
        "Subtitle preview".to_owned(),
        egui::FontId::proportional(font_size),
        rgb(text),
    );
    let origin = egui::pos2(
        panel.center().x - label.size().x / 2.,
        bounds.top() + (bounds.height() - label.size().y) * (1. - position as f32 / 100.),
    );
    if shadow {
        paint.galley_with_override_text_color(origin + vec2(2., 2.), label.clone(), Color32::BLACK);
    }
    for shift in [vec2(0., -1.), vec2(0., 1.), vec2(1., 0.), vec2(-1., 0.)] {
        paint.galley_with_override_text_color(origin + shift, label.clone(), rgb(outline));
    }
    paint.galley(origin, label, rgb(text));
}

fn colour(ui: &mut Ui, label: &str, value: &mut [u8; 3]) -> bool {
    let old = *value;
    ui.vertical(|ui| {
        ui.set_width(140.);
        caption(ui, label);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.spacing_mut().interact_size = vec2(32., 32.);
            swatch(ui, label, value);
            let id = ui.id().with(label);
            let current = format!("#{:02x}{:02x}{:02x}", value[0], value[1], value[2]);
            let mut text = if ui.memory(|m| m.has_focus(id)) {
                ui.data(|d| d.get_temp::<String>(id)).unwrap_or(current)
            } else {
                current
            };
            let response = ui.add_sized(
                [100., 32.],
                chrome::input(
                    egui::TextEdit::singleline(&mut text)
                        .font(egui::FontId::monospace(11.))
                        .vertical_align(egui::Align::Center)
                        .id(id)
                        .char_limit(7),
                ),
            );
            if response.changed() {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
                if let Some(c) = parse_colour(&text) {
                    *value = c;
                }
            }
            if !response.has_focus() {
                ui.data_mut(|d| d.remove::<String>(id));
            }
        });
    });
    old != *value
}

fn parse_colour(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn swatch(ui: &mut Ui, name: &str, value: &mut [u8; 3]) {
    use egui::{Align2, Pos2, Sense, Stroke, StrokeKind, ecolor::Hsva};
    let (r, button) = ui.allocate_exact_size(vec2(32., 32.), Sense::click());
    let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, true, name));
    ui.painter().rect(
        r,
        4.,
        Color32::from_rgb(value[0], value[1], value[2]),
        ui.visuals().window_stroke,
        StrokeKind::Inside,
    );
    let height =
        (r.top().max(ui.ctx().content_rect().bottom() - r.bottom()) - 116.).clamp(52., 142.);
    egui::Popup::menu(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .layout(egui::Layout::top_down(egui::Align::Min))
        .frame(
            egui::Frame::popup(ui.style())
                .inner_margin(10)
                .corner_radius(5),
        )
        .show(|ui| {
            ui.set_width(222.);
            ui.spacing_mut().item_spacing = vec2(6., 10.);
            let id = button.id.with("hsv");
            // Work in display RGB, like the colour field, and remember hue even at black.
            let mut hsv = ui
                .data(|d| d.get_temp::<([u8; 3], Hsva)>(id))
                .filter(|(rgb, _)| rgb == value)
                .map(|(_, hsv)| hsv)
                .unwrap_or_else(|| Hsva::from_rgb(value.map(|v| f32::from(v) / 255.)));
            let rgb = |h: Hsva| h.to_rgb().map(|v| (v * 255.).round() as u8);
            let (pad, sv) = ui.allocate_exact_size(vec2(222., height), Sense::click_and_drag());
            let (strip, hue) = ui.allocate_exact_size(vec2(222., 14.), Sense::click_and_drag());
            if let Some(p) = hue.interact_pointer_pos() {
                hsv.h = ((p.x - strip.left()) / strip.width()).clamp(0., 1.);
            }
            if let Some(p) = sv.interact_pointer_pos() {
                hsv.s = ((p.x - pad.left()) / pad.width()).clamp(0., 1.);
                hsv.v = ((pad.bottom() - p.y) / pad.height()).clamp(0., 1.);
            }
            let mut mesh = egui::Mesh::default();
            let mut gradient = |r: egui::Rect, colors: [Color32; 4]| {
                let n = mesh.vertices.len() as u32;
                for (p, c) in [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ]
                .into_iter()
                .zip(colors)
                {
                    mesh.colored_vertex(p, c);
                }
                mesh.add_triangle(n, n + 1, n + 2);
                mesh.add_triangle(n, n + 2, n + 3);
            };
            let full = |h: f32| {
                let [r, g, b] = rgb(Hsva::new(h, 1., 1., 1.));
                Color32::from_rgb(r, g, b)
            };
            let white = Color32::WHITE;
            let clear = Color32::TRANSPARENT;
            gradient(pad, [white, full(hsv.h), full(hsv.h), white]);
            gradient(pad, [clear, clear, Color32::BLACK, Color32::BLACK]);
            for i in 0..6 {
                let x = i as f32;
                let a = full(x / 6.);
                let b = full((x + 1.) / 6.);
                gradient(
                    egui::Rect::from_min_size(strip.min + vec2(x * 37., 0.), vec2(37., 14.)),
                    [a, b, b, a],
                );
            }
            ui.painter().add(mesh);
            for p in [
                pad.min + vec2(hsv.s * pad.width(), (1. - hsv.v) * pad.height()),
                Pos2::new(strip.left() + hsv.h * strip.width(), strip.center().y),
            ] {
                ui.painter()
                    .circle_stroke(p, 5., Stroke::new(3_f32, Color32::BLACK));
                ui.painter()
                    .circle_stroke(p, 5., Stroke::new(1.5_f32, white));
            }
            *value = rgb(hsv);
            ui.data_mut(|d| d.insert_temp(id, (*value, hsv)));
            ui.horizontal(|ui| {
                for (i, channel) in ["R", "G", "B"].into_iter().enumerate() {
                    let id = id.with(channel);
                    let mut text = ui
                        .data(|d| d.get_temp::<String>(id))
                        .unwrap_or_else(|| value[i].to_string());
                    let field = ui.add_sized(
                        [70., 28.],
                        chrome::input(
                            egui::TextEdit::singleline(&mut text)
                                .id(id)
                                .char_limit(3)
                                .horizontal_align(egui::Align::Center)
                                .vertical_align(egui::Align::Center),
                        ),
                    );
                    if field.changed() {
                        if let Ok(n) = text.parse::<u8>() {
                            value[i] = n;
                        }
                        ui.data_mut(|d| d.insert_temp(id, text));
                    }
                    if !field.has_focus() {
                        ui.data_mut(|d| d.remove::<String>(id));
                    }
                    ui.painter().text(
                        field.rect.center_bottom() + vec2(0., 3.),
                        Align2::CENTER_TOP,
                        channel,
                        chrome::bold(10.),
                        ui.visuals().weak_text_color(),
                    );
                }
            });
            ui.add_space(12.);
        });
}

#[test]
fn subtitle_colour_field_supports_optional_hash_and_rejects_invalid_digits() {
    for text in ["#30A0ff", "30a0FF"] {
        assert_eq!(parse_colour(text), Some([48, 160, 255]));
    }
    for text in ["##ab1234", "#fff", "12345z", "+12345", "ß1234"] {
        assert_eq!(parse_colour(text), None);
    }
}

#[test]
#[ignore = "Uses ffmpeg and bundled mpv in a hidden Windows test window."]
fn anime_settings_select_real_tracks_across_episodes_and_titles() {
    use crate::app::edition::tests::{live_player, player_properties, wait_for};
    let root = tempfile::tempdir().unwrap();
    let (_window, ctx, mut app) = live_player(root.path(), 21);
    let clip = root.path().join("tracks.mkv");
    let captions = root.path().join("captions.srt");
    fs::write(&captions, "1\n00:00:00,000 --> 00:00:29,000\nSample\n").unwrap();
    // The default audio is Japanese. Both audio tracks contain only silence.
    assert!(
        catalog::command("ffmpeg.exe")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=teal:s=320x180:r=12",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=24000:cl=mono",
                "-i"
            ])
            .arg(captions)
            .args([
                "-t",
                "30",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "1:a",
                "-map",
                "2:s",
                "-metadata:s:a:0",
                "language=jpn",
                "-metadata:s:a:1",
                "language=eng",
                "-metadata:s:s:0",
                "language=eng",
                "-disposition:a:0",
                "default",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-c:s",
                "srt"
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success()
    );
    app.lib.player.global.audio = Some(r#"{"lang":"Japanese","kind":"full","index":1}"#.into());
    app.lib.player.global.subtitle = Some("off".into());
    app.lib.set_anime_choices(
        21,
        Choices {
            speed: Some(1.25),
            subtitle_language: Some("eng".into()),
            delay: Some(-0.3),
            size: Some(120),
            position: Some(10),
            colour: Some([40, 110, 210]),
            outline: Some([20, 10, 5]),
            shadow: Some(false),
            skip_themes: Some(true),
            skip_recaps: Some(true),
            ..Default::default()
        },
        Some("eng".into()),
    );
    let profile = root.path().join("settings.json");
    app.lib.save(&profile).unwrap();
    app.lib = Library::read(&profile).unwrap();
    for (id, episode) in [(21, 1), (21, 2), (269, 1)] {
        let a = Anime {
            id,
            format: "TV".into(),
            episodes: 12,
            ..Default::default()
        };
        app.select(a.clone());
        app.play(Item::Series(a, episode), clip.as_os_str());
        wait_for(&mut app, &ctx, "local dual audio", |a| {
            a.playing
                .as_ref()
                .is_some_and(|p| p.video_ready && p.window_ready && p.position > 0.2)
        });
        let properties = player_properties(
            app.playing.as_ref().unwrap(),
            &[
                "aid",
                "sid",
                "speed",
                "sub-scale",
                "sub-pos",
                "sub-delay",
                "sub-color",
                "sub-border-color",
                "sub-shadow-offset",
                "current-tracks/audio/lang",
                "current-tracks/sub/lang",
                "options/script-opts",
            ],
        );
        println!("Title {id} episode {episode} {properties}");
        if id == 21 {
            assert_eq!(properties["aid"], 2);
            assert_eq!(properties["sid"], 1);
            assert_eq!(properties["current-tracks/audio/lang"], "eng");
            assert_eq!(properties["current-tracks/sub/lang"], "eng");
            assert_eq!(properties["speed"], 1.25);
            assert_eq!(properties["sub-pos"], 90.);
            assert_eq!(properties["sub-scale"], 1.2);
            assert_eq!(properties["sub-delay"], -0.3);
            assert_eq!(properties["sub-shadow-offset"], 0.);
            assert_eq!(properties["sub-color"], "#FF286ED2");
            assert_eq!(properties["sub-border-color"], "#FF140A05");
            assert_eq!(properties["options/script-opts"]["nen-skip_themes"], "true");
            assert_eq!(properties["options/script-opts"]["nen-skip_recaps"], "true");
        } else {
            assert_eq!(properties["aid"], 1);
            assert_eq!(properties["current-tracks/audio/lang"], "jpn");
            assert!(properties["current-tracks/sub/lang"].is_null());
            assert_eq!(properties["speed"], 1.);
            assert_eq!(properties["sub-pos"], 95.);
            assert_eq!(properties["sub-scale"], 1.);
            assert_eq!(
                properties["options/script-opts"]["nen-skip_themes"],
                "false"
            );
            assert_eq!(
                properties["options/script-opts"]["nen-skip_recaps"],
                "false"
            );
        }
        app.stop();
    }
}
