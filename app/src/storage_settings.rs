//! Storage tab. Directory scans and final file writes run outside the UI thread.
use super::*;
use egui::{Label, RichText, vec2};

#[derive(Default)]
pub(super) struct Storage {
    reading: Option<Reply<stream_cache::Usage>>,
    last: Option<Result<stream_cache::Usage>>,
    due: Option<Instant>,
    queue_page: usize,
    saved_page: usize,
    pub(super) confirm_cancel: bool,
}

pub(super) fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1} MB", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{} KB", n / 1000)
    } else {
        format!("{n} B")
    }
}

pub(super) fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(chrome::bold(11.5)));
}

pub(super) fn section(ui: &mut Ui, title: &str) {
    panels::heading(ui, title);
}

pub(super) fn divider(ui: &mut Ui) {
    ui.add_space(7.);
    ui.separator();
    ui.add_space(6.);
}

pub(super) fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(12.).weak());
}

fn file_name(ui: &mut Ui, path: &Path) {
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    ui.add(Label::new(RichText::new(label).font(chrome::bold(12.5))).truncate())
        .on_hover_text(path.display().to_string());
}

const LIMITS: [(u32, &str); 8] = [
    (0, "No limit"),
    (1, "1 GB"),
    (2, "2 GB"),
    (5, "5 GB"),
    (10, "10 GB"),
    (20, "20 GB"),
    (50, "50 GB"),
    (100, "100 GB"),
];

impl Storage {
    fn summary(&mut self, ui: &mut Ui, root: &Path) {
        let now = Instant::now();
        if let Some(rx) = &self.reading {
            match reply(rx) {
                Ok(None) => {}
                result => {
                    self.last = Some(result.map(Option::unwrap));
                    self.reading = None;
                    self.due = Some(now + Duration::from_secs(10));
                }
            }
        }

        ui.horizontal(|ui| {
            ui.set_height(33.);
            section(ui, "Device storage");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::square(ui, "Refresh", "Refresh", self.reading.is_none()).clicked() {
                    self.due = None;
                }
            });
        });

        if self.reading.is_none() && self.due.is_none_or(|d| d <= now) {
            let root = root.to_owned();
            self.reading = Some(request(ui.ctx(), move || {
                stream_cache::Usage::read(&root).map_err(|e| e.to_string())
            }));
        }
        if let Some(due) = self.due
            && self.reading.is_none()
        {
            ui.ctx()
                .request_repaint_after(due.saturating_duration_since(now));
        }

        match &self.last {
            Some(Ok(stats)) => {
                let values = [
                    (
                        "Free space",
                        stats.free.map_or_else(|| "Unknown".into(), bytes),
                    ),
                    ("Stream cache", bytes(stats.streaming)),
                    ("Catalog cache", bytes(stats.catalog)),
                ];
                if ui.available_width() < 340. {
                    for (label, value) in values {
                        ui.label(format!("{label}  {value}"));
                    }
                } else {
                    egui::Frame::new()
                        .fill(ui.visuals().panel_fill)
                        .corner_radius(4.)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing = vec2(26., 4.);
                            ui.columns(3, |cols| {
                                for (i, (col, (label, value))) in
                                    cols.iter_mut().zip(values).enumerate()
                                {
                                    hint(col, label);
                                    col.label(RichText::new(value).font(chrome::bold(15.)));
                                    if i > 0 {
                                        col.painter().vline(
                                            col.min_rect().left() - 13.,
                                            col.min_rect().y_range(),
                                            col.visuals().window_stroke,
                                        );
                                    }
                                }
                            });
                        });
                }
            }
            Some(Err(_)) => hint(
                ui,
                "Could not read storage usage. Select Refresh to try again.",
            ),
            None => hint(ui, "Checking this drive…"),
        }
    }
}

enum Action {
    Pause,
    Resume,
    Cancel,
}

pub(super) const PAGE: usize = 6;

pub(super) fn page(ui: &mut Ui, current: &mut usize, count: usize, id: &str) -> usize {
    let pages = count.div_ceil(PAGE);
    *current = (*current).min(pages.saturating_sub(1));
    if pages > 1 {
        ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(33.);
                let first = *current * PAGE;
                hint(
                    ui,
                    format!("{}–{} of {count}", first + 1, (first + PAGE).min(count)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chrome::square(ui, "Next", "Next page", *current + 1 < pages).clicked() {
                        *current += 1;
                    }
                    if chrome::square(ui, "Previous", "Previous page", *current > 0).clicked() {
                        *current -= 1;
                    }
                });
            })
        });
    }
    *current * PAGE
}

pub(super) fn file_row(ui: &mut Ui, path: &Path, controls: impl FnOnce(&mut Ui)) {
    if ui.available_width() < 275. {
        file_name(ui, path);
        ui.horizontal_wrapped(controls);
    } else {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width() - 151., 30.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| file_name(ui, path),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), controls);
        });
    }
}

fn transfer_row(ui: &mut Ui, task: &Transfer, private: bool) -> Option<Action> {
    let mut action = None;
    if private && task.smart.is_some() {
        hint(ui, "Smart downloads are paused in private mode.");
        return None;
    }
    file_row(ui, &task.destination, |ui| {
        if matches!(task.phase, Phase::Saving(_)) {
            return;
        }
        let (label, control) = match task.phase {
            Phase::Paused => ("Resume", Action::Resume),
            Phase::Failed(_) => ("Retry", Action::Resume),
            _ => ("Pause", Action::Pause),
        };
        if chrome::quiet_button(ui, "Cancel", false) {
            action = Some(Action::Cancel);
        }
        if ui.button(label).clicked() {
            action = Some(control);
        }
    });
    let text = match &task.phase {
        Phase::Queued => "Queued",
        Phase::Searching(_) => "Finding a source…",
        Phase::Listing(..) => "Checking episode…",
        Phase::Selecting(..) | Phase::Resolving(_) => "Connecting…",
        Phase::Writing(..) | Phase::Direct(_) => "Downloading",
        Phase::Saving(_) => "Saving…",
        Phase::Paused => "Paused",
        Phase::Failed(err) => err,
    };
    let smart_label;
    let text = if task.smart.is_some() {
        smart_label = format!("Smart  ·  {text}");
        smart_label.as_str()
    } else {
        text
    };
    let copied = task.copied();
    if task.expected > 0 && !matches!(task.phase, Phase::Saving(_)) {
        let f = (copied as f64 / task.expected as f64).clamp(0., 1.) as f32;
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.), egui::Sense::hover());
        ui.painter().rect_filled(bar, 3, ui.visuals().panel_fill);
        if f > 0. {
            let done =
                egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * f, bar.height()));
            ui.painter()
                .rect_filled(done, 3, ui.visuals().hyperlink_color);
        }
        hint(
            ui,
            format!(
                "{text}  ·  {} of {}  ·  {:.0}%",
                bytes(copied),
                bytes(task.expected),
                f * 100.
            ),
        );
    } else {
        hint(ui, text);
    }
    if matches!(task.phase, Phase::Failed(_))
        && let Some(link) = task.edit.and_then(EditFile::release_link)
    {
        ui.hyperlink_to("Open on One Pace", link);
    }
    ui.add_space(6.);
    action
}

impl App {
    pub(in crate::app) fn offline_check_available(&self) -> bool {
        !self.lib.private && (!self.lib.saved_downloads.is_empty() || self.has_smart_plans())
    }

    pub(in crate::app) fn storage_settings(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(10., 7.);
        section(ui, "Downloads");
        ui.add_space(4.);
        self.download_folder_setting(ui);
        ui.add_space(5.);
        for (label, value) in [
            (
                "Minimize to the system tray on close",
                &mut self.lib.close_to_tray,
            ),
            (
                "Quit Nen when all downloads finish",
                &mut self.lib.exit_after_downloads,
            ),
        ] {
            self.dirty |= dialogs::switch(ui, label, value);
        }
        if !self.lib.exit_after_downloads {
            self.closing.quit_pending = false;
        }

        self.batch_status(ui);
        if self.unfinished_downloads() {
            divider(ui);
            crate::app::settings_search::anchor(ui, "queue");
            self.download_rows(ui);
        }

        if self.offline_check_available() {
            divider(ui);
            crate::app::settings_search::anchor(ui, "offline");
            self.check_status(ui);
        }

        if self.has_smart_plans() && self.smart_settings(ui) {
            return;
        }

        divider(ui);
        crate::app::settings_search::anchor(ui, "cache");
        self.downloads.storage.summary(ui, &self.root);
        ui.add_space(3.);
        caption(ui, "Temporary stream limit");
        let limit = self.lib.cache_limit_gb;
        let current = LIMITS
            .iter()
            .find(|(n, _)| *n == limit)
            .map_or_else(|| format!("{limit} GB"), |(_, name)| name.to_string());
        let inline = ui.available_width() > 245.;
        ui.horizontal_wrapped(|ui| {
            let width = ui.available_width() - if inline { 118. } else { 0. };
            ui.allocate_ui_with_layout(
                vec2(width, 37.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add_enabled_ui(self.transfer.is_none(), |ui| {
                        if let Some(n) = chrome::select_value(
                            ui,
                            "Stream limit",
                            &current,
                            chrome::bold(11.5),
                            37.,
                            LIMITS,
                            limit,
                        ) && limit != n
                        {
                            self.lib.cache_limit_gb = n;
                            self.dirty = true;
                        }
                    })
                    .response
                    .on_disabled_hover_text("Pause downloads to change this limit.");
                },
            );
            let busy = self.unfinished_downloads() || self.together.connected();
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new("Clear cache").min_size(vec2(108., 37.)),
                )
                .on_disabled_hover_text("Finish downloads and leave Watch together first.")
                .clicked()
            {
                self.data_action = Some("Clear downloaded cache");
                self.downloads.storage.due = None;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            ui.hyperlink_to(
                RichText::new("Anime Offline Database").size(11.5),
                "https://github.com/ipkpjersi/anime-offline-database",
            );
            ui.weak("·");
            ui.hyperlink_to(
                RichText::new("ODbL 1.0").size(11.5),
                "https://opendatacommons.org/licenses/odbl/1-0/",
            );
        });
        if !self.lib.private && !self.lib.saved_downloads.is_empty() {
            divider(ui);
            let total = self
                .lib
                .saved_downloads
                .values()
                .copied()
                .fold(0u64, u64::saturating_add);
            ui.horizontal_wrapped(|ui| {
                section(ui, "Saved videos");
                hint(
                    ui,
                    format!("{}  ·  {}", self.lib.saved_downloads.len(), bytes(total)),
                );
            });
            let mut forget = None;
            let mut play = None;
            let pages = page(
                ui,
                &mut self.downloads.storage.saved_page,
                self.lib.saved_downloads.len(),
                "saved",
            );
            for (path, length) in self.lib.saved_downloads.iter().skip(pages).take(PAGE) {
                ui.push_id(path, |ui| {
                    file_row(ui, path, |ui| {
                        if chrome::quiet_button(ui, "Play", false) {
                            play = Some((path.clone(), *length));
                        }
                        let remove = ui
                            .add(egui::Button::new("Forget").frame(false))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Remove from this list only");
                        if remove.clicked() {
                            forget = Some(path.clone());
                        }
                    });
                    hint(ui, bytes(*length));
                });
            }
            if let Some(path) = forget {
                self.downloads.check.invalidate();
                self.lib.saved_downloads.remove(&path);
                self.lib.availability.downloads.remove(&path);
                self.dirty = true;
            }
            if let Some((path, len)) = play {
                if path.is_absolute()
                    && is_video(&path)
                    && path
                        .parent()
                        .is_some_and(|dir| safe_folder(dir, &self.root))
                    && path.symlink_metadata().is_ok_and(|m| {
                        m.is_file() && !crate::library::is_link(&m) && m.len() == len
                    })
                {
                    self.play(Item::Local(path.clone()), path.as_os_str());
                } else {
                    self.notice = "The saved video moved or changed.".into();
                }
            }
        }
        if !self.has_smart_plans() {
            self.smart_settings(ui);
        }
    }

    fn queue_controls(&mut self, ui: &mut Ui, count: usize) {
        let saving = self
            .transfer
            .as_ref()
            .is_some_and(|t| matches!(t.phase, Phase::Saving(_)));
        if self.downloads.storage.confirm_cancel {
            ui.horizontal_wrapped(|ui| {
                caption(ui, "Cancel all unfinished downloads?");
                if ui.button("Keep downloads").clicked() {
                    self.downloads.storage.confirm_cancel = false;
                }
                if ui
                    .add_enabled(!saving, egui::Button::new("Cancel downloads"))
                    .clicked()
                {
                    self.downloads.storage.confirm_cancel = false;
                    self.transfer = None;
                    self.downloads.queue.clear();
                    self.player_notice("Downloads canceled.");
                }
            });
            return;
        }
        let running = (self.transfer.is_some() && !saving)
            || self
                .downloads
                .queue
                .iter()
                .any(|j| matches!(j.phase, Phase::Queued));
        let paused = self
            .downloads
            .queue
            .iter()
            .any(|j| matches!(j.phase, Phase::Paused));
        let failed = self
            .downloads
            .queue
            .iter()
            .any(|j| matches!(j.phase, Phase::Failed(_)));
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(30.);
            section(ui, "Queue");
            hint(ui, count.to_string());
            if count < 2 {
                return;
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    if chrome::quiet_button(ui, "Cancel all", false) {
                        self.downloads.storage.confirm_cancel = true;
                    }
                    if failed && ui.button("Retry all failed").clicked() {
                        for job in &mut self.downloads.queue {
                            if matches!(job.phase, Phase::Failed(_)) {
                                job.phase = Phase::Queued;
                            }
                        }
                        ui.ctx().request_repaint();
                    }
                    if paused && ui.button("Resume all").clicked() {
                        for job in &mut self.downloads.queue {
                            if matches!(job.phase, Phase::Paused) {
                                job.phase = Phase::Queued;
                            }
                        }
                        ui.ctx().request_repaint();
                    }
                    if running && ui.button("Pause all").clicked() {
                        if !saving && let Some(mut task) = self.transfer.take() {
                            task.pause(ui.ctx());
                            self.downloads.queue.push_front(task);
                        }
                        for job in &mut self.downloads.queue {
                            if matches!(job.phase, Phase::Queued) {
                                job.phase = Phase::Paused;
                            }
                        }
                        ui.ctx().request_repaint();
                    }
                },
            );
        });
    }

    pub(super) fn download_rows(&mut self, ui: &mut Ui) {
        let count = self.downloads.queue.len() + usize::from(self.transfer.is_some());
        if count == 0 {
            hint(
                ui,
                if self.closing.finished {
                    "Downloads complete."
                } else {
                    "No active downloads."
                },
            );
            return;
        }
        self.queue_controls(ui, count);
        if let Err(message) = crate::network::status()
            && self
                .downloads
                .queue
                .iter()
                .any(|t| matches!(t.phase, Phase::Queued))
        {
            hint(ui, message);
        }
        let active = self
            .transfer
            .as_ref()
            .and_then(|job| transfer_row(ui, job, self.lib.private));
        let mut remove = None;
        let start = page(
            ui,
            &mut self.downloads.storage.queue_page,
            self.downloads.queue.len(),
            "pending",
        );
        for (index, task) in self
            .downloads
            .queue
            .iter_mut()
            .enumerate()
            .skip(start)
            .take(PAGE)
        {
            let action = ui
                .push_id(index, |ui| transfer_row(ui, task, self.lib.private))
                .inner;
            match action {
                Some(Action::Pause) => task.pause(ui.ctx()),
                Some(Action::Resume) => task.phase = Phase::Queued,
                Some(Action::Cancel) => remove = Some(index),
                _ => continue,
            }
            ui.ctx().request_repaint();
        }
        if let Some(index) = remove {
            self.downloads.queue.remove(index);
        }
        match active {
            Some(Action::Pause) => {
                if let Some(mut t) = self.transfer.take() {
                    t.pause(ui.ctx());
                    self.downloads.queue.push_front(t);
                }
            }
            Some(Action::Cancel) => {
                self.transfer = None;
                ui.ctx().request_repaint();
            }
            _ => {}
        }
    }
}
