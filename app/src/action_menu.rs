//! Shared mouse and keyboard handling for Nen's action menus.
use super::*;
use egui::{Align2, FontId, Key, Modifiers, Popup, Response, Sense, vec2};
use std::borrow::Cow;

enum Choice<T> {
    Action(Option<T>),
    Panel(Menu<T>),
}

struct Entry<T> {
    label: Cow<'static, str>,
    icon: &'static str,
    image: Option<egui::TextureId>,
    selected: bool,
    choice: Choice<T>,
    divider: bool,
}

pub(super) struct Menu<T> {
    entries: Vec<Entry<T>>,
    divider: bool,
}

#[derive(Clone, Copy, Default)]
struct MenuState {
    panel: Option<usize>,
    crossing: bool,
}

pub(super) fn requested(target: &Response) -> bool {
    target.secondary_clicked()
        || target.context_menu_opened()
        || target.has_focus()
            && target
                .ctx
                .input(|i| i.modifiers.shift && i.key_pressed(Key::F10))
}
pub(super) fn context_popup(target: &Response) -> Popup<'_> {
    let id = Popup::default_response_id(target);
    let key = id.with("keyboard origin");
    let fresh = target.has_focus()
        && target
            .ctx
            .input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10));
    if fresh {
        target.ctx.data_mut(|d| d.insert_temp(key, target.id));
        target.scroll_to_me(None);
    } else if target.secondary_clicked() {
        target.ctx.data_mut(|d| d.remove::<egui::Id>(key));
    }
    if fresh || target.ctx.data(|d| d.get_temp::<egui::Id>(key)).is_some() {
        Popup::menu(target).open_memory(fresh.then_some(true.into()))
    } else {
        Popup::context_menu(target)
    }
}

fn flyout(button: &Response) -> Popup<'_> {
    Popup::from_response(button)
        .id(button.id.with("flyout"))
        .align(egui::RectAlign::RIGHT_START)
        .gap(9.)
        .width(161.)
        .layout(egui::Layout::top_down(egui::Align::Min))
}

impl<T: Copy> Menu<T> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            divider: false,
        }
    }

    pub fn add(&mut self, action: T, icon: &'static str, label: impl Into<Cow<'static, str>>) {
        self.option(Some(action), icon, label, None, false);
    }

    pub fn option(
        &mut self,
        action: Option<T>,
        icon: &'static str,
        label: impl Into<Cow<'static, str>>,
        image: Option<egui::TextureId>,
        selected: bool,
    ) {
        self.entries.push(Entry {
            label: label.into(),
            icon,
            image,
            selected,
            choice: Choice::Action(action),
            divider: std::mem::take(&mut self.divider),
        });
    }

    pub fn divide(&mut self) {
        self.divider = !self.entries.is_empty();
    }

    // No empty panels or extra click for the last available action.
    pub fn panel(&mut self, icon: &'static str, label: &'static str, mut panel: Self) {
        let mut row = match panel.entries.len() {
            0 => return,
            1 => panel.entries.pop().unwrap(),
            _ => Entry {
                icon,
                image: None,
                selected: false,
                label: label.into(),
                choice: Choice::Panel(panel),
                divider: false,
            },
        };
        row.divider = std::mem::take(&mut self.divider);
        self.entries.push(row);
    }

    pub fn context(self, target: &Response) -> Option<T> {
        self.show(context_popup(target), None)
    }

    pub fn more(self, ui: &mut Ui, label: &str, enabled: bool, side: f32) -> Option<T> {
        let button = ui
            .add_enabled(
                enabled,
                egui::Button::new("")
                    .frame(false)
                    .min_size(vec2(side, side)),
            )
            .on_hover_text(label)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
        let hot =
            enabled && (button.has_focus() || button.hovered() || button.context_menu_opened());
        if hot {
            ui.painter()
                .rect_filled(button.rect, 5., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        chrome::icon(
            ui,
            "More",
            button.rect.center(),
            if hot {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            },
        );
        if !enabled || !(button.clicked() || button.context_menu_opened()) {
            return None;
        }
        self.show(
            Popup::menu(&button).align(egui::RectAlign::BOTTOM_END),
            None,
        )
    }

    pub fn show(self, popup: Popup<'_>, heading: Option<&str>) -> Option<T> {
        if self.entries.is_empty() {
            Popup::close_id(popup.ctx(), popup.get_id());
            return None;
        }
        let id = popup.get_id();
        let ctx = &popup.ctx().clone();
        let key = id.with("keyboard origin");
        let origin = ctx.data(|d| d.get_temp::<egui::Id>(key));
        let frame = egui::Frame::popup(&ctx.style())
            .inner_margin(4)
            .fill(ctx.style().visuals.window_fill)
            .stroke(ctx.style().visuals.window_stroke)
            .corner_radius(6)
            .shadow(egui::epaint::Shadow {
                offset: [0, 8],
                blur: 28,
                spread: 0,
                color: Color32::from_black_alpha(if ctx.style().visuals.dark_mode {
                    105
                } else {
                    42
                }),
            });
        let fresh = !popup.is_open() || ctx.input(|i| i.pointer.secondary_clicked());
        let mut choice = None;
        // Place the click target above both pages and dialogs, below the menu.
        // Closing a menu must never start a video or toggle a setting.
        let screen = ctx.content_rect();
        let outside = egui::Area::new(id.with("outside"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .movable(false)
            .sense(Sense::click())
            .show(ctx, |ui| ui.set_min_size(screen.size()))
            .response
            .layer_id;
        popup
            .frame(frame)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                // An outside click raises its area. Keep the menu above it on reopen.
                ctx.set_sublayer(outside, ui.layer_id());
                let key = id.with("menu panel");
                let MenuState {
                    mut panel,
                    crossing,
                } = if fresh {
                    MenuState::default()
                } else {
                    ui.data(|d| d.get_temp::<MenuState>(key))
                        .unwrap_or_default()
                };
                let (buttons, highlight) = self.rows(ui, heading);
                let moving = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
                let hover = buttons.iter().position(Response::hovered);
                let clicked = buttons.iter().position(Response::clicked);
                let mut focus_child = false;
                let mut back = false;
                if let Some(i) = panel {
                    back = ui.input_mut(|input| {
                        input.consume_key(Modifiers::NONE, Key::ArrowLeft)
                            || input.consume_key(Modifiers::NONE, Key::Escape)
                    });
                    if back
                        || !matches!(
                            self.entries.get(i).map(|e| &e.choice),
                            Some(Choice::Panel(_))
                        )
                    {
                        panel = None;
                        if let Some(button) = buttons.get(i) {
                            button.request_focus();
                        }
                    }
                }
                let mut defer = false;
                if let Some(i) = clicked.or(hover.filter(|_| (moving || crossing) && !back)) {
                    // Allow diagonal movement to the child menu. If the pointer
                    // stops over another row, switch to it after a short pause.
                    defer = clicked.is_none()
                        && panel.is_some_and(|open| {
                            open != i
                                && flyout(&buttons[open]).get_popup_rect().is_some_and(|rect| {
                                    ui.input(|input| {
                                        let pointer = &input.pointer;
                                        pointer.time_since_last_movement() < 0.16
                                            && if moving {
                                                pointer.is_moving_towards_rect(&rect)
                                            } else {
                                                crossing
                                            }
                                    })
                                })
                        });
                    if defer {
                        ui.ctx().request_repaint_after(Duration::from_millis(165));
                    } else {
                        match self.entries[i].choice {
                            Choice::Action(a) => {
                                panel = None;
                                if clicked.is_some() {
                                    choice = a;
                                }
                            }
                            Choice::Panel(_) => {
                                panel = Some(i);
                                focus_child = clicked.is_some()
                                    && !buttons[i].clicked_by(egui::PointerButton::Primary);
                            }
                        }
                    }
                }
                if panel.is_none() && !back {
                    let focus = navigate(ui, &buttons, fresh && origin.is_some(), fresh || moving);
                    if let Some(i) = focus
                        && matches!(self.entries[i].choice, Choice::Panel(_))
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight))
                    {
                        panel = Some(i);
                        focus_child = true;
                    }
                }
                let active = panel
                    .or_else(|| buttons.iter().position(Response::has_focus))
                    .or(hover);
                paint_selection(ui, &buttons, highlight, active);
                if let Some(i) = panel
                    && let Choice::Panel(sub) = &self.entries[i].choice
                {
                    let button = &buttons[i];
                    button.surrender_focus();
                    flyout(button).frame(frame).show(|ui| {
                        ctx.set_sublayer(outside, ui.layer_id());
                        let (items, mark) = sub.rows(ui, None);
                        let selected = navigate(ui, &items, focus_child, moving);
                        paint_selection(ui, &items, mark, selected);
                        for (item, child) in items.iter().zip(&sub.entries) {
                            if item.clicked()
                                && let Choice::Action(a) = child.choice
                            {
                                choice = a;
                            }
                        }
                    });
                    ui.data_mut(|d| {
                        d.insert_temp(
                            key,
                            MenuState {
                                panel,
                                crossing: defer,
                            },
                        )
                    });
                } else {
                    ui.data_mut(|d| d.remove::<MenuState>(key));
                }
                if choice.is_some() {
                    ui.close();
                }
            });
        if let Some(from) = origin
            && !Popup::is_id_open(ctx, id)
        {
            ctx.data_mut(|d| d.remove::<egui::Id>(key));
            if !ctx.input(|i| i.pointer.any_released()) {
                ctx.memory_mut(|m| m.request_focus(from));
            }
        }
        choice
    }

    fn rows(&self, ui: &mut Ui, heading: Option<&str>) -> (Vec<Response>, egui::layers::ShapeIdx) {
        let fg = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let font = FontId::proportional(12.);
        let labels: Vec<_> = self
            .entries
            .iter()
            .map(|e| {
                ui.painter()
                    .layout_no_wrap(e.label.to_string(), font.clone(), Color32::PLACEHOLDER)
            })
            .collect();
        let mut width = labels
            .iter()
            .zip(&self.entries)
            .map(|(text, entry)| {
                text.size().x
                    + if entry.selected || matches!(entry.choice, Choice::Panel(_)) {
                        67.
                    } else {
                        49.
                    }
            })
            .fold(151., f32::max)
            .ceil();
        if let Some(title) = heading {
            width = width.max(
                ui.painter()
                    .layout_no_wrap(title.into(), chrome::bold(11.), weak)
                    .size()
                    .x
                    + 23.,
            );
        }
        width = width.min(ui.ctx().content_rect().width() - 12.);
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.;
        if let Some(title) = heading {
            let (r, _) = ui.allocate_exact_size(vec2(width, 29.), Sense::hover());
            ui.painter().text(
                r.left_center() + vec2(10., 0.),
                Align2::LEFT_CENTER,
                title,
                chrome::bold(11.),
                weak,
            );
        }
        let mark = ui.painter().add(egui::Shape::Noop);
        let mut buttons = Vec::with_capacity(self.entries.len());
        for (i, (entry, label)) in self.entries.iter().zip(labels).enumerate() {
            if entry.divider || i == 0 && heading.is_some() {
                let (r, _) = ui.allocate_exact_size(vec2(width, 7.), Sense::hover());
                ui.painter().hline(
                    r.shrink(5.).x_range(),
                    r.center().y,
                    ui.visuals().window_stroke,
                );
            }
            let enabled = !matches!(entry.choice, Choice::Action(None));
            let response = ui.add_enabled(enabled, |ui: &mut Ui| {
                ui.allocate_response(vec2(width, 31.), Sense::click())
            });
            let rect = response.rect;
            let is_panel = matches!(entry.choice, Choice::Panel(_));
            let (response, fg, weak) = if enabled {
                (
                    response.on_hover_cursor(egui::CursorIcon::PointingHand),
                    fg,
                    weak,
                )
            } else {
                response.surrender_focus();
                (
                    response,
                    ui.visuals().disable(fg),
                    ui.visuals().disable(weak),
                )
            };
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &*entry.label)
            });
            let center = rect.left_center() + vec2(18., 0.);
            if let Some(image) = entry.image {
                let size = vec2(21., 21.);
                egui::Image::new((image, size))
                    .corner_radius(11)
                    .paint_at(ui, egui::Rect::from_center_size(center, size));
            } else {
                chrome::icon(ui, entry.icon, center, weak);
            }
            let end = if is_panel || entry.selected { 30. } else { 10. };
            if entry.selected {
                chrome::icon(ui, "Complete", rect.right_center() - vec2(15., 0.), fg);
            }
            if is_panel {
                let popup = flyout(&response);
                let left = popup.get_popup_rect().map_or_else(
                    || rect.right() + 170. > ui.ctx().content_rect().right(),
                    |child| child.center().x < rect.center().x,
                );
                chrome::icon(
                    ui,
                    if left { "Previous" } else { "Next" },
                    rect.right_center() - vec2(15., 0.),
                    weak,
                );
            }
            let start = rect.left_center() + vec2(36., -label.size().y * 0.5);
            if start.x + label.size().x > rect.right() - end {
                response.clone().on_hover_text(&*entry.label);
            }
            ui.painter()
                .with_clip_rect(rect.with_max_x(rect.right() - end))
                .galley(start, label, fg);
            buttons.push(response);
        }
        (buttons, mark)
    }
}

fn paint_selection(
    ui: &Ui,
    buttons: &[Response],
    mark: egui::layers::ShapeIdx,
    index: Option<usize>,
) {
    if let Some(button) = index.and_then(|i| buttons.get(i)).filter(|b| b.enabled()) {
        ui.painter().set(
            mark,
            egui::Shape::rect_filled(button.rect, 4., ui.visuals().widgets.hovered.weak_bg_fill),
        );
    }
}

// Only the active panel handles navigation. A stationary mouse must not
// override the focused row when switching from the pointer to the keyboard.
fn navigate(ui: &Ui, buttons: &[Response], first: bool, reset: bool) -> Option<usize> {
    let mut current = buttons.iter().position(Response::has_focus);
    if reset && let Some(i) = current.take() {
        buttons[i].surrender_focus();
    }
    let count = buttons.len();
    let next = ui.input_mut(|input| {
        let mut pressed = |key| input.consume_key(Modifiers::NONE, key);
        if first || pressed(Key::Home) {
            buttons.iter().position(Response::enabled)
        } else if pressed(Key::End) {
            buttons.iter().rposition(Response::enabled)
        } else if pressed(Key::ArrowDown) {
            let start = current.map_or(0, |i| i + 1);
            (0..count)
                .map(|n| (start + n) % count)
                .find(|&i| buttons[i].enabled())
        } else if pressed(Key::ArrowUp) {
            let start = current.unwrap_or(0) + count - 1;
            (0..count)
                .map(|n| (start - n) % count)
                .find(|&i| buttons[i].enabled())
        } else {
            None
        }
    });
    if let Some(i) = next {
        buttons[i].request_focus();
    }
    let focus = next.or(current);
    if let Some(i) = focus {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                buttons[i].id,
                egui::EventFilter {
                    vertical_arrows: true,
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    focus.or_else(|| buttons.iter().position(Response::hovered))
}
