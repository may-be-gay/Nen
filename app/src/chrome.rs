use super::*;
use egui::{Align, Align2, FontFamily, FontId, Pos2, Rect, StrokeKind, vec2};

const ICON_ATLAS: &str = "icon atlas";

pub(super) fn clear_profile_data(ctx: &Context) {
    // Keep only the bundled artwork. Clear text undo, selection and scroll state.
    if let Some(scroll) = ctx.plugin_opt::<super::scroll::AutoScroll>() {
        *scroll.lock() = Default::default();
    }
    ctx.data_mut(|data| {
        let id = egui::Id::new(ICON_ATLAS);
        let atlas = data.get_temp::<egui::TextureHandle>(id);
        data.clear();
        if let Some(atlas) = atlas {
            data.insert_temp(id, atlas);
        }
    });
}

pub(super) use super::scroll::vertical_scroll;

// Match CSS ease, cubic-bezier(.25,.1,.25,1). First solve for time,
// then evaluate progress on the same curve.
fn ease(x: f32) -> f32 {
    let mut t = x;
    for _ in 0..5 {
        let error = ((t - 0.75) * t + 0.75) * t - x;
        t = (t - error / (3. * t * t - 1.5 * t + 0.75)).clamp(0., 1.);
    }
    ((-1.7 * t + 2.4) * t + 0.3) * t
}
pub(super) fn reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    static REDUCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REDUCED.get_or_init(|| {
        let mut enabled = 1i32;
        // SAFETY: Windows writes one BOOL for this action.
        unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0);
        }
        enabled == 0
    })
}
pub(super) fn transition(ctx: &Context, id: egui::Id, on: bool, seconds: f32) -> f32 {
    if reduced_motion() {
        return if on { 1. } else { 0. };
    }
    ctx.animate_bool_with_time_and_easing(id, on, seconds, ease)
}
pub(super) fn fonts(ctx: &Context) {
    let mut defs = egui::FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");
    let mut bold = defs.families[&FontFamily::Proportional].clone();
    for (file, name) in [("segoeui.ttf", "Segoe"), ("seguisb.ttf", "Segoe Semibold")] {
        if let Ok(bytes) = fs::read(dir.join(file)) {
            defs.font_data
                .insert(name.into(), egui::FontData::from_owned(bytes).into());
            if file == "segoeui.ttf" {
                defs.families
                    .get_mut(&FontFamily::Proportional)
                    .unwrap()
                    .insert(0, name.into());
            } else {
                bold.insert(0, name.into());
            }
        }
    }
    // Segoe UI lacks Japanese titles and release names. Use a system CJK
    // fallback after Latin and symbol fonts when the language pack is present.
    for file in ["YuGothR.ttc", "msgothic.ttc", "msyh.ttc", "malgun.ttf"] {
        if let Ok(bytes) = fs::read(dir.join(file)) {
            defs.font_data
                .insert("CJK".into(), egui::FontData::from_owned(bytes).into());
            defs.families
                .get_mut(&FontFamily::Proportional)
                .unwrap()
                .push("CJK".into());
            bold.push("CJK".into());
            break;
        }
    }
    let mut heavy = bold.clone();
    if let Ok(bytes) = fs::read(dir.join("segoeuib.ttf")) {
        defs.font_data.insert(
            "Segoe Bold".into(),
            egui::FontData::from_owned(bytes).into(),
        );
        heavy.insert(0, "Segoe Bold".into());
    }
    defs.families.insert(FontFamily::Name("bold".into()), heavy);
    defs.families
        .insert(FontFamily::Name("heading".into()), bold);
    ctx.set_fonts(defs);
    let texture = icon_atlas(ctx, "Nen icons", include_bytes!("ui-icons.png"));
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(ICON_ATLAS), texture));
}

// Each cell contains a monochrome 48px icon. The renderer applies the theme colour.
pub(super) fn icon_atlas(ctx: &Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let mask = image::load_from_memory(bytes)
        .expect("bundled icons")
        .to_rgba8();
    let atlas = egui::ColorImage::from_rgba_unmultiplied(
        [mask.width() as usize, mask.height() as usize],
        mask.as_raw(),
    );
    ctx.load_texture(name, atlas, egui::TextureOptions::LINEAR)
}

pub(super) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("heading".into()))
}
// Layout measurements use Nen at zoom level -0.5. Chromium uses powers of 1.2.
pub(super) fn scale(steps: i8) -> f32 {
    1.2_f32.powf((f32::from(steps.clamp(-6, 6)) + 1.) / 2.)
}
impl App {
    pub(super) fn notifications(&mut self, ctx: &Context) {
        // Source dialogs display their own status and retry messages.
        if matches!(
            self.dialog,
            Some(
                Dialog::Continuing
                    | Dialog::Finding
                    | Dialog::Resuming
                    | Dialog::SourceError
                    | Dialog::Sources
            )
        ) {
            self.toast = None;
            return;
        }
        let update_height = self.update_notification(ctx);
        let now = ctx.input(|i| i.time);
        if !self.notice.is_empty() {
            self.toast = Some((std::mem::take(&mut self.notice), now));
        }
        let Some((message, start)) = &self.toast else {
            return;
        };
        let age = (now - start).max(0.);
        if age >= 3.25 {
            self.toast = None;
            return;
        }
        let opacity = if reduced_motion() {
            1.
        } else {
            ease((age * 4.).min(1.) as f32) - ease(((age - 3.) * 4.).clamp(0., 1.) as f32)
        };
        if !reduced_motion() && !(0.25..3.).contains(&age) {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_secs_f64(
                (if reduced_motion() { 3.25 } else { 3. }) - age,
            ));
        }
        let mut close = false;
        let mut jump = false;
        let extras = !self.lib.private && message == credits::OFFER;
        let undo = !self.lib.private && message == "Hidden from suggestions · Undo";
        let actionable = self
            .schedule
            .notice_target
            .as_ref()
            .is_some_and(|(s, ..)| s == message)
            && !self.lib.private;
        egui::Area::new(egui::Id::new("notification"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0., -22. - update_height))
            .movable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                ui.set_max_width((ctx.content_rect().width() - 32.).clamp(120., 475.));
                egui::Frame::NONE
                    .fill(ui.visuals().window_fill)
                    .stroke(ui.visuals().window_stroke)
                    .corner_radius(7.)
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 9,
                        top: 11,
                        bottom: 11,
                    })
                    .show(ui, |ui| {
                        let text = ui.painter().layout(
                            message.clone(),
                            FontId::proportional(12.),
                            ui.visuals().text_color(),
                            ui.available_width() - 28.,
                        );
                        let (r, response) = ui.allocate_exact_size(
                            vec2(text.size().x + 27., text.size().y.max(22.)),
                            egui::Sense::hover(),
                        );
                        ui.painter().galley(
                            r.left_center() - vec2(0., text.size().y / 2.),
                            text,
                            ui.visuals().text_color(),
                        );
                        let hit = Rect::from_center_size(
                            r.right_center() - vec2(11., 0.),
                            vec2(22., 22.),
                        );
                        if actionable || undo || extras {
                            let area =
                                Rect::from_min_max(r.min, egui::pos2(hit.left(), r.bottom()));
                            jump = ui
                                .interact(area, response.id.with("open"), egui::Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(if undo {
                                    "Restore suggestion"
                                } else if extras {
                                    "View extras"
                                } else {
                                    "Go to first unwatched episode"
                                })
                                .clicked();
                        }
                        icon(ui, "Close", hit.center(), ui.visuals().text_color());
                        close = ui
                            .interact(hit, response.id.with("close"), egui::Sense::click())
                            .on_hover_text("Dismiss notification")
                            .clicked();
                    });
            });
        if jump {
            if extras {
                self.open_extras(ctx)
            } else if undo {
                self.undo_hide()
            } else {
                self.open_alert();
            }
        }
        if close || jump {
            self.toast = None;
            ctx.request_repaint();
        }
    }
    pub(super) fn startup_overlay(&mut self, ctx: &Context) {
        let Some(start) = self.startup_time else {
            return;
        };
        let progress = ((ctx.input(|i| i.time) - start) / 0.28).clamp(0., 1.) as f32;
        if progress >= 1. {
            self.startup_time = None;
            return;
        }
        let screen = ctx.content_rect();
        let mut painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("startup"),
        ));
        painter.set_opacity(1. - ease(progress));
        let visuals = &ctx.style().visuals;
        painter.rect_filled(screen, 0., visuals.panel_fill);
        painter.text(
            screen.center() - vec2(0., 24.),
            Align2::CENTER_CENTER,
            "Nen",
            bold(73.),
            visuals.text_color(),
        );
        painter.text(
            screen.center() + vec2(0., 52.),
            Align2::CENTER_CENTER,
            dialogs::loading_marker(ctx),
            FontId::monospace(25.5),
            visuals.text_color(),
        );
        ctx.request_repaint();
    }
    pub(super) fn desktop_zoom(&mut self, ctx: &Context) {
        let old = self.profiles.zoom_steps.clamp(-6, 6);
        let new = ctx.input_mut(|i| {
            let ctrl = egui::Modifiers::COMMAND;
            if i.consume_key(ctrl, egui::Key::Num0) {
                0
            } else if i.consume_key(ctrl, egui::Key::Minus) {
                (old - 1).max(-6)
            } else if i.consume_key(ctrl, egui::Key::Plus) || i.consume_key(ctrl, egui::Key::Equals)
            {
                (old + 1).min(6)
            } else {
                old
            }
        });
        if new != old {
            self.profiles.zoom_steps = new;
            ctx.set_zoom_factor(scale(new));
            if !self.lib.private
                && let Err(e) = self.profiles.save(&self.root)
            {
                self.notice = e.to_string();
            }
        }
    }
}
// All poster views use the Home breakpoints, including expanded shelves.
pub(super) fn poster_grid(viewport: f32, available: f32) -> (usize, f32, f32) {
    let css = viewport * scale(0);
    let columns = if css >= 1600. {
        9
    } else if css <= 1100. {
        3
    } else {
        6
    };
    let gap = 16.;
    let width = ((available - gap * (columns - 1) as f32) / columns as f32).max(1.);
    (columns, width, gap)
}

// Friend names belong to the avatar, not the poster's delayed tooltip.
// Draw just above it, with the same spacing as the desktop friend label.
pub(super) fn friend_label(ui: &Ui, avatar: Rect, name: &str) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        ui.id().with("friend name"),
    ));
    let text = painter.layout(
        name.to_owned(),
        FontId::proportional(12.),
        ui.visuals().text_color(),
        132.,
    );
    let size = text.size() + vec2(18., 12.);
    let screen = ui.ctx().content_rect().shrink(4.);
    let left = avatar
        .left()
        .min(screen.right() - size.x)
        .max(screen.left());
    let top = (avatar.top() - 7. - size.y).max(screen.top());
    let panel = Rect::from_min_size(egui::pos2(left, top), size);
    let shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(119),
    };
    painter.add(shadow.as_shape(panel, 5));
    painter.rect_filled(panel, 5., ui.visuals().window_fill);
    painter.galley(panel.min + vec2(9., 6.), text, ui.visuals().text_color());
}

pub(super) fn text_line(ui: &Ui, area: Rect, label: &str, font: FontId, color: Color32) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, color);
    job.wrap.max_width = area.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let value = ui.painter().layout_job(job);
    let clipped = value.elided;
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(area))
        .galley(
            area.left_center() - vec2(0., value.size().y * 0.5),
            value,
            color,
        );
    clipped
}

pub(super) fn tab(ui: &mut Ui, label: &str, active: bool) -> bool {
    use egui::Sense;
    let text = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.),
        ui.visuals().text_color(),
    );
    let (rect, button) = ui.allocate_exact_size(vec2(text.size().x + 16., 32.), Sense::click());
    let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = chrome::transition(
        ui.ctx(),
        button.id.with("tab"),
        button.hovered() || button.has_focus() || active,
        0.12,
    );
    let color = ui
        .visuals()
        .weak_text_color()
        .lerp_to_gamma(ui.visuals().text_color(), hover);
    ui.painter()
        .galley_with_override_text_color(rect.center() - text.size() * 0.5, text, color);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(2_f32, ui.visuals().hyperlink_color.gamma_multiply(hover)),
    );
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    button.clicked()
}

pub(super) fn quiet_button(ui: &mut Ui, label: &str, next: bool) -> bool {
    quiet_link(ui, label, next.then_some(LinkArrow::Next))
}

// Keep secondary actions on the same baseline as tabs. On narrow rows the
// icon keeps its hit area and accessible name, even when the text is hidden.
pub(super) fn tool(
    ui: &mut Ui,
    key: &str,
    label: &str,
    compact: bool,
    selected: bool,
) -> egui::Response {
    let text = (!compact).then(|| {
        ui.painter().layout_no_wrap(
            label.to_owned(),
            FontId::proportional(12.),
            ui.visuals().text_color(),
        )
    });
    let width = text.as_ref().map_or(32., |t| t.size().x.ceil() + 39.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.), egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            response.enabled(),
            selected,
            label,
        )
    });
    let hover = transition(
        ui.ctx(),
        response.id.with("tool"),
        response.hovered() || response.has_focus(),
        0.12,
    );
    let v = ui.visuals();
    if hover > 0. || selected {
        ui.painter().rect_filled(
            rect.shrink2(vec2(0., 2.)),
            4.,
            v.widgets
                .hovered
                .bg_fill
                .gamma_multiply(if selected { 0.8 } else { hover }),
        );
    }
    let color = if selected {
        v.hyperlink_color
    } else {
        v.weak_text_color().lerp_to_gamma(v.text_color(), hover)
    };
    icon(ui, key, rect.left_center() + vec2(16., 0.), color);
    if let Some(text) = text {
        ui.painter().galley_with_override_text_color(
            rect.left_center() + vec2(30., -text.size().y * 0.5),
            text,
            color,
        );
        response
    } else {
        response.on_hover_text(label)
    }
}

pub(super) fn disclosure(ui: &mut Ui, collapsed: &str, expanded: &str, open: bool) -> bool {
    let (label, other) = if open {
        (expanded, collapsed)
    } else {
        (collapsed, expanded)
    };
    quiet_link(ui, label, Some(LinkArrow::Toggle { open, other }))
}

pub(super) fn external_link(ui: &mut Ui, label: &str, url: impl Into<String>) {
    if quiet_link(ui, label, Some(LinkArrow::External)) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url.into()));
    }
}

enum LinkArrow<'a> {
    Next,
    External,
    Toggle { open: bool, other: &'a str },
}

fn quiet_link(ui: &mut Ui, label: &str, arrow: Option<LinkArrow<'_>>) -> bool {
    let layout = |text: &str| {
        ui.painter().layout_no_wrap(
            text.to_owned(),
            FontId::proportional(13.),
            ui.visuals().text_color(),
        )
    };
    let galley = layout(label);
    let mut width = galley.size().x;
    // Keep the adjacent link in place when the label changes.
    if let Some(LinkArrow::Toggle { other, .. }) = &arrow {
        width = width.max(layout(other).size().x);
    }
    let size = if arrow.is_some() {
        vec2(width + 20., 33.)
    } else {
        vec2(width, 29.)
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let active = response.hovered() || response.has_focus();
    let t = transition(ui.ctx(), response.id.with("link"), active, 0.12);
    let color = ui
        .visuals()
        .weak_text_color()
        .lerp_to_gamma(ui.visuals().text_color(), t);
    let end = rect.left() + galley.size().x;
    let center = rect.right_center() - vec2(8., 0.);
    match arrow {
        Some(LinkArrow::Next) => icon(ui, "Next", center, color),
        Some(LinkArrow::External) => icon(ui, "External", center, color),
        Some(LinkArrow::Toggle { open, .. }) => chevron(ui, response.id, center, open, color),
        None => {}
    }
    ui.painter().galley_with_override_text_color(
        rect.left_center() - vec2(0., galley.size().y / 2.),
        galley,
        color,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if active {
        ui.painter().hline(
            rect.left()..=end,
            rect.center().y + 8.,
            egui::Stroke::new(1_f32, color),
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub(super) fn chevron(ui: &Ui, id: egui::Id, center: Pos2, open: bool, color: Color32) {
    let t = transition(ui.ctx(), id.with("rotate"), open, 0.15);
    let rotation = egui::emath::Rot2::from_angle(t * std::f32::consts::PI);
    let points = [vec2(-4.5, -2.), vec2(0., 2.5), vec2(4.5, -2.)].map(|v| center + rotation * v);
    ui.painter()
        .add(egui::Shape::line(points.to_vec(), (1., color)));
}

fn pencil_icon(painter: &egui::Painter, center: Pos2, color: Color32) {
    let point = |x, y| center + (vec2(x, y) - vec2(12., 12.)) * 0.61;
    let pen = (1., color);
    painter.add(egui::Shape::closed_line(
        vec![
            point(3., 21.),
            point(8., 20.),
            point(21., 7.),
            point(21., 4.),
            point(18., 2.),
            point(16., 2.),
            point(3., 15.),
        ],
        pen,
    ));
    painter.line_segment([point(16., 3.), point(21., 8.)], pen);
}

pub(super) fn bell_icon(p: &egui::Painter, c: Pos2, color: Color32, active: bool) {
    let stroke = egui::Stroke::new(1.2_f32, color);
    let points = [
        (-6.3, 4.),
        (-4.8, 1.),
        (-4.8, -1.5),
        (-4.3, -3.8),
        (-2.8, -5.4),
        (0., -6.2),
        (2.8, -5.4),
        (4.3, -3.8),
        (4.8, -1.5),
        (4.8, 1.),
        (6.3, 4.),
    ]
    .into_iter()
    .map(|(x, y)| c + vec2(x, y))
    .collect();
    p.add(egui::Shape::Path(egui::epaint::PathShape {
        points,
        closed: true,
        stroke: stroke.into(),
        fill: if active {
            color.gamma_multiply(0.36)
        } else {
            Color32::TRANSPARENT
        },
    }));
    p.line_segment([c + vec2(-1.4, 6.4), c + vec2(1.4, 6.4)], stroke);
}

pub(super) fn icon(ui: &Ui, key: &str, c: Pos2, color: Color32) {
    let p = ui.painter();
    let pen = (1.1, color);
    let line = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| c + vec2(x, y)).collect(),
            pen,
        ));
    };
    match key {
        "Settings" | "App" => {
            for side in [-1., 1.] {
                let knob = c + vec2(2.25 * side, 3.75 * side);
                p.hline((c.x - 6.)..=(c.x + 6.), knob.y, (1.25, color));
                p.circle_filled(knob, 2.5, color);
            }
        }
        "Report" | "Feedback" => {
            line(&[
                (-5., 7.),
                (-5., -6.),
                (0., -6.),
                (1., -4.5),
                (6., -4.5),
                (6., 2.),
                (1., 2.),
                (0., 0.5),
                (-5., 0.5),
            ]);
        }
        "Hide user" => {
            p.circle_stroke(c, 6.6, pen);
            line(&[(-4.5, -4.5), (4.5, 4.5)]);
        }
        "Hide filler" | "Show filler" => {
            line(&[
                (-7., -5.5),
                (7., -5.5),
                (1.5, 1.),
                (1.5, 5.),
                (-1.5, 6.5),
                (-1.5, 1.),
                (-7., -5.5),
            ]);
            if key == "Show filler" {
                line(&[(-7., -7.), (7., 7.)]);
            }
        }
        "Refresh" => {
            // Keep the two arrows apart even at the smallest menu scale.
            for s in [-1., 1.] {
                let at = |x: f32, y: f32| c + vec2(s * x, s * y);
                p.add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [at(-6.4, -1.8), at(-4.5, -7.7), at(2., -8.3), at(6.4, -2.2)],
                    false,
                    Color32::TRANSPARENT,
                    pen,
                ));
                p.add(egui::Shape::line(
                    vec![at(6.4, -6.3), at(6.4, -2.2), at(2.3, -2.2)],
                    pen,
                ));
            }
        }
        "Add" => {
            line(&[(-5.5, 0.), (5.5, 0.)]);
            line(&[(0., -5.5), (0., 5.5)]);
        }
        "Join" => {
            line(&[(1., -6.5), (6., -6.5), (6., 6.5), (1., 6.5)]);
            line(&[(-7., 0.), (2., 0.)]);
            line(&[(-1.5, -3.5), (2., 0.), (-1.5, 3.5)]);
        }
        "OpenLink" => {
            line(&[(-3.5, 3.5), (3.5, -3.5)]);
            line(&[(-3., -3.5), (3.5, -3.5), (3.5, 3.)]);
        }
        "Compare" => {
            for (x, height) in [(-4.5, 4.), (4.5, 8.)] {
                let bar = Rect::from_center_size(c + vec2(x, 0.), vec2(6., 12.));
                p.rect_filled(bar.with_min_y(bar.bottom() - height), 1., color);
                p.rect_stroke(bar, 1.5, pen, StrokeKind::Middle);
            }
        }
        "Copy" => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(1.8, 1.8), vec2(10., 10.)),
                2.,
                pen,
                StrokeKind::Middle,
            );
            line(&[
                (-5.5, 3.),
                (-6.5, 2.),
                (-6.5, -5.),
                (-5., -6.5),
                (2., -6.5),
                (3., -5.5),
            ]);
        }
        "Phone" => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(9., 15.)),
                2.,
                pen,
                StrokeKind::Middle,
            );
            line(&[(-1.2, 4.8), (1.2, 4.8)]);
        }
        "Music" => {
            line(&[(-3.8, 4.2), (-3.8, -4.), (5.5, -6.5), (5.5, 2.4)]);
            line(&[(-3.8, -1.4), (5.5, -3.9)]);
            for (x, y) in [(-5.6, 4.5), (3.7, 2.7)] {
                p.circle_stroke(c + vec2(x, y), 1.95, pen);
            }
        }
        "Studio" => {
            line(&[(-7., 6.5), (7., 6.5)]);
            line(&[(-5.5, 6.5), (-5.5, -6.5), (2., -6.5), (2., 6.5)]);
            line(&[(2., -2.), (5.5, -2.), (5.5, 6.5)]);
            for x in [-3.2, -0.5] {
                for y in [-3.3, -0.4, 2.5] {
                    p.circle_filled(c + vec2(x, y), 0.75, color);
                }
            }
        }
        "Share" => {
            for (x, y) in [(-5., 0.), (5., -5.), (5., 5.)] {
                p.circle_stroke(c + vec2(x, y), 2.2, pen);
            }
            line(&[(3., -4.), (-3., -0.8)]);
            line(&[(3., 4.), (-3., 0.8)]);
        }
        "Calendar" => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(0., 0.8), vec2(14., 12.)),
                2.,
                pen,
                StrokeKind::Middle,
            );
            for x in [-3.5, 3.5] {
                line(&[(x, -7.), (x, -3.5)]);
            }
            line(&[(-6.5, -1.4), (6.5, -1.4)]);
            for x in [-3., 0., 3.] {
                p.circle_filled(c + vec2(x, 2.5), 0.75, color);
            }
        }
        "Statistics" => {
            for (x, h) in [(-5., 6.), (0., 13.), (5., 9.)] {
                p.rect_filled(
                    Rect::from_min_size(c + vec2(x - 1.25, 6.5 - h), vec2(2.5, h)),
                    1.,
                    color,
                );
            }
        }
        "Smart lists" => {
            line(&[(-7., -3.), (0., -6.5), (7., -3.), (0., 0.5), (-7., -3.)]);
            for y in [0.2, 3.3] {
                line(&[(-7., y), (0., y + 3.5), (7., y)]);
            }
        }
        "Edit" => pencil_icon(p, c, color),
        "More" => {
            for x in [-5., 0., 5.] {
                p.circle_filled(c + vec2(x, 0.), 1.25, color);
            }
        }
        "Complete" | "Remove" => {
            p.circle_stroke(c, 6.6, pen);
            if key == "Complete" {
                line(&[(-3.4, 0.), (-1., 2.4), (3.4, -2.2)]);
            } else {
                line(&[(-3.2, 0.), (3.2, 0.)]);
            }
        }
        "Reset" => {
            let arc: Vec<_> = (0..=20)
                .map(|i| c + Vec2::angled(-2.62 + i as f32 * 0.268) * 6.2)
                .collect();
            p.add(egui::Shape::line(arc, pen));
            line(&[(-5.7, -6.7), (-5.7, -2.7), (-1.7, -2.7)]);
            line(&[(0., -3.4), (0., 0.), (2.7, 1.7)]);
        }
        "Source" => {
            for y in [-3.6, 3.6] {
                p.rect_stroke(
                    Rect::from_center_size(c + vec2(0., y), vec2(14., 4.8)),
                    1.2,
                    pen,
                    StrokeKind::Middle,
                );
                p.circle_filled(c + vec2(-4., y), 0.85, color);
            }
        }
        "Note" => {
            line(&[
                (-5.5, -6.5),
                (5.5, -6.5),
                (5.5, 2.3),
                (1.3, 6.5),
                (-5.5, 6.5),
                (-5.5, -6.5),
            ]);
            line(&[(1.3, 6.5), (1.3, 2.3), (5.5, 2.3)]);
            line(&[(-2.8, -3.), (2.8, -3.)]);
            line(&[(-2.8, 0.), (1., 0.)]);
        }
        "Bell" | "Mute bell" => {
            bell_icon(p, c, color, false);
            if key == "Mute bell" {
                line(&[(-7., -7.), (7., 7.)]);
            }
        }
        "Queue" | "Queue remove" | "Queue up" | "Queue down" => {
            let arrow = matches!(key, "Queue up" | "Queue down");
            for y in [-4.6, 0., 4.6] {
                let x = if y < 0. && !arrow { 5. } else { -1.5 };
                line(&[(-7., y), (x, y)]);
            }
            if arrow {
                let y = if key == "Queue up" { -5. } else { 5. };
                line(&[(4., -y), (4., y)]);
                line(&[(0.8, y * 0.33), (4., y), (7.2, y * 0.33)]);
            } else {
                line(&[(1., 2.), (7., 2.)]);
                if key == "Queue" {
                    line(&[(4., -1.), (4., 5.)]);
                }
            }
        }
        "Audio" => {
            for (x, y) in [(-6., 1.8), (-3., 4.), (0., 6.5), (3., 3.), (6., 1.5)] {
                line(&[(x, -y), (x, y)]);
            }
        }
        "Cloud" => {
            line(&[
                (-4., 4.7),
                (-6.4, 3.6),
                (-7.2, 1.7),
                (-7., -0.3),
                (-5.7, -1.8),
                (-4.6, -2.2),
                (-3.9, -4.1),
                (-2., -5.3),
                (0.5, -5.4),
                (2.5, -4.4),
                (3.7, -2.6),
                (3.9, -1.4),
                (5.5, -1.),
                (6.9, 0.3),
                (7.1, 2.),
                (6.1, 3.9),
                (4., 4.7),
                (-4., 4.7),
            ]);
        }
        _ => atlas_or_control_icon(ui, key, c, color),
    }
}

fn atlas_or_control_icon(ui: &Ui, key: &str, c: Pos2, color: Color32) {
    let p = ui.painter();
    let pen = (1.1, color);
    if key == "Storage" {
        p.add(egui::Shape::line(
            vec![
                c + vec2(-7., 0.),
                c + vec2(-4.8, -5.5),
                c + vec2(4.8, -5.5),
                c + vec2(7., 0.),
            ],
            pen,
        ));
        p.rect_stroke(
            Rect::from_center_size(c + vec2(0., 2.8), vec2(14., 5.6)),
            1.4,
            pen,
            StrokeKind::Middle,
        );
        for x in [-4., -1.] {
            p.circle_filled(c + vec2(x, 2.8), 0.78, color);
        }
        return;
    }
    if key == "Shortcuts" {
        p.rect_stroke(
            Rect::from_center_size(c, vec2(15., 11.)),
            1.6,
            pen,
            StrokeKind::Middle,
        );
        for y in [-2.6, 0.] {
            for x in [-4.5, -1.5, 1.5, 4.5] {
                p.rect_filled(
                    Rect::from_center_size(c + vec2(x, y), vec2(1.45, 1.35)),
                    0.2,
                    color,
                );
            }
        }
        p.line_segment([c + vec2(-3.8, 2.7), c + vec2(3.8, 2.7)], pen);
        return;
    }
    if key == "Download" {
        download_icon(p, c, color);
        return;
    }
    if key == "Shelves" {
        for y in [-3.4, 3.4] {
            let center = c + vec2(0., y);
            ui.painter().line_segment(
                [center - vec2(5.5, 0.), center + vec2(5.5, 0.)],
                (1.2, color),
            );
            let tick = center + vec2(y * 0.8, 0.);
            ui.painter()
                .line_segment([tick - vec2(0., 2.1), tick + vec2(0., 2.1)], (1.2, color));
        }
        return;
    }
    if key == "Dice" {
        ui.painter().rect_stroke(
            Rect::from_center_size(c, vec2(12., 12.)),
            2.,
            (1.1, color),
            StrokeKind::Outside,
        );
        for (x, y) in [(-3., -3.), (3., -3.), (0., 0.), (-3., 3.), (3., 3.)] {
            ui.painter().circle_filled(c + vec2(x, y), 1.1, color);
        }
        return;
    }
    let index = match key {
        "External" => 0,
        "Contact" => 1,
        "Donate" | "Heart" => 2,
        "Subtitles" => 3,
        "Player" => 4,
        "Account" => 5,
        "Watch together" => 6,
        "Search" => 7,
        "Close" => 8,
        "Previous" => 9,
        "Next" => 10,
        "Home" => 12,
        "Lists" => 13,
        "Help" | "FAQ" => 14,
        "Changelog" => 15,
        "Browse" => 16,
        "Local files" => 18,
        "Bookmark" => 19,
        "Saved" => 20,
        "Favorite" => 21,
        "Down" => 22,
        _ => return,
    };
    if let Some(atlas) = ui
        .ctx()
        .data(|d| d.get_temp::<egui::TextureHandle>(egui::Id::new(ICON_ATLAS)))
    {
        let count = atlas.size()[0] as f32 / 48.;
        let uv = Rect::from_min_max(
            egui::pos2(index as f32 / count, 0.),
            egui::pos2((index + 1) as f32 / count, 1.),
        );
        ui.painter().image(
            atlas.id(),
            Rect::from_center_size(c, vec2(18., 18.)),
            uv,
            color,
        );
    }
}

pub(super) fn download_icon(p: &egui::Painter, c: Pos2, color: Color32) {
    let stroke = (1.25, color);
    p.line_segment([c + vec2(0., -7.), c + vec2(0., 2.)], stroke);
    p.add(egui::Shape::line(
        vec![c + vec2(-4., -2.), c + vec2(0., 2.), c + vec2(4., -2.)],
        stroke,
    ));
    p.add(egui::Shape::line(
        vec![
            c + vec2(-6., 2.),
            c + vec2(-6., 6.),
            c + vec2(6., 6.),
            c + vec2(6., 2.),
        ],
        stroke,
    ));
}

pub(super) fn input(edit: egui::TextEdit<'_>) -> impl egui::Widget + '_ {
    move |ui: &mut Ui| {
        let frame = ui.painter().add(egui::Shape::Noop);
        let response = ui.add(edit.frame(false));
        let style = ui.visuals().widgets.inactive;
        ui.painter().set(
            frame,
            egui::epaint::RectShape::new(
                response.rect,
                style.corner_radius,
                ui.visuals().text_edit_bg_color(),
                style.bg_stroke,
                StrokeKind::Inside,
            ),
        );
        response
    }
}
pub(super) fn poster_edit(ui: &Ui, cover: &egui::Response, opacity: f32) -> bool {
    if opacity <= 0. {
        return false;
    }
    let rect = Rect::from_min_size(cover.rect.right_top() + vec2(-40., 7.), vec2(33., 33.));
    let response = ui
        .interact(rect, cover.id.with("edit"), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Edit");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Edit"));
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(opacity);
    painter.rect(
        rect,
        4.,
        if response.hovered() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            ui.visuals().window_fill
        },
        ui.visuals().window_stroke,
        StrokeKind::Inside,
    );
    icon(
        ui,
        "Settings",
        rect.center(),
        ui.visuals().text_color().gamma_multiply(opacity),
    );
    response.clicked()
}
pub(super) fn square(ui: &mut Ui, key: &str, label: &str, enabled: bool) -> egui::Response {
    square_sized(ui, key, label, enabled, 33.)
}
pub(super) fn square_sized(
    ui: &mut Ui,
    key: &str,
    label: &str,
    enabled: bool,
    side: f32,
) -> egui::Response {
    let r = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
                .frame(false)
                .small()
                .min_size(vec2(side, side)),
        )
        .on_hover_text(label);
    let enabled = r.enabled();
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hot = enabled
        && (r.hovered()
            || r.has_focus()
            || r.is_pointer_button_down_on()
            || r.context_menu_opened());
    let hover = transition(ui.ctx(), r.id.with(("square", key)), hot, 0.14);
    let fill = ui.visuals().widgets.hovered.bg_fill;
    let mut stroke = ui.visuals().widgets.inactive.bg_stroke;
    stroke.color = if enabled {
        stroke.color.lerp_to_gamma(fill, hover)
    } else {
        stroke.color.gamma_multiply(0.45)
    };
    ui.painter().rect(
        r.rect,
        4.,
        fill.gamma_multiply(hover),
        stroke,
        StrokeKind::Inside,
    );
    icon(
        ui,
        key,
        r.rect.center(),
        if enabled && key == "Refresh" {
            ui.visuals()
                .weak_text_color()
                .lerp_to_gamma(ui.visuals().text_color(), hover)
        } else if enabled {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color().gamma_multiply(0.45)
        },
    );
    if enabled {
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        r
    }
}

fn nav(ui: &mut Ui, name: &str, active: bool) -> bool {
    nav_row(ui, name, active, false).clicked()
}
pub(super) fn nav_row(ui: &mut Ui, name: &str, active: bool, tab: bool) -> egui::Response {
    let narrow = !tab && ui.ctx().content_rect().width() <= 959.;
    let icons = ui.available_width() < 90.;
    let height = if tab {
        ui.spacing().interact_size.y
    } else if ui.ctx().content_rect().height() < 350. {
        26.
    } else if narrow {
        36.
    } else {
        38.
    };
    // Only the current tab is in the tab order. Arrows move within the tab list.
    let mut sense = egui::Sense::click();
    if tab && !active {
        sense.remove(egui::Sense::focusable_noninteractive());
    }
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    res.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, name));
    let hover = transition(
        ui.ctx(),
        res.id.with("hover"),
        res.hovered() || res.has_focus(),
        0.14,
    );
    let color = if tab && !active {
        ui.visuals()
            .weak_text_color()
            .lerp_to_gamma(ui.visuals().text_color(), hover)
    } else {
        ui.visuals().text_color()
    };
    if active || hover > 0. {
        ui.painter().rect_filled(
            r,
            4.,
            ui.visuals()
                .widgets
                .hovered
                .bg_fill
                .gamma_multiply(if active { 1. } else { hover }),
        );
    }
    let inset = if icons {
        r.width() / 2.
    } else if tab && r.width() < 115. {
        14.
    } else if tab {
        18.
    } else if narrow {
        15.
    } else {
        21.
    };
    icon(ui, name, egui::pos2(r.left() + inset, r.center().y), color);
    if !icons {
        ui.painter()
            .with_clip_rect(r.intersect(ui.clip_rect()))
            .text(
                egui::pos2(
                    r.left() + inset + if tab && r.width() < 115. { 14. } else { 19. },
                    r.center().y,
                ),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(if narrow {
                    11.
                } else if tab {
                    13.
                } else {
                    12.
                }),
                color,
            );
    }
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    if icons { res.on_hover_text(name) } else { res }
}
impl App {
    pub(super) fn sidebar(&mut self, ctx: &Context) {
        let fill = if self.lib.light {
            Color32::from_rgb(233, 229, 238)
        } else {
            Color32::from_rgb(28, 32, 42)
        };
        let width = ctx.content_rect().width();
        let short = ctx.content_rect().height() < 350.;
        let (rail, padding) = if width < 680. {
            (53., 7)
        } else if width <= 959. {
            (169., 11)
        } else {
            (204., 16)
        };
        egui::SidePanel::left("nav")
            .exact_width(rail)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(fill).inner_margin(egui::Margin {
                left: padding,
                right: padding,
                top: if short { 7 } else { 24 },
                bottom: if short {
                    7
                } else if width <= 959. {
                    23
                } else {
                    27
                },
            }))
            .show(ctx, |ui| {
                let gap = if short { 4. } else { 7. };
                ui.spacing_mut().item_spacing.y = gap;
                let row = if short {
                    30.
                } else if width <= 959. {
                    43.
                } else {
                    45.
                };
                let bottom_rows = if self.lib.private { 3. } else { 2. };
                let min_height = row * bottom_rows - gap;
                let total = ui.available_height();
                vertical_scroll()
                    .id_salt("sidebar")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        for p in ["Home", "Lists", "Watch together", "Browse", "Local files"] {
                            if p == "Local files" && !self.lib.local_enabled {
                                continue;
                            }
                            if nav(ui, p, self.page == p && self.visible_series().is_none()) {
                                self.page = p.into();
                                self.selected = None;
                                self.expanded = None;
                                self.cancel_source();
                                self.dismiss_search();
                                if p == "Local files" {
                                    self.local = Default::default();
                                    self.scan(ctx);
                                }
                                if p == "Browse" {
                                    self.query.clear();
                                    self.search.clear();
                                    self.discover.filters = Default::default();
                                    self.pageno = 1;
                                    self.load_catalog(ctx);
                                }
                            }
                        }
                        let used = ui.next_widget_position().y - ui.max_rect().top();
                        ui.add_space((total - used - min_height).max(0.));
                        if self.lib.private {
                            let (r, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), row - gap),
                                egui::Sense::hover(),
                            );
                            let blue = Color32::from_rgb(99, 180, 255);
                            let center = if r.width() < 90. {
                                r.center()
                            } else {
                                r.left_center() + vec2(21., 0.)
                            };
                            icon(ui, "Account", center, blue);
                            if r.width() >= 90. {
                                ui.painter().text(
                                    center + vec2(19., 0.),
                                    Align2::LEFT_CENTER,
                                    "Private session",
                                    FontId::proportional(12.),
                                    blue,
                                );
                            }
                            response.on_hover_text("Private session");
                        }
                        if nav(ui, "Help", false) {
                            self.open_dialog(Dialog::Help);
                        }
                        if nav(ui, "Settings", false) {
                            self.open_dialog(Dialog::Settings);
                        }
                    });
            });
    }
    pub(super) fn header(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), egui::Sense::hover());
        let color = ui.visuals().text_color();
        ui.painter().text(
            r.left_center(),
            Align2::LEFT_CENTER,
            if self.visible_series().is_some() {
                ""
            } else if self.page == "Browse" && self.discover.has_title {
                "Search results"
            } else {
                &self.page
            },
            bold(if self.page == "Watch together" {
                22.5
            } else {
                24.
            }),
            color,
        );
        let (left, right) = if self.visible_series().is_some() {
            (0., 0.)
        } else {
            match self.page.as_str() {
                "Watch together" => (177., 0.),
                "Lists" if self.on_my_lists() => (83., 138.),
                "Lists" => (83., 18.),
                "Browse" if self.discover.has_title => (169., 54.),
                _ => (102., 54.),
            }
        };
        let sr = if r.width() < left + right + 155. {
            ui.add_space(8.);
            ui.allocate_exact_size(vec2(r.width(), 44.), egui::Sense::hover())
                .0
        } else {
            let w = (r.width() - left - right).min(593.);
            let x = (r.center().x - w / 2.)
                .max(r.left() + left)
                .min(r.right() - right - w);
            Rect::from_min_size(egui::pos2(x, r.top()), vec2(w, 44.))
        };
        ui.painter().rect(
            sr,
            6.,
            ui.visuals().window_fill,
            ui.visuals().widgets.inactive.bg_stroke,
            StrokeKind::Inside,
        );
        let search = ui
            .interact(
                Rect::from_min_size(sr.min, vec2(40., 44.)),
                ui.id().with("submit"),
                egui::Sense::click(),
            )
            .on_hover_text("Search");
        icon(
            ui,
            "Search",
            sr.left_center() + vec2(20., 0.),
            ui.visuals().weak_text_color(),
        );
        let search_id = egui::Id::new("anime search input");
        if self.dialog.is_none()
            && !ui.ctx().wants_keyboard_input()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Slash))
        {
            ui.input_mut(|i| {
                i.events
                    .retain(|event| !matches!(event,egui::Event::Text(t) if t=="/"))
            });
            ui.memory_mut(|m| m.request_focus(search_id));
            ui.scroll_to_rect(sr.expand(17.), Some(egui::Align::TOP));
            self.dismiss_search();
            self.focus_search();
        }
        let focused = self.dialog.is_none() && ui.memory(|m| m.has_focus(search_id));
        let moved = focused && self.move_search_selection(ui);
        let enter =
            focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let field = ui.put(
            Rect::from_min_max(sr.min + vec2(36., 9.), sr.max - vec2(36., 9.)),
            egui::TextEdit::singleline(&mut self.query)
                .id(search_id)
                .char_limit(2048)
                .frame(false)
                .font(FontId::proportional(12.))
                .hint_text(
                    egui::RichText::new(if sr.width() < 176. {
                        "Search"
                    } else {
                        "Search for anime"
                    })
                    .color(ui.visuals().weak_text_color().gamma_multiply(0.65)),
                )
                .vertical_align(Align::Center),
        );
        self.search_box(ui, sr, &field, search.clicked() || enter, moved);
        if enter {
            field.surrender_focus();
        }
        if self.visible_series().is_some() {
            return;
        }
        let area = Rect::from_center_size(r.right_center() - vec2(16.5, 0.), vec2(33., 33.));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            match self.page.as_str() {
                "Home" | "Lists" if self.page == "Home" || self.on_my_lists() => {
                    if square(ui, "Shelves", "Edit shelves", true).clicked() {
                        self.open_dialog(Dialog::Shelves);
                    }
                }
                "Browse" => {
                    if square(ui, "Refresh", "Refresh", !self.loading).clicked() {
                        self.refresh_catalog(ui.ctx());
                    }
                }
                _ => {
                    ui.allocate_space(area.size());
                }
            }
        });
        if self.on_my_lists() {
            let pos = area.left_center() - vec2(46., 0.);
            if ui
                .put(
                    Rect::from_center_size(pos, vec2(75., 33.)),
                    egui::Button::new("New list"),
                )
                .clicked()
            {
                self.new_list.clear();
                self.open_dialog(Dialog::NewList);
            }
        }
        // Placing the actions in the first row moves egui's cursor back there.
        if sr.top() > r.bottom() {
            ui.add_space((sr.bottom() - ui.next_widget_position().y).max(0.));
        }
    }
}

// The same select control is used by Settings, Browse and list dialogs.
pub(super) fn select<'a>(
    ui: &mut Ui,
    label: &str,
    text: &str,
    font: FontId,
    height: f32,
    options: impl IntoIterator<Item = (&'a str, &'a str)>,
    current: &'a str,
) -> Option<String> {
    select_value(ui, label, text, font, height, options, current).map(str::to_owned)
}

pub(super) fn select_value<'a, T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    text: &str,
    font: FontId,
    height: f32,
    options: impl IntoIterator<Item = (T, &'a str)>,
    current: T,
) -> Option<T> {
    let (rect, button) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
    let id = ui.make_persistent_id(("options", label));
    let was_open = egui::Popup::is_id_open(ui.ctx(), id);
    let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
    button.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("{label} {text}"))
    });
    let key = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    let keyboard =
        !was_open && button.has_focus() && (key(egui::Key::ArrowDown) || key(egui::Key::ArrowUp));
    if button.clicked_by(egui::PointerButton::Primary)
        || (!was_open && (button.clicked() || keyboard))
    {
        if was_open {
            egui::Popup::close_id(ui.ctx(), id);
        } else {
            egui::Popup::open_id(ui.ctx(), id);
        }
        button.request_focus();
    }
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    if button.gained_focus() {
        button.scroll_to_me(None);
    }
    if button.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                button.id,
                egui::EventFilter {
                    vertical_arrows: open,
                    escape: open,
                    ..Default::default()
                },
            )
        });
    }
    ui.ctx()
        .accesskit_node_builder(button.id, |node| node.set_expanded(open));
    let fg = ui.visuals().text_color();
    ui.painter().rect(
        rect,
        4.,
        if button.has_focus() || button.hovered() || open {
            ui.visuals().widgets.hovered.bg_fill
        } else {
            ui.visuals().panel_fill
        },
        ui.visuals().window_stroke,
        StrokeKind::Inside,
    );
    let (inset, arrow, padding) = if rect.width() < 84. {
        (7., 11., 28.)
    } else {
        (12., 18., 43.)
    };
    let max_text = (rect.width() - padding).max(1.);
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_text);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    if galley.elided && !open {
        button.clone().on_hover_text(text);
    }
    ui.painter().galley(
        rect.left_center() + vec2(inset, -galley.size().y * 0.5),
        galley,
        fg,
    );
    chevron(ui, id, rect.right_center() - vec2(arrow, 0.), open, fg);
    if !open {
        return None;
    }
    let options: Vec<_> = options.into_iter().collect();
    let active = options
        .iter()
        .position(|&(value, _)| value == current)
        .unwrap_or(0);
    let marked = id.with("marked");
    let mut index = if was_open {
        ui.data(|d| d.get_temp::<usize>(marked)).unwrap_or(active)
    } else {
        active
    };
    let end = options.len().saturating_sub(1);
    let before = index;
    if was_open {
        if key(egui::Key::Escape) {
            egui::Popup::close_id(ui.ctx(), id);
            button.request_focus();
            return None;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Tab)) {
            egui::Popup::close_id(ui.ctx(), id);
            return None;
        }
        if key(egui::Key::Home) {
            index = 0;
        } else if key(egui::Key::End) {
            index = end;
        } else if key(egui::Key::ArrowDown) {
            index += 1;
        } else if key(egui::Key::ArrowUp) {
            index = index.saturating_sub(1);
        }
        if key(egui::Key::Enter) || key(egui::Key::Space) {
            egui::Popup::close_id(ui.ctx(), id);
            button.request_focus();
            return options.get(index).map(|&(value, _)| value);
        }
    }
    index = index.min(end);
    ui.data_mut(|d| d.insert_temp(marked, index));
    let mut result = None;
    let frame = egui::Frame::popup(ui.style())
        .inner_margin(5)
        .corner_radius(6)
        .shadow(egui::epaint::Shadow {
            offset: [0, 7],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(51),
        });
    let bounds = ui.ctx().content_rect();
    let max_height = (rect.top() - bounds.top())
        .max(bounds.bottom() - rect.bottom())
        .clamp(66., 298.)
        - 18.; // Include the popup gap and frame so it fits above or below the field.
    let menu_width = rect
        .width()
        .max(ui.spacing().combo_width)
        .min(bounds.width());
    egui::Popup::from_response(&button)
        .id(id)
        .open_memory(None)
        .frame(frame)
        .gap(4.5)
        .layout(egui::Layout::top_down(Align::Min))
        .width(menu_width)
        .show(|ui| {
            ui.set_width((menu_width - 12.).max(1.));
            ui.spacing_mut().item_spacing.y = 0.;
            ui.spacing_mut().scroll.bar_width = 6.;
            vertical_scroll().max_height(max_height).show(ui, |ui| {
                for (i, &(value, title)) in options.iter().enumerate() {
                    let selected = value == current;
                    let (row, res) = ui
                        .allocate_exact_size(vec2(ui.available_width(), 32.), egui::Sense::click());
                    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
                    res.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            selected,
                            title,
                        )
                    });
                    ui.ctx().accesskit_node_builder(res.id, |n| {
                        n.set_role(egui::accesskit::Role::ListBoxOption)
                    });
                    if i == index {
                        ui.ctx().accesskit_node_builder(button.id, |n| {
                            n.set_active_descendant(res.id.value().into())
                        });
                    }
                    if i == index && (!was_open || before != index) {
                        res.scroll_to_me(None);
                    }
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    if selected
                        || res.hovered()
                        || (i == index
                            && ui.ctx().input(|i| i.pointer.is_still())
                            && index != active)
                    {
                        ui.painter()
                            .rect_filled(row, 4., ui.visuals().widgets.hovered.bg_fill);
                    }
                    let c = row.left_center() + vec2(16., 0.);
                    if selected {
                        let stroke = egui::Stroke::new(1.35_f32, ui.visuals().hyperlink_color);
                        ui.painter().add(egui::Shape::line(
                            vec![c + vec2(-4., 0.), c + vec2(-1., 3.), c + vec2(4., -3.)],
                            stroke,
                        ));
                    }
                    let r = row.shrink2(vec2(4., 0.));
                    let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                    let label = painter.text(
                        c + vec2(10., 0.),
                        Align2::LEFT_CENTER,
                        title,
                        if selected {
                            bold(11.)
                        } else {
                            FontId::proportional(11.)
                        },
                        fg,
                    );
                    if label.right() > r.right() {
                        res.clone().on_hover_text(title);
                    }
                    if res.clicked() {
                        result = Some(value);
                        ui.close();
                    }
                }
            });
        });
    result
}
