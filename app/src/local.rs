//! Read a single folder on demand. Do not scan a whole drive at startup.
use super::*;
use crate::library::{is_link, is_video};
use egui::{RichText, vec2};
use std::path::Path;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Folder {
    pub(super) root: PathBuf,
    path: PathBuf,
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) current: Option<Folder>,
    loading: bool,
    view: Snapshot,
}

#[derive(Default)]
pub(super) struct Snapshot {
    unavailable: HashSet<PathBuf>,
    rows: Vec<(PathBuf, bool)>,
    error: String,
}

fn refresh_menu(target: &egui::Response) -> bool {
    local_menu(target, "Refresh", "Refresh")
}

fn local_menu(target: &egui::Response, icon: &'static str, label: &'static str) -> bool {
    if !target.secondary_clicked() && !target.context_menu_opened() {
        return false;
    }
    let mut menu = Menu::new();
    menu.add((), icon, label);
    menu.context(target).is_some()
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn in_source(root: &Path, path: &Path) -> bool {
    if !path.starts_with(root) {
        return false;
    }
    let (Ok(base), Ok(full)) = (root.canonicalize(), path.canonicalize()) else {
        return false;
    };
    full.starts_with(base)
}

// Numeric sorting keeps E2 before E10 without requiring zero padding.
fn sort_key(path: &Path) -> String {
    use std::sync::LazyLock;
    static DIGITS: LazyLock<regex_lite::Regex> =
        LazyLock::new(|| regex_lite::Regex::new("[0-9]+").unwrap());
    static TAGS: LazyLock<regex_lite::Regex> =
        LazyLock::new(|| regex_lite::Regex::new(r"\[[^\]]*\]").unwrap());
    let raw = name(path).to_lowercase();
    let text = TAGS.replace_all(&raw, "");
    let mut key = String::new();
    let mut start = 0;
    for m in DIGITS.find_iter(text.trim()) {
        key.push_str(&text.trim()[start..m.start()]);
        let digits = m.as_str().trim_start_matches('0');
        key.push_str(&format!("{:04}{}", digits.len(), digits));
        start = m.end();
    }
    key.push_str(&text.trim()[start..]);
    key.push_str(&raw);
    key
}

fn read(sources: Vec<PathBuf>, location: Option<Folder>) -> Snapshot {
    let mut view = Snapshot::default();
    for source in &sources {
        if !source.is_absolute() || !source.is_dir() {
            view.unavailable.insert(source.clone());
        }
    }
    let Some(folder) = location else { return view };
    if !sources.contains(&folder.root)
        || view.unavailable.contains(&folder.root)
        || !in_source(&folder.root, &folder.path)
    {
        view.error = "Folder unavailable. Connect the drive, then select Refresh.".into();
        return view;
    }
    match fs::read_dir(folder.path) {
        Ok(entries) => {
            for child in entries.flatten() {
                let Ok(info) = child.metadata() else { continue };
                if !is_link(&info) && (info.is_dir() || info.is_file() && is_video(&child.path())) {
                    view.rows.push((child.path(), info.is_dir()));
                }
            }
            view.rows
                .sort_by_cached_key(|(path, dir)| (!*dir, sort_key(path)));
        }
        Err(e) => view.error = format!("Could not read folder. {e}"),
    }
    view
}

impl Browser {
    pub(super) fn loaded(&mut self, view: Snapshot) {
        self.view = view;
        self.loading = false;
    }
    pub(super) fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.view
            .rows
            .iter()
            .filter(|(_, dir)| !dir && !self.loading)
            .map(|(path, _)| path)
    }
    pub(super) fn next(&self, item: &Item) -> Option<PathBuf> {
        let Item::Local(current) = item else {
            return None;
        };
        if self.loading {
            return None;
        }
        let rows = &self.view.rows;
        let index = rows.iter().position(|(path, _)| path == current)?;
        let (next, dir) = rows.get(index + 1)?;
        (!dir).then(|| next.clone())
    }
}

impl App {
    pub(super) fn scan(&mut self, ctx: &Context) {
        self.local_generation += 1;
        let g = self.local_generation;
        if !self.lib.local_enabled || self.lib.folders.is_empty() {
            self.local = Browser::default();
            return;
        }
        let sources = self.lib.folders.clone();
        self.local.loading = true;
        let folder = self.local.current.clone();
        self.work(ctx, move || Msg::Local(g, read(sources, folder)));
    }
    pub(super) fn play_local_entry(&mut self, path: PathBuf) {
        let Some(folder) = &self.local.current else {
            return;
        };
        if self.lib.local_enabled
            && self.lib.folders.contains(&folder.root)
            && path.parent() == Some(folder.path.as_path())
            && is_video(&path)
            && fs::symlink_metadata(&path).is_ok_and(|v| v.is_file() && !is_link(&v))
            && in_source(&folder.root, &path)
        {
            self.play(Item::Local(path.clone()), path.as_os_str());
        } else {
            self.notice = "This video is no longer in the source folder.".into();
        }
    }
    pub(super) fn local_settings(&mut self, ui: &mut Ui) {
        ui.spacing_mut().interact_size.y = 36.;
        ui.spacing_mut().button_padding.x = 14.;
        ui.add_space(2.);
        if dialogs::switch(ui, "Enable local files", &mut self.lib.local_enabled) {
            self.dirty = true;
            self.scan(ui.ctx());
        }
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            let add = ui.button("Add source");
            if add.clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
                && !self.lib.folders.contains(&folder)
            {
                self.lib.folders.push(folder);
                self.dirty = true;
                self.scan(ui.ctx());
            }
            if local_menu(&add, "Player", "Open video")
                && let Some(path) = pick_video()
            {
                self.play(Item::Local(path.clone()), path.as_os_str());
            }
        });
        ui.add_space(11.);
        ui.separator();
        for (index, p) in self.lib.folders.clone().into_iter().enumerate() {
            let start = ui.next_widget_position();
            ui.add_space(if index == 0 { 23. } else { 0. });
            ui.label(RichText::new(name(&p)).font(chrome::bold(14.)));
            ui.label(RichText::new(p.display().to_string()).size(11.).weak());
            ui.add_space(-2.);
            if self.local.view.unavailable.contains(&p) {
                ui.add_space(4.);
                ui.label("Folder unavailable. Connect the drive, then refresh.");
                ui.add_space(3.);
            }
            let area = egui::Rect::from_min_max(
                start,
                egui::pos2(ui.max_rect().right(), ui.next_widget_position().y),
            );
            let source = ui.interact(area, ui.id().with(&p), egui::Sense::click());
            if refresh_menu(&source) {
                self.scan(ui.ctx());
            }
            ui.horizontal(|ui| {
                if ui.button("Refresh").clicked() {
                    self.scan(ui.ctx())
                }
                if ui.button("Remove").clicked() {
                    self.lib.folders.retain(|v| v != &p);
                    self.lib
                        .local_positions
                        .retain(|path, _| !path.starts_with(&p));
                    self.lib
                        .local_stamps
                        .retain(|path, _| !path.starts_with(&p));
                    if self.local.current.as_ref().is_some_and(|f| f.root == p) {
                        self.local.current = None;
                    }
                    self.dirty = true;
                    self.scan(ui.ctx());
                }
            });
            ui.add_space(1.);
            ui.separator();
        }
    }
    pub(super) fn local_files(&mut self, ui: &mut Ui) {
        if !self.lib.local_enabled {
            ui.weak("Enable Local files in Settings to browse your folders.");
            if ui.button("Settings").clicked() {
                self.open_dialog(Dialog::Settings);
                self.tab = "Local files";
            }
            return;
        }
        let mut area = ui.clip_rect().intersect(ui.max_rect());
        area.min.y = area.min.y.max(ui.next_widget_position().y);
        let background = ui.interact(
            area,
            ui.id().with("local browser background"),
            egui::Sense::click() - egui::Sense::focusable_noninteractive(),
        );
        if refresh_menu(&background) {
            self.scan(ui.ctx());
        }
        let current = self.local.current.clone();
        if let Some(folder) = &current {
            let (rect, back) = ui.allocate_exact_size(vec2(52., 32.), egui::Sense::click());
            let color = if back.hovered() {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            chrome::icon(ui, "Previous", rect.left_center() + vec2(9., 0.), color);
            ui.painter().text(
                rect.left_center() + vec2(21., 0.),
                egui::Align2::LEFT_CENTER,
                "Back",
                egui::FontId::proportional(11.),
                color,
            );
            ui.add_space(20.);
            if back
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.local.current = if folder.root == folder.path {
                    None
                } else {
                    folder.path.parent().map(|p| Folder {
                        root: folder.root.clone(),
                        path: p.into(),
                    })
                };
                self.scan(ui.ctx());
                ui.scroll_to_cursor(Some(egui::Align::TOP));
                return;
            }
        }
        let title = match &current {
            None => "Sources".into(),
            Some(f) => f
                .root
                .file_name()
                .map(Path::new)
                .unwrap_or(&f.root)
                .join(f.path.strip_prefix(&f.root).unwrap_or(Path::new("")))
                .display()
                .to_string()
                .trim_end_matches(['\\', '/'])
                .replace('\\', " / "),
        };
        let heading = ui.label(RichText::new(title).font(chrome::bold(20.)));
        if refresh_menu(&heading) {
            self.scan(ui.ctx());
        }
        ui.add_space(16.);
        if self.local.loading {
            ui.weak("Loading local files…");
            return;
        }
        if !self.local.view.error.is_empty() {
            ui.weak(&self.local.view.error);
            return;
        }
        let source = current.is_none();
        let len = if source {
            self.lib.folders.len()
        } else {
            self.local.view.rows.len()
        };
        if len == 0 {
            ui.weak(if source {
                "Add a source folder in Settings to begin."
            } else {
                "No video files or folders found."
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 7.;
        for i in 0..len {
            let (path, directory) = if source {
                (&self.lib.folders[i], true)
            } else {
                let row = &self.local.view.rows[i];
                (&row.0, row.1)
            };
            let available = !self.local.view.unavailable.contains(path);
            let mut label = name(path);
            if !available {
                label.push_str(" (unavailable)")
            }
            if directory && !source {
                label = format!("Folder: {label}")
            }
            let width = ui.available_width();
            let font = egui::FontId::proportional(13.);
            let text = ui.visuals().text_color();
            // Most names fit on one line. Only measure long names or visible rows.
            let multiline = label.len() as f32 * font.size > width - 28.;
            let line = multiline.then(|| {
                ui.painter()
                    .layout(label.clone(), font.clone(), text, (width - 28.).max(1.))
            });
            let height = line.as_ref().map_or(45., |g| (27. + g.size().y).max(45.));
            let (rect, button) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let bg = if button.hovered() || button.has_focus() {
                ui.visuals().widgets.hovered.bg_fill
            } else {
                ui.visuals().window_fill
            };
            ui.painter().rect(
                rect,
                4,
                bg,
                ui.visuals().window_stroke,
                egui::StrokeKind::Inside,
            );
            let line = line.unwrap_or_else(|| ui.painter().layout_no_wrap(label, font, text));
            ui.painter().with_clip_rect(rect.shrink(8.)).galley(
                rect.left_center() + vec2(14., -line.size().y / 2.),
                line,
                text,
            );
            let refresh = refresh_menu(&button);
            if available && button.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand)
            }
            if refresh {
                self.scan(ui.ctx());
                break;
            }
            if button.clicked() && available {
                if directory {
                    self.local.current = Some(Folder {
                        root: current
                            .as_ref()
                            .map_or_else(|| path.clone(), |f| f.root.clone()),
                        path: path.clone(),
                    });
                    self.scan(ui.ctx());
                    ui.scroll_to_cursor(Some(egui::Align::TOP));
                } else {
                    self.play_local_entry(path.clone());
                }
                break;
            }
        }
    }
}

#[test]
fn browsing_shows_immediate_children_before_naturally_sorted_videos() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir(root.join("Season 2")).unwrap();
    for p in [
        "Test 10.mp4",
        "Test 2.mp4",
        "Test 1.mp4",
        "Season 2/Test 3.mkv",
        "Readme.txt",
    ] {
        fs::write(root.join(p), "").unwrap();
    }
    let folder = Folder {
        root: root.to_owned(),
        path: root.to_owned(),
    };
    let view = read(vec![root.to_owned()], Some(folder));
    let files: Vec<_> = view.rows.iter().map(|(p, _)| name(p)).collect();
    assert_eq!(
        files,
        ["Season 2", "Test 1.mp4", "Test 2.mp4", "Test 10.mp4"]
    );
    let browser = Browser {
        view,
        ..Browser::default()
    };
    assert_eq!(
        browser.next(&Item::Local(root.join("Test 2.mp4"))),
        Some(root.join("Test 10.mp4"))
    );
    assert!(
        browser
            .next(&Item::Local(root.join("Test 10.mp4")))
            .is_none()
    );
    assert!(!in_source(&root.join("Season 2"), &root.join("Test 1.mp4")));
}
