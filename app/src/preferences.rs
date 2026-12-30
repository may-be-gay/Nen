use super::*;
use crate::options::Choices;
use dialogs::switch;
use egui::{RichText, vec2};
use settings_search::anchor;

const STEP_WIDTH: f32 = 140.;

fn step_row(ui: &mut Ui, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        let gap = if ui.available_width() < 380. { 8. } else { 17. };
        ui.spacing_mut().item_spacing = vec2(gap, 6.);
        controls(ui);
    });
}

fn step_width(ui: &Ui) -> f32 {
    if ui.layout().main_wrap() {
        ((ui.max_rect().width() - 2. * ui.spacing().item_spacing.x) / 3.)
            .floor()
            .clamp(108., 180.)
    } else {
        STEP_WIDTH
    }
}

fn caption(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).font(chrome::bold(11.5)));
}
pub(super) fn episode_field(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    caption(ui, label);
    let r = ui.add(chrome::input(
        egui::TextEdit::singleline(value)
            .id_salt(label)
            .char_limit(6)
            .desired_width(f32::INFINITY)
            .min_size(vec2(0., 37.))
            .vertical_align(egui::Align::Center)
            .margin(egui::Margin::symmetric(11, 9)),
    ));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, label));
    r.changed()
}

fn section(ui: &mut Ui, name: &str) {
    ui.add_space(8.);
    ui.separator();
    ui.add_space(6.);
    panels::heading(ui, name);
    ui.add_space(3.);
}

fn options(ui: &mut Ui, items: &mut [(&str, &str, &mut bool, &str)]) -> bool {
    let mut changed = false;
    let columns = if ui.available_width() >= 430. { 2 } else { 1 };
    for row in items.chunks_mut(columns) {
        ui.columns(columns, |cols| {
            for (col, (key, label, value, help)) in cols.iter_mut().zip(row) {
                anchor(col, key);
                let button = dialogs::switch_response(col, label, value);
                changed |= button.changed();
                if !help.is_empty() {
                    button.on_hover_text(*help);
                }
            }
        });
    }
    changed
}

fn quality_options(ui: &mut Ui, qualities: &mut Vec<u16>) -> bool {
    let resolutions = [
        (2160, "4K"),
        (1440, "1440p"),
        (1080, "1080p"),
        (720, "720p"),
        (480, "480p"),
        (360, "360p"),
    ];
    let columns = if ui.available_width() >= 420. { 6 } else { 3 };
    let mut changed = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        for row in resolutions.chunks(columns) {
            ui.columns(columns, |cols| {
                for (col, &(q, label)) in cols.iter_mut().zip(row) {
                    let mut checked = qualities.contains(&q);
                    let only = checked && qualities.len() == 1;
                    let v = col.visuals_mut();
                    let bg = v.text_edit_bg_color();
                    let accent = v.hyperlink_color;
                    v.widgets.inactive.bg_fill = bg;
                    if checked {
                        let ink = v.text_color();
                        for style in [
                            &mut v.widgets.inactive,
                            &mut v.widgets.hovered,
                            &mut v.widgets.active,
                        ] {
                            style.bg_fill = accent;
                            style.bg_stroke = egui::Stroke::NONE;
                            style.fg_stroke = egui::Stroke::new(1.6_f32, bg);
                        }
                        v.widgets.hovered.bg_fill = accent.lerp_to_gamma(ink, 0.25);
                    }
                    let response = col
                        .add_enabled(
                            !only,
                            egui::Checkbox::new(&mut checked, RichText::new(label).size(11.5)),
                        )
                        .on_disabled_hover_text("Select another quality first.");
                    if response.changed() {
                        if checked {
                            qualities.push(q);
                            qualities.sort_unstable_by(|a, b| b.cmp(a));
                        } else {
                            qualities.retain(|v| *v != q);
                        }
                        changed = true;
                    }
                    if q == 2160 {
                        response.on_hover_text("2160p");
                    }
                }
            });
        }
    });
    changed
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
    .on_hover_text("Separate group names with commas.")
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
        let lib = &mut self.lib;
        let (audio, sound) = paired_settings(
            ui,
            |ui| {
                anchor(ui, "audio");
                language(ui, "Preferred audio", &mut lib.audio, false)
            },
            |ui| {
                ui.add_space(4.);
                options(
                    ui,
                    &mut [
                        (
                            "description",
                            "Audio description",
                            &mut lib.player.audio_description,
                            "Use a narrated audio track when available.",
                        ),
                        (
                            "night",
                            "Night mode",
                            &mut lib.player.night_mode,
                            "Reduce the difference between loud and quiet sounds.",
                        ),
                    ],
                )
            },
        );
        if audio {
            lib.player.global.audio = None;
            self.playback.audio = None;
        }
        self.dirty |= audio || sound;

        section(ui, "Playback");
        let mut scope = lib.scoped();
        self.dirty |= options(
            ui,
            &mut [
                ("auto", "Autoplay next episode", &mut lib.auto_next, ""),
                (
                    "prepare",
                    "Prepare next episode",
                    &mut lib.prepare_next,
                    "Find the next episode in advance.",
                ),
                ("intro", "Skip intros and outros", &mut lib.skip_themes, ""),
                ("recap", "Skip recaps", &mut lib.skip_recaps, ""),
                (
                    "story",
                    "Suggest the next season",
                    &mut lib.player.story_prompt,
                    "Follow story order when a season ends.",
                ),
                (
                    "extras",
                    "Show extras after playback",
                    &mut lib.interests.offer_extras,
                    "",
                ),
                (
                    "scope",
                    "Remember settings per anime",
                    &mut scope,
                    "Turn off to share playback settings across titles.",
                ),
                ("speed", "Show speed slider", &mut lib.speed_slider, ""),
            ],
        );
        if scope != lib.scoped() {
            lib.player.per_anime = Some(scope);
        }

        ui.add_space(7.);
        step_row(ui, |ui| {
            step_anchor(ui, "volume");
            let volume = stepper(
                ui,
                "Maximum volume",
                &mut lib.max_volume,
                100..=1000,
                25,
                "%",
            );
            volume
                .response
                .on_hover_text("Click to enter 100–1000%. High volume can distort the sound.");
            if volume.inner {
                lib.volume = lib.volume.min(lib.max_volume);
                self.dirty = true;
            }
            step_anchor(ui, "seek");
            self.dirty |=
                stepper(ui, "Arrow key seek", &mut lib.seek_seconds, 1..=60, 1, " s").inner;
            step_anchor(ui, "rewind");
            self.dirty |= stepper(
                ui,
                "Rewind on resume",
                &mut lib.player.resume_seconds,
                0..=60,
                1,
                " s",
            )
            .inner;
        });

        section(ui, "Sources");
        let (provider, filters) = paired_settings(
            ui,
            |ui| {
                anchor(ui, "provider");
                choices(ui, "Source provider", &mut lib.source_provider, PROVIDERS)
            },
            |ui| {
                ui.add_space(4.);
                options(
                    ui,
                    &mut [
                        (
                            "choose",
                            "Choose sources manually",
                            &mut lib.manual_source,
                            "Turn off to let Nen choose a source.",
                        ),
                        (
                            "seeds",
                            "Hide videos with 0 seeders",
                            &mut lib.hide_zero_seeds,
                            "",
                        ),
                    ],
                )
            },
        );
        self.dirty |= provider || filters;
        ui.add_space(6.);
        anchor(ui, "quality");
        caption(ui, "Preferred quality");
        self.dirty |= quality_options(ui, &mut lib.qualities);
        ui.add_space(6.);
        anchor(ui, "groups");
        let (preferred, blocked) = paired_settings(
            ui,
            |ui| {
                group_field(
                    ui,
                    "Preferred release groups",
                    &mut lib.player.global.groups,
                )
            },
            |ui| {
                group_field(
                    ui,
                    "Excluded release groups",
                    &mut lib.player.blocked_groups,
                )
            },
        );
        self.dirty |= preferred || blocked;
        ui.add_space(5.);
        self.dirty |= recovery_control(ui, &mut lib.player);
        if !self.lib.player.reported.is_empty() {
            anchor(ui, "reports");
            section(ui, "Wrong episode reports");
            let mut restore = None;
            for (&id, episodes) in &self.lib.player.reported {
                let name = self
                    .lib
                    .entries
                    .get(&id)
                    .filter(|e| self.lib.show_adult || !e.anime.adult)
                    .map(|e| e.anime.title.clone())
                    .unwrap_or_else(|| format!("Title {id}"));
                for (&ep, hashes) in episodes {
                    for hash in hashes {
                        let label = format!("{name} · Episode {ep}");
                        let source = self.lib.player.release_names.get(hash).unwrap_or(hash);
                        ui.horizontal(|ui| {
                            let width = (ui.available_width() - 82.).max(36.);
                            ui.allocate_ui_with_layout(
                                vec2(width, 36.),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(width);
                                    ui.spacing_mut().item_spacing.y = 2.;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&label).font(chrome::bold(12.5)),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&label);
                                    ui.add(
                                        egui::Label::new(RichText::new(source).weak().size(11.5))
                                            .truncate(),
                                    )
                                    .on_hover_text(source);
                                },
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .button("Restore")
                                        .on_hover_text("Allow this source for this episode again.")
                                        .clicked()
                                    {
                                        restore = Some((id, ep, hash.clone()));
                                    }
                                },
                            );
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
        }
    }
    pub(super) fn series_preferences(&mut self, ui: &mut Ui, id: u64, series: bool, filler: bool) {
        let mut audio = self.lib.anime_audio(id).map(str::to_owned);
        let local = self.lib.anime_choices(id);
        let can_reset = local.is_some()
            || audio.is_some()
            || self.lib.skip_filler.contains(&id)
            || (id == edits::ONE_PIECE && !self.lib.player.one_pace.is_default());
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
        let mut prefer_extended = self.lib.player.one_pace.extended;
        let (speed_changed, skip_changed) = paired_settings(
            ui,
            |ui| {
                let changed = stepper(ui, "Playback speed", &mut speed, 25..=10000, 5, "%").inner;
                if id == edits::ONE_PIECE {
                    switch(ui, "Prefer One Pace extended cuts", &mut prefer_extended);
                }
                changed
            },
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
        if prefer_extended != self.lib.player.one_pace.extended {
            self.lib.player.one_pace.set_default(prefer_extended);
            self.dirty = true;
        }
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
        anchor(ui, "subsize");
        step_row(ui, |ui| {
            if stepper(ui, "Size", &mut size, 50..=250, 5, "%").inner {
                changed |= settings.adjust("size", size.into());
            }
            if stepper(ui, "Vertical position", &mut pos, 0..=100, 1, "%").inner {
                changed |= settings.adjust("position", pos.into());
            }
            step_anchor(ui, "delay");
            if stepper(
                ui,
                "Subtitle delay",
                &mut delay,
                -3600.0..=3600.0,
                0.1,
                " s",
            )
            .inner
            {
                changed |= settings.adjust("delay", delay);
            }
        });
        ui.add_space(6.);
        anchor(ui, "subcolor");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(17., 6.);
            if colour(ui, "Colour", &mut text) {
                settings.colour = Some(text);
                changed = true;
            }
            if colour(ui, "Outline colour", &mut outline) {
                settings.outline = Some(outline);
                changed = true;
            }
            let width = step_width(ui).max(STEP_WIDTH);
            if ui.available_size_before_wrap().x < width {
                ui.end_row();
            }
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 8.;
                ui.add_space(3.);
                anchor(ui, "shadow");
                if switch(ui, "Drop shadow", &mut shadow) {
                    settings.shadow = Some(shadow);
                    changed = true;
                }
                let mut custom = settings
                    .custom_style
                    .or(self.lib.player.global.custom_style)
                    .unwrap_or(false);
                anchor(ui, "style");
                if dialogs::switch_response(ui, "Override file style", &mut custom)
                    .on_hover_text("Use this style for subtitles with embedded formatting.")
                    .changed()
                {
                    settings.custom_style = Some(custom);
                    changed = true;
                }
            });
        });
        ui.add_space(8.);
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
        ui.spacing_mut().item_spacing = vec2(17., 6.);
        self.subtitle_language(ui, "Preferred subtitle language");
        ui.add_space(7.);
        let p = &mut self.lib.player;
        self.dirty |= options(
            ui,
            &mut [
                (
                    "pair",
                    "Remember by audio language",
                    &mut p.pair_subtitles,
                    "Remember a subtitle track for each audio language.",
                ),
                (
                    "sdh",
                    "Prefer descriptive captions",
                    &mut p.descriptive_captions,
                    "Include sounds and speaker names when available.",
                ),
                ("mute", "Show captions when muted", &mut p.captions_mute, ""),
                (
                    "replay",
                    "Show captions on replay",
                    &mut p.captions_replay,
                    "",
                ),
            ],
        );
        section(ui, "Subtitle style");
        // Apply only the changed fields to the profile. Keep the per-title overrides intact.
        let mut edits = Choices::default();
        if self.anime_subtitles(ui, &mut edits) {
            if let Some(size) = edits.size {
                self.lib.subtitle_scale = Some(size);
            }
            if let Some(position) = edits.position {
                self.lib.subtitle_position = position;
            }
            if let Some(delay) = edits.delay {
                self.lib.subtitle_delay = delay;
            }
            if let Some(colour) = edits.colour {
                self.lib.subtitle_colour = colour;
            }
            if let Some(outline) = edits.outline {
                self.lib.subtitle_outline = outline;
            }
            if let Some(shadow) = edits.shadow {
                self.lib.subtitle_shadow = shadow;
            }
            if let Some(custom) = edits.custom_style {
                self.lib.player.global.custom_style = Some(custom);
            }
            self.dirty = true;
        }
    }
}
fn recovery_control(ui: &mut Ui, player: &mut crate::options::Options) -> bool {
    anchor(ui, "recover");
    let width = ui.available_width();
    let column = if width >= 440. {
        (width - ui.spacing().item_spacing.x) * 0.5
    } else {
        width
    };
    let size = vec2(column, 32.);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_width(column);
            changed |= switch(ui, "Recover stalled streams", &mut player.recovery);
        });
        if player.recovery {
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.spacing_mut().item_spacing.x = 10.;
                let mut delay = player.stall_interval();
                caption(ui, "Retry after");
                let width = ui.available_width().min(195.);
                if step_field(ui, width, "Retry after", &mut delay, 10..=120, 5, " s").inner {
                    player.stall_seconds = delay;
                    changed = true;
                }
            });
        }
    });
    changed
}

fn step_anchor(ui: &mut Ui, setting: &str) {
    if ui.layout().main_wrap() && ui.available_size_before_wrap().x < step_width(ui) {
        ui.end_row();
    }
    anchor(ui, setting);
}

fn stepper<T: egui::emath::Numeric>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    step: T,
    unit: &str,
) -> egui::InnerResponse<bool> {
    let width = step_width(ui);
    if ui.layout().main_wrap() && ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    ui.vertical(|ui| {
        ui.set_width(width);
        caption(ui, label);
        step_field(ui, width, label, value, range, step, unit)
    })
    .inner
}

// Return the editor for hover help. Only committed values count as changes.
pub(super) fn step_field<T: egui::emath::Numeric>(
    ui: &mut Ui,
    width: f32,
    label: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    step: T,
    unit: &str,
) -> egui::InnerResponse<bool> {
    let (r, _) = ui.allocate_exact_size(vec2(width, 32.), egui::Sense::hover());
    ui.painter().rect(
        r,
        4.,
        ui.visuals().text_edit_bg_color(),
        ui.visuals().widgets.inactive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let side = ((width - 56.) * 0.5).floor().min(32.);
    let left = egui::Rect::from_min_size(r.min, vec2(side, r.height()));
    let right = left.translate(vec2(width - side, 0.));
    let (min, max) = (range.start().to_f64(), range.end().to_f64());
    let old = value.to_f64();
    let decimals = usize::from(!T::INTEGRAL);
    let decrease = step_button(ui, left, label, true, old > min);

    // The center is already allocated. Pasted text must not expand the row.
    let field = r.shrink2(vec2(side, 2.));
    let mut editor = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(label)
            .max_rect(field)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::LeftToRight,
            )),
    );
    editor.shrink_clip_rect(field);
    let style = editor.style_mut();
    style.spacing.interact_size = field.size();
    style.spacing.button_padding = egui::Vec2::ZERO;
    style
        .text_styles
        .insert(style.drag_value_text_style.clone(), chrome::bold(11.));
    style.visuals.button_frame = false;
    style.visuals.selection.stroke.width = 0.;
    style.visuals.selection.bg_fill = style.visuals.hyperlink_color.gamma_multiply(0.32);
    if editor.rect_contains_pointer(field) && !editor.memory(|m| m.has_focus(editor.next_auto_id()))
    {
        editor.painter().rect_filled(
            field.shrink2(vec2(2., 0.)),
            3.,
            editor.visuals().widgets.hovered.bg_fill,
        );
    }
    let mut next = old;
    let edit = editor.add(
        egui::DragValue::new(&mut next)
            .range(min..=max)
            .fixed_decimals(decimals)
            .speed(step.to_f64().min(1.))
            .suffix(unit)
            .update_while_editing(false),
    );
    if edit.lost_focus() {
        ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
    if !next.is_finite() {
        next = old;
    }
    if decrease {
        next -= step.to_f64();
    }
    if step_button(ui, right, label, false, old < max) {
        next += step.to_f64();
    }
    if next != old {
        *value = T::from_f64(egui::emath::round_to_decimals(next, decimals).clamp(min, max));
    }
    egui::InnerResponse {
        inner: value.to_f64() != old,
        response: edit,
    }
}

fn step_button(ui: &mut Ui, rect: egui::Rect, label: &str, left: bool, enabled: bool) -> bool {
    let response = ui.interact(
        rect,
        ui.make_persistent_id((label, left)),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let amount = chrome::transition(
        ui.ctx(),
        response.id.with("over"),
        enabled && (response.hovered() || response.has_focus()),
        0.16,
    );
    let visuals = ui.visuals();
    if amount > 0. {
        ui.painter().rect_filled(
            rect.shrink(2.),
            3.,
            visuals.widgets.hovered.bg_fill.gamma_multiply(amount),
        );
    }
    let ink = visuals
        .weak_text_color()
        .lerp_to_gamma(visuals.text_color(), amount);
    let stroke = egui::Stroke::new(
        1_f32,
        if enabled {
            ink
        } else {
            ink.gamma_multiply(0.35)
        },
    );
    for v in [vec2(4.5, 0.), vec2(0., 4.5)] {
        ui.painter()
            .line_segment([rect.center() - v, rect.center() + v], stroke);
        if left {
            break;
        }
    }
    response.widget_info(|| {
        let action = if left { "Decrease" } else { "Increase" };
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            enabled,
            format!("{action} {label}"),
        )
    });
    enabled
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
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
    let width = step_width(ui).max(STEP_WIDTH);
    if ui.layout().main_wrap() && ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    ui.vertical(|ui| {
        ui.set_width(width);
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
                [width - 40., 32.],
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
