//! One folder preference for every explicit download in the current profile.
use super::*;
use egui::{RichText, vec2};

pub(super) const INVALID: &str = "Choose an existing folder outside the Nen data folder.";

pub(super) fn choose(current: Option<&Path>) -> Option<PathBuf> {
    let mut picker = rfd::FileDialog::new().set_title("Choose download folder");
    if let Some(dir) = current.filter(|p| p.is_dir()) {
        picker = picker.set_directory(dir);
    }
    picker.pick_folder()
}

// A folder picker, not an editable path. Keep the full path in the tooltip.
pub(super) fn picker(ui: &mut Ui, path: Option<&Path>, empty: &str) -> Option<PathBuf> {
    let (r, button) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), egui::Sense::click());
    let text = path
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| empty.into());
    let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
    let active = button.hovered() || button.has_focus();
    let t = chrome::transition(ui.ctx(), button.id.with("folder"), active, 0.12);
    let muted = ui.visuals().weak_text_color();
    let fg = ui.visuals().text_color();
    let color = muted.lerp_to_gamma(fg, t);
    let bg = ui
        .visuals()
        .panel_fill
        .lerp_to_gamma(ui.visuals().widgets.hovered.bg_fill, t);
    ui.painter().rect(
        r,
        4.,
        bg,
        ui.visuals().window_stroke,
        egui::StrokeKind::Inside,
    );
    chrome::icon(ui, "Local files", r.left_center() + vec2(19., 0.), color);
    let action = if path.is_some() {
        "Change"
    } else {
        "Choose folder"
    };
    let right = ui.painter().text(
        r.right_center() - vec2(12., 0.),
        egui::Align2::RIGHT_CENTER,
        action,
        chrome::bold(11.5),
        color,
    );
    let width = right.left() - r.left() - 47.;
    if width > 42. {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.clone(),
            egui::FontId::proportional(12.5),
            if path.is_none() { muted } else { fg },
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().galley(
            r.left_center() + vec2(36., -galley.size().y * 0.5),
            galley,
            fg,
        );
    }
    button.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{action}, {text}"))
    });
    if button.on_hover_text(text).clicked() {
        return choose(path);
    }
    None
}

impl App {
    pub(super) fn default_download_folder(&self) -> Option<PathBuf> {
        self.lib
            .download_folder
            .as_ref()
            .filter(|dir| safe_folder(dir, &self.root))
            .cloned()
    }

    pub(super) fn download_folder_setting(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.lib.download_folder.is_some() {
                ui.set_row_height(29.);
            }
            ui.label(RichText::new("Default download folder").font(chrome::bold(11.5)));
            if self.lib.download_folder.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chrome::quiet_button(ui, "Ask every time", false) {
                        self.lib.download_folder = None;
                        self.dirty = true;
                    }
                });
            }
        });
        if let Some(dir) = picker(ui, self.lib.download_folder.as_deref(), "Ask every time") {
            if safe_folder(&dir, &self.root) {
                self.lib.download_folder = Some(dir);
                self.dirty = true;
            } else {
                self.notice = INVALID.into();
            }
        }
    }
}
