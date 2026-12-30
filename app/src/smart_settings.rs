//! Controls for the episode dialog and Storage tab.
use super::*;

const AHEAD: [(u8, &str); 3] = [(1, "1 episode"), (2, "2 episodes"), (3, "3 episodes")];

fn limit_picker(ui: &mut Ui, gb: u32) -> Option<u32> {
    chrome::select_value(
        ui,
        "Smart download limit",
        &format!("{gb} GB"),
        chrome::bold(12.),
        37.,
        LIMITS,
        gb,
    )
}

fn count_picker(ui: &mut Ui, count: u8) -> Option<u8> {
    let label = AHEAD[usize::from(count) - 1].1;
    chrome::select_value(
        ui,
        "Save ahead",
        label,
        chrome::bold(12.),
        37.,
        AHEAD,
        count,
    )
}

pub(in crate::app::video_save) fn options(ui: &mut Ui, count: &mut u8, gb: &mut u32) {
    ui.columns(2, |col| {
        settings::caption(&mut col[0], "Save ahead");
        if let Some(new) = count_picker(&mut col[0], *count) {
            *count = new;
        }
        settings::caption(&mut col[1], "Limit for all series");
        if let Some(new) = limit_picker(&mut col[1], *gb) {
            *gb = new;
        }
    });
}

enum Action {
    Keep(Id, Episode),
    Off(Id),
    Play(Id, Episode),
    Update(Id, Option<u8>),
}

impl App {
    pub(in crate::app::video_save) fn has_smart_plans(&self) -> bool {
        !self.downloads.smart.manifest.plans.is_empty()
    }

    pub(in crate::app) fn show_smart_settings(&self) -> bool {
        let state = &self.downloads.smart;
        !self.lib.private && (self.has_smart_plans() || state.failed || !state.issue.is_empty())
    }

    pub(in crate::app::video_save) fn smart_settings(&mut self, ui: &mut Ui) -> bool {
        if self.lib.private {
            return false;
        }
        self.load_smart();
        if !self.show_smart_settings() {
            return false;
        }
        settings::divider(ui);
        crate::app::settings_search::anchor(ui, "smart");
        let state = &self.downloads.smart;
        let data = &state.manifest;
        ui.horizontal_wrapped(|ui| {
            settings::section(ui, "Smart downloads");
            if !data.plans.is_empty() {
                settings::hint(
                    ui,
                    format!("{} of {} GB", settings::bytes(data.used()), data.limit_gb),
                );
            }
        });
        if !state.issue.is_empty() {
            settings::hint(ui, &state.issue);
        }
        if state.failed || data.plans.is_empty() {
            return false;
        }
        let limit = ui
            .horizontal_wrapped(|ui| {
                ui.set_row_height(37.);
                settings::caption(ui, "Limit for all series");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(126., 37.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| limit_picker(ui, data.limit_gb),
                    )
                    .inner
                })
                .inner
            })
            .inner;
        let mut action = None;
        for plan in data
            .plans
            .iter()
            .filter(|p| !p.anime.adult || self.lib.show_adult)
        {
            let id = plan.id();
            ui.push_id(("smart", id.0, id.1), |ui| {
                ui.add_space(6.);
                ui.separator();
                ui.add_space(3.);
                ui.add(
                    egui::Label::new(egui::RichText::new(plan.title()).font(chrome::bold(13.)))
                        .truncate(),
                )
                .on_hover_text(plan.dir.display().to_string());
                ui.horizontal_wrapped(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(126., 37.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            if let Some(new) = count_picker(ui, plan.count) {
                                action = Some(Action::Update(id, Some(new)));
                            }
                        },
                    );
                    settings::hint(ui, format!("{} of {} ready", plan.saved.len(), plan.count));
                    if ui.available_size_before_wrap().x < 154. {
                        ui.end_row();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new("Turn off").frame(false))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Stop automatic downloads and keep the saved videos.")
                            .clicked()
                        {
                            action = Some(Action::Off(id));
                        }
                        if chrome::quiet_button(ui, "Update", false) {
                            action = Some(Action::Update(id, None));
                        }
                    });
                });
                for s in &plan.saved {
                    ui.push_id(&s.name, |ui| {
                        settings::file_row(ui, &plan.dir.join(&s.name), |ui| {
                            if chrome::quiet_button(ui, "Play", false) {
                                action = Some(Action::Play(id, s.episode.clone()));
                            }
                            if ui
                                .add(egui::Button::new("Keep").frame(false))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(
                                    "Move to Saved videos and keep this file after watching.",
                                )
                                .clicked()
                            {
                                action = Some(Action::Keep(id, s.episode.clone()));
                            }
                        });
                        settings::hint(ui, settings::bytes(s.stamp.size));
                    });
                }
            });
        }
        if let Some(gb) = limit {
            self.set_smart_limit(gb);
        }
        match action {
            Some(Action::Keep(id, ep)) => self.keep_smart(id, Some(&ep)),
            Some(Action::Off(id)) => self.keep_smart(id, None),
            Some(Action::Update(id, count)) => self.update_smart(id, count),
            Some(Action::Play(id, ep)) => {
                if self.together.connected() {
                    self.notice = "Leave Watch together to play a saved episode.".into();
                    return false;
                }
                if self.smart_path(id, &ep).is_none() {
                    self.notice = CHANGED.into();
                    return false;
                }
                let Some(plan) = self.downloads.smart.manifest.get(id) else {
                    return false;
                };
                self.select(plan.anime.clone());
                self.dialog = None;
                self.edition.shown = id.1;
                match ep {
                    Episode::Tv(n) => {
                        self.ep = n;
                        self.set_query();
                        self.play_episode(ui.ctx());
                    }
                    Episode::Edit(key) => {
                        if let Some(edit) = edits::lookup(id.0, &key) {
                            self.start_edit(ui.ctx(), edit);
                        }
                    }
                }
                return true;
            }
            None => {}
        }
        false
    }
}
