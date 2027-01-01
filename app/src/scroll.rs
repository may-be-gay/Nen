//! Middle-button scrolling for all of Nen's vertical scroll areas.
use eframe::egui::{
    self, Context, Event, Id, PointerButton, Pos2, Rect, Ui, scroll_area::ScrollAreaOutput,
};

const DEAD_ZONE: f32 = 8.;
const DRAG_THRESHOLD: f32 = 12.;

#[derive(Default)]
pub(super) struct AutoScroll {
    motion: Option<Motion>,
    cancel_button: Option<PointerButton>,
}

#[derive(PartialEq)]
enum Gesture {
    Pressed,
    Dragging,
    Latched,
    Finishing,
}

struct Motion {
    origin: Pos2,
    y: f32,
    gesture: Gesture,
    target: Option<Target>,
    visible: bool,
}

struct Target {
    id: Id,
    offset: f32,
    limit: f32,
}

impl Motion {
    fn distance(&self) -> f32 {
        let dy = self.y - self.origin.y;
        if self.gesture == Gesture::Pressed && dy.abs() <= DRAG_THRESHOLD {
            return 0.;
        }
        dy.signum() * (dy.abs() - DEAD_ZONE).max(0.)
    }

    fn speed(&self, viewport: Rect) -> f32 {
        let dy = self.distance();
        let room = if dy > 0. {
            viewport.bottom() - self.y
        } else {
            self.y - viewport.top()
        };
        // Keep small moves precise. Near a window edge there may be very
        // little travel left, especially when starting low on the page.
        let edge = (1. - room / 48.).clamp(0., 1.);
        (dy * (4. + dy.abs() * (0.07 + 0.45 * edge * edge))).clamp(-30_000., 30_000.)
    }

    fn advance(&self, ui: &Ui, id: Id) -> Option<f32> {
        let target = self.target.as_ref()?;
        if target.id != id
            || !ui.is_enabled()
            || !ui.memory(|m| m.is_above_modal_layer(ui.layer_id()))
        {
            return None;
        }
        let speed = self.speed(ui.ctx().content_rect());
        // A layout retry belongs to the same frame.
        let dt = if ui.ctx().current_pass_index() == 0 && ui.input(|i| i.focused) {
            ui.input(|i| i.stable_dt.min(0.05))
        } else {
            0.
        };
        Some((target.offset + speed * dt).clamp(0., target.limit))
    }

    fn track<R>(&mut self, ui: &Ui, area: &ScrollAreaOutput<R>, page_left: Option<f32>) {
        let limit = area.content_size.y - area.inner_rect.height();
        if limit <= 0. || !ui.is_enabled() {
            return;
        }
        if let Some(target) = &self.target {
            // Test the hit area only on press. A tooltip or a change in row
            // layout must not take the gesture away from the selected list.
            if target.id != area.id
                || (self.gesture == Gesture::Finishing && ui.ctx().current_pass_index() == 0)
                || !ui.memory(|m| m.is_above_modal_layer(ui.layer_id()))
            {
                return;
            }
            if self.gesture == Gesture::Pressed && self.distance() != 0. {
                self.gesture = Gesture::Dragging;
            }
        } else {
            let mut bounds = area.inner_rect.intersect(ui.clip_rect());
            if let Some(left) = page_left {
                // The sidebar draws first and takes the gesture if it overflows.
                // Otherwise include it and both page margins in the main view.
                bounds.min.x = left;
                bounds.max.x = ui.ctx().content_rect().right();
            }
            if !bounds.contains(self.origin)
                || ui.ctx().layer_id_at(self.origin) != Some(ui.layer_id())
            {
                return;
            }
        }
        // Children finish first. Stay with the innermost scrollable list,
        // even if the pointer moves outside it or it reaches either end.
        let offset = area.state.offset.y;
        self.target = Some(Target {
            id: area.id,
            offset,
            limit,
        });
        self.visible = true;
        let dy = self.distance();
        if self.gesture == Gesture::Finishing
            || (ui.input(|i| i.focused)
                && ((dy > 0. && offset < limit) || (dy < 0. && offset > 0.)))
        {
            ui.ctx().request_repaint();
        }
    }
}

impl egui::Plugin for AutoScroll {
    fn debug_name(&self) -> &'static str {
        "Middle button scroll"
    }

    fn input_hook(&mut self, input: &mut egui::RawInput) {
        // Windows can deliver the activating click before the focus event.
        // Handle focus loss in event order so that click is never discarded.
        let mut pointer_gone = false;
        // Consume the gesture before egui can start a widget drag or select
        // the button under a click that was only meant to stop scrolling.
        input.events.retain(|event| {
            match *event {
                Event::PointerButton {
                    button: PointerButton::Middle,
                    pressed,
                    pos,
                    ..
                } => {
                    pointer_gone = false;
                    if pressed {
                        if self.motion.take().is_none() {
                            self.motion = Some(Motion {
                                origin: pos,
                                y: pos.y,
                                gesture: Gesture::Pressed,
                                target: None,
                                visible: false,
                            });
                        }
                    } else if let Some(m) = &mut self.motion {
                        match m.gesture {
                            Gesture::Dragging => self.motion = None,
                            Gesture::Pressed => {
                                // If the entire drag arrived before the first
                                // scroll frame, apply it once. Ignore click jitter.
                                if (pos.y - m.origin.y).abs() > DRAG_THRESHOLD {
                                    m.y = pos.y;
                                    m.gesture = Gesture::Finishing;
                                } else {
                                    m.y = m.origin.y;
                                    m.gesture = Gesture::Latched;
                                }
                            }
                            Gesture::Latched | Gesture::Finishing => {}
                        }
                    }
                    return false;
                }
                Event::PointerMoved(pos) => {
                    pointer_gone = false;
                    if let Some(m) = &mut self.motion
                        && m.gesture != Gesture::Finishing
                    {
                        m.y = pos.y;
                    }
                }
                Event::PointerButton {
                    button,
                    pressed: true,
                    ..
                } if self.motion.is_some() => {
                    self.motion = None;
                    self.cancel_button = Some(button);
                    return false;
                }
                Event::PointerButton {
                    button,
                    pressed: false,
                    ..
                } if self.cancel_button == Some(button) => {
                    self.cancel_button = None;
                    return false;
                }
                Event::Key {
                    key, pressed: true, ..
                } if self.motion.is_some() => {
                    self.motion = None;
                    return key != egui::Key::Escape;
                }
                Event::PointerGone => pointer_gone = true,
                Event::WindowFocused(false) => *self = Self::default(),
                Event::MouseWheel { unit, delta, .. } if self.motion.is_some() => {
                    // Some wheels emit a fraction of a tick on button press.
                    let threshold = match unit {
                        egui::MouseWheelUnit::Point => 1.,
                        egui::MouseWheelUnit::Line => 0.1,
                        egui::MouseWheelUnit::Page => f32::EPSILON,
                    };
                    if delta.length() < threshold {
                        return false;
                    }
                    self.motion = None;
                }
                _ => {}
            }
            true
        });
        // A captured drag can leave the window and deliver another pointer
        // position in the same batch. Only cancel if the pointer stayed gone.
        if pointer_gone {
            self.motion = None;
        }
    }

    fn on_end_pass(&mut self, ctx: &Context) {
        let Some(m) = &mut self.motion else { return };
        if !std::mem::take(&mut m.visible) || ctx.input(|i| i.pointer.any_down()) {
            self.motion = None;
            return;
        }
        if m.gesture != Gesture::Finishing {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
    }
}

pub(super) struct Area(egui::ScrollArea, Id);

pub(super) fn vertical_scroll() -> Area {
    use egui::scroll_area::ScrollSource;
    let salt = "scroll_area";
    Area(
        egui::ScrollArea::vertical()
            .id_salt(salt)
            .scroll_source(ScrollSource::MOUSE_WHEEL | ScrollSource::SCROLL_BAR),
        Id::new(salt),
    )
}

impl Area {
    pub(super) fn id_salt(self, salt: impl std::hash::Hash) -> Self {
        Self(self.0.id_salt(&salt), Id::new(salt))
    }

    pub(super) fn auto_shrink(self, axes: [bool; 2]) -> Self {
        Self(self.0.auto_shrink(axes), self.1)
    }

    pub(super) fn max_height(self, height: f32) -> Self {
        Self(self.0.max_height(height), self.1)
    }

    pub(super) fn scroll_bar_rect(self, rect: Rect) -> Self {
        Self(self.0.scroll_bar_rect(rect), self.1)
    }

    pub(super) fn scroll_bar_visibility(
        self,
        mode: egui::scroll_area::ScrollBarVisibility,
    ) -> Self {
        Self(self.0.scroll_bar_visibility(mode), self.1)
    }

    pub(super) fn vertical_scroll_offset(self, y: f32) -> Self {
        Self(self.0.vertical_scroll_offset(y), self.1)
    }

    pub(super) fn stick_to_bottom(self, stick: bool) -> Self {
        Self(self.0.stick_to_bottom(stick), self.1)
    }

    fn render<R>(
        self,
        ui: &mut Ui,
        page_left: Option<f32>,
        draw: impl FnOnce(egui::ScrollArea, &mut Ui) -> ScrollAreaOutput<R>,
    ) -> ScrollAreaOutput<R> {
        let scroll = ui.ctx().plugin_or_default::<AutoScroll>();
        // Apply movement before layout so egui updates the scrollbar, visible
        // rows and chat log's stick-to-bottom state together.
        let view = if let Some(y) = scroll
            .lock()
            .motion
            .as_ref()
            .and_then(|m| m.advance(ui, ui.make_persistent_id(self.1)))
        {
            self.0.stick_to_bottom(false).vertical_scroll_offset(y)
        } else {
            self.0
        };
        let area = draw(view, ui);
        if let Some(motion) = &mut scroll.lock().motion {
            motion.track(ui, &area, page_left);
        }
        area
    }

    pub(super) fn show<R>(
        self,
        ui: &mut Ui,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> ScrollAreaOutput<R> {
        self.render(ui, None, |area, ui| area.show(ui, contents))
    }

    pub(super) fn show_page<R>(
        self,
        ui: &mut Ui,
        left: f32,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> ScrollAreaOutput<R> {
        self.render(ui, Some(left), |area, ui| area.show(ui, contents))
    }

    pub(super) fn show_rows<R>(
        self,
        ui: &mut Ui,
        row_height: f32,
        rows: usize,
        contents: impl FnOnce(&mut Ui, std::ops::Range<usize>) -> R,
    ) -> ScrollAreaOutput<R> {
        self.render(ui, None, |area, ui| {
            area.show_rows(ui, row_height, rows, contents)
        })
    }
}
