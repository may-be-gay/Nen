use super::*;
use egui::{RichText, Sense, vec2};

#[derive(Default)]
pub(super) struct History {
    entries: Vec<catalog::Change>,
    page: u32,
    more: bool,
    loading: bool,
    error: Option<String>,
}

impl History {
    pub(super) fn append(&mut self, result: Result<(Vec<catalog::Change>, bool)>) {
        self.loading = false;
        match result {
            Err(message) => self.error = Some(message),
            Ok((entries, more)) => {
                self.error = None;
                self.more = more;
                self.page += 1;
                let mut known: std::collections::HashSet<_> =
                    self.entries.iter().map(|e| e.sha.clone()).collect();
                self.entries
                    .extend(entries.into_iter().filter(|e| known.insert(e.sha.clone())));
                self.entries.sort_by(|a, b| b.date.cmp(&a.date));
            }
        }
    }
}

fn heading(iso: &str) -> String {
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut parts = iso.split('-');
    let year = parts.next().unwrap_or_default();
    let month = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|n| months.get(n.checked_sub(1)?));
    let day = parts
        .next()
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|n| (1..=31).contains(n));
    match (month, day) {
        (Some(month), Some(day)) if year.len() == 4 => format!("{month} {day}, {year}"),
        _ => "Date unknown".into(),
    }
}

impl App {
    pub(super) fn changelog_tab(&mut self, ui: &mut Ui) {
        let history = &self.changes;
        let mut load = history.page == 0 && history.error.is_none();
        if history.loading {
            ui.weak("Loading commits…");
        } else if let Some(message) = &history.error {
            ui.weak(message);
            load = ui.button("Try again").clicked();
        } else if history.page > 0 && history.entries.is_empty() {
            ui.label("No commits found.");
        }
        for (index, day) in history
            .entries
            .chunk_by(|a, b| a.date == b.date)
            .enumerate()
        {
            if index != 0 {
                ui.separator();
                ui.add_space(9.);
            }
            let date = &day[0].date;
            let label = heading(date);
            let mut link = None;
            let group = ui
                .vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6., 7.);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&label).font(chrome::bold(16.5)));
                        link = Some(ui.allocate_exact_size(vec2(18., 18.), Sense::click()));
                    });
                    ui.add_space(4.);
                    ui.spacing_mut().item_spacing.y = 9.;
                    for entry in day {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            let (r, _) = ui.allocate_exact_size(vec2(18., 16.), Sense::hover());
                            ui.painter().circle_filled(
                                r.center() - vec2(4., 0.),
                                1.8_f32,
                                ui.visuals().text_color(),
                            );
                            ui.add(egui::Label::new(RichText::new(&entry.title).size(12.8)).wrap());
                        });
                    }
                })
                .response;
            if let Some((rect, button)) = link {
                let focus = button.hovered() || button.has_focus();
                let opacity = chrome::transition(
                    ui.ctx(),
                    button.id.with("link"),
                    group.contains_pointer() || focus,
                    0.12,
                );
                let color = chrome::transition(ui.ctx(), button.id.with("accent"), focus, 0.12);
                chrome::icon(
                    ui,
                    "External",
                    rect.center(),
                    ui.visuals()
                        .weak_text_color()
                        .lerp_to_gamma(ui.visuals().hyperlink_color, color)
                        .gamma_multiply(opacity),
                );
                if button.clicked() {
                    let repo = "https://github.com/may-be-gay/Nen";
                    let link = if day.len() == 1 {
                        format!("{repo}/commit/{}", day[0].sha)
                    } else if date.is_empty() {
                        format!("{repo}/commits/main/")
                    } else {
                        format!("{repo}/commits/main/?since={date}&until={date}")
                    };
                    ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                }
                button
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("View commits for {label} on GitHub"));
            }
        }
        if history.more && history.error.is_none() {
            ui.add_space(9.);
            load = ui
                .add_enabled(
                    !history.loading,
                    egui::Button::new("Load more").min_size(vec2(0., 36.)),
                )
                .clicked();
        }
        if load && !history.loading {
            let page = history.page + 1;
            self.changes.loading = true;
            self.work(ui.ctx(), move || Msg::Changes(catalog::changelog(page)));
        }
    }
}

#[test]
fn changelog_groups_dates_and_preserves_rows_after_retry() {
    assert_eq!(heading("2026-04-09"), "April 9, 2026");
    assert_eq!(heading(""), "Date unknown");
    let mut history = History::default();
    let entry = |sha: &str| catalog::Change {
        date: "2026-01-01".into(),
        title: "Update".into(),
        sha: sha.into(),
    };
    history.append(Ok((vec![entry("a")], true)));
    history.append(Err("Offline".into()));
    assert_eq!(history.page, 1);
    assert!(history.more);
    history.append(Ok((vec![entry("a"), entry("b")], false)));
    assert_eq!(history.entries.len(), 2);
    assert!(history.error.is_none() && !history.more);
}
