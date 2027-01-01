use super::*;
use egui::{RichText, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Panel {
    Group,
    Phone,
    Recommend,
    Series,
    Story,
    Picks,
    Range,
    Year,
    Cuts,
    Credits,
    Comments,
    Advisory,
}
impl Panel {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Group => "Saved group",
            Self::Phone => "Phone remote",
            Self::Recommend => "Recommendation",
            Self::Series => "Series",
            Self::Year => "My year in anime",
            Self::Range => "Edit episodes",
            Self::Picks => "Discover",
            Self::Story => "Continue in story order",
            Self::Cuts => "Compare versions",
            Self::Credits => "Cast and extras",
            Self::Comments => "Comments",
            Self::Advisory => "Content notes",
        }
    }
    pub(super) fn size(self) -> Vec2 {
        match self {
            Self::Phone => vec2(448., 280.),
            Self::Group => vec2(520., 344.),
            Self::Cuts => vec2(646., 460.),
            Self::Comments => vec2(800., 680.),
            Self::Recommend => vec2(488., 346.),
            Self::Story | Self::Advisory => vec2(510., 355.),
            _ => vec2(680., 555.),
        }
    }
}

pub(super) fn caption(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).weak().size(12.));
}
pub(super) fn heading(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).font(chrome::bold(15.)));
}
pub(super) fn action_width(ui: &Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            label.into(),
            egui::FontId::proportional(13.),
            ui.visuals().text_color(),
        )
        .size()
        .x
        .ceil()
        + 46.
}
pub(super) fn action(ui: &mut Ui, icon: &str, label: &str, primary: bool) -> egui::Response {
    sized_action(ui, icon, label, primary, Vec2::ZERO)
}

pub(super) fn sized_action(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    primary: bool,
    min_size: Vec2,
) -> egui::Response {
    let fg = if !primary {
        ui.visuals().text_color()
    } else if ui.visuals().dark_mode {
        Color32::from_rgb(36, 32, 46)
    } else {
        Color32::WHITE
    };
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), egui::FontId::proportional(13.), fg);
    let size = vec2(text.size().x.ceil() + 46., 32.);
    let mut button = egui::Button::new("").min_size(size.max(min_size));
    if primary {
        button = button
            .fill(ui.visuals().hyperlink_color)
            .stroke(egui::Stroke::NONE);
    }
    let r = ui
        .add(button)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, r.enabled(), label));
    let left = r.rect.center() - vec2(size.x * 0.5, 0.);
    if primary && (r.hovered() || r.has_focus()) {
        ui.painter()
            .rect_filled(r.rect, 4., fg.gamma_multiply(0.09));
    }
    chrome::icon(ui, icon, left + vec2(19., 0.), fg);
    ui.painter()
        .galley(left + vec2(34., -text.size().y * 0.5), text, fg);
    r
}

// A small window needs one continuous scroller. At normal sizes, keep
// navigation and filters still, like the watch order guide.
pub(super) fn fixed_header(ctx: &Context) -> bool {
    let size = ctx.content_rect().size();
    size.x >= 520. && size.y >= 440.
}
pub(super) fn body<T>(
    ui: &mut Ui,
    key: impl std::hash::Hash,
    show: impl FnOnce(&mut Ui) -> T,
) -> T {
    if !fixed_header(ui.ctx()) {
        return show(ui);
    }
    let mut scroll = ui.spacing().scroll;
    scroll.floating_allocated_width = 0.;
    scroll.bar_width = 5.;
    scroll.floating_width = 5.;
    ui.spacing_mut().scroll = scroll;
    let bounds = ui.available_rect_before_wrap();
    // The scrollbar belongs in the panel gutter, clear of row chevrons.
    let mut clip = bounds;
    clip.max.x = (clip.max.x + 17.).min(ui.clip_rect().right());
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(clip).id_salt("panel list"));
    ui.advance_cursor_after_rect(bounds);
    chrome::vertical_scroll()
        .auto_shrink([false, false])
        .id_salt(key)
        .show(&mut content, |ui| {
            ui.set_width(bounds.width().max(1.));
            show(ui)
        })
        .inner
}

pub(super) fn tabs(ui: &mut Ui, tab: &mut usize, labels: &[&str]) -> bool {
    let old = *tab;
    let area = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6., 2.);
        for (i, &name) in labels.iter().enumerate() {
            if chrome::tab(ui, name, *tab == i) {
                *tab = i;
            }
        }
    });
    let rect = area.response.rect;
    ui.painter().hline(
        ui.max_rect().x_range(),
        rect.bottom() + 1.,
        ui.visuals().window_stroke,
    );
    ui.add_space(4.);
    *tab != old
}
pub(super) fn filter(
    ui: &mut Ui,
    value: &mut String,
    placeholder: &str,
    width: f32,
) -> egui::Response {
    let resp = ui.add(chrome::input(
        egui::TextEdit::singleline(value)
            .margin(egui::Margin {
                left: 32,
                right: 10,
                top: 8,
                bottom: 8,
            })
            .char_limit(96)
            .desired_width((width - 42.).max(24.))
            .hint_text(RichText::new(placeholder).weak()),
    ));
    chrome::icon(
        ui,
        "Search",
        resp.rect.left_center() + vec2(16., 0.),
        ui.visuals().weak_text_color(),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, placeholder));
    resp
}

pub(super) fn select(
    ui: &mut Ui,
    label: &str,
    current: &str,
    names: &[&str],
    width: f32,
) -> Option<String> {
    ui.allocate_ui_with_layout(
        vec2(width, 33.),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            chrome::select(
                ui,
                label,
                current,
                egui::FontId::proportional(12.),
                33.,
                names.iter().map(|&name| (name, name)),
                current,
            )
        },
    )
    .inner
}

pub(super) fn dropdown<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    current: &mut T,
    options: &[(T, &str)],
    width: f32,
) {
    let text = options
        .iter()
        .find(|(value, _)| value == current)
        .or(options.first())
        .map_or("", |(_, s)| *s);
    if let Some(value) = ui
        .allocate_ui_with_layout(
            vec2(width, 33.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                chrome::select_value(
                    ui,
                    label,
                    text,
                    egui::FontId::proportional(12.),
                    33.,
                    options.iter().copied(),
                    *current,
                )
            },
        )
        .inner
    {
        *current = value;
    }
}

pub(super) fn row(
    ui: &mut Ui,
    label: &str,
    detail: &str,
    reserve: f32,
    selected: bool,
) -> egui::Response {
    item_row(ui, label, detail, reserve, selected, RowEnd::Icon("Next"))
}

pub(super) enum RowEnd<'a> {
    Icon(&'a str),
    Disclosure(&'a str, bool),
    Time { text: &'a str, estimate: bool },
}

pub(super) fn episode_row(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    end: RowEnd<'_>,
) -> (egui::Response, egui::Rect) {
    let response = item_row(ui, title, detail, 92., false, end);
    let rect =
        egui::Rect::from_center_size(response.rect.left_center() + vec2(50., 0.), vec2(80., 45.));
    ui.painter().rect_filled(rect, 4., ui.visuals().window_fill);
    (response, rect)
}

pub(super) fn item_row(
    ui: &mut Ui,
    label: &str,
    detail: &str,
    reserve: f32,
    selected: bool,
    end: RowEnd<'_>,
) -> egui::Response {
    let w = ui.available_width().max(1.);
    let fg = ui.visuals().text_color();
    let muted = ui.visuals().weak_text_color();
    let mut job = egui::text::LayoutJob::default();
    if !label.is_empty() {
        job.append(
            label,
            0.,
            egui::TextFormat {
                font_id: chrome::bold(13.),
                line_height: Some(18.),
                color: fg,
                ..Default::default()
            },
        );
    }
    if !detail.is_empty() {
        let newline = if label.is_empty() { "" } else { "\n" };
        job.append(
            &format!("{newline}{detail}"),
            0.,
            egui::TextFormat {
                font_id: egui::FontId::proportional(12.),
                line_height: Some(17.),
                color: muted,
                ..Default::default()
            },
        );
    }
    let extra = match end {
        RowEnd::Icon(_) => 0.,
        RowEnd::Disclosure(_, _) => 65.,
        RowEnd::Time { text, .. } => {
            ui.painter()
                .layout_no_wrap(text.into(), chrome::bold(12.), fg)
                .size()
                .x
                + 6.
        }
    };
    job.wrap.max_width = (w - 45. - reserve - extra).max(12.);
    job.wrap.max_rows = 4;
    let text = ui.fonts_mut(|f| f.layout_job(job));
    let min = if label.is_empty() {
        31.
    } else if reserve > 0. {
        56.
    } else {
        44.
    };
    let (r, response) = ui.allocate_exact_size(
        vec2(w, (text.size().y + 12.).max(min)),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        let action = match end {
            RowEnd::Icon(_) => "",
            RowEnd::Disclosure(label, _) | RowEnd::Time { text: label, .. } => label,
        };
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            true,
            format!("{label} {detail} {action}"),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if ui.is_rect_visible(r) {
        let hot = selected || response.has_focus() || response.hovered();
        if hot {
            ui.painter()
                .rect_filled(r, 5., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        if text.elided {
            response.clone().on_hover_text(format!("{label}\n{detail}"));
        }
        ui.painter().galley(
            r.left_center() + vec2(10. + reserve, -text.size().y * 0.5),
            text,
            fg,
        );
        let shade = if hot { fg } else { muted };
        let center = r.right_center() - vec2(17., 0.);
        match end {
            RowEnd::Icon(icon) => chrome::icon(ui, icon, center, shade),
            RowEnd::Time {
                text: time,
                estimate,
            } => {
                ui.painter().text(
                    center - vec2(15., 0.),
                    egui::Align2::RIGHT_CENTER,
                    time,
                    chrome::bold(12.),
                    if estimate { muted } else { fg },
                );
                chrome::icon(ui, "Next", center, shade);
            }
            RowEnd::Disclosure(text, open) => {
                ui.painter().text(
                    center - vec2(12., 0.),
                    egui::Align2::RIGHT_CENTER,
                    text,
                    egui::FontId::proportional(12.),
                    if response.hovered() || response.has_focus() {
                        fg
                    } else {
                        muted
                    },
                );
                chrome::chevron(ui, response.id, center, open, muted);
            }
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn choice(ui: &mut Ui, label: &str, detail: &str) -> bool {
    row(ui, label, detail, 0., false).clicked()
}

impl App {
    pub(super) fn title_choice(&mut self, ui: &mut Ui, a: &Anime, detail: &str) -> bool {
        self.title_row(ui, a, detail, false, None)
    }
    pub(super) fn title_row(
        &mut self,
        ui: &mut Ui,
        a: &Anime,
        detail: &str,
        selected: bool,
        arcs: Option<bool>,
    ) -> bool {
        let end = match arcs {
            Some(open) => RowEnd::Disclosure(if open { "Hide arcs" } else { "Show arcs" }, open),
            None => RowEnd::Icon("Next"),
        };
        self.poster_choice(ui, a, detail, selected, end)
    }
    pub(super) fn poster_choice(
        &mut self,
        ui: &mut Ui,
        a: &Anime,
        detail: &str,
        selected: bool,
        end: RowEnd<'_>,
    ) -> bool {
        let r = item_row(ui, &a.title, detail, 42., selected, end);
        let poster =
            egui::Rect::from_center_size(r.rect.left_center() + vec2(25., 0.), vec2(30., 45.));
        if ui.is_rect_visible(poster) {
            ui.painter()
                .rect_filled(poster, 3., ui.visuals().panel_fill);
            self.poster(ui, a, poster, 1.);
        }
        r.clicked()
    }
    pub(super) fn panel_contents(&mut self, ui: &mut Ui, panel: Panel) -> bool {
        match panel {
            Panel::Group => {
                self.group_preferences(ui);
                false
            }
            Panel::Phone => self.phone_preferences(ui),
            Panel::Recommend => self.share_panel(ui),
            Panel::Series => self.series_panel(ui),
            Panel::Year => self.year_panel(ui),
            Panel::Range => self.range_panel(ui),
            Panel::Picks => self.picks_panel(ui),
            Panel::Story => self.story_panel(ui),
            Panel::Cuts => self.compare_cuts(ui),
            Panel::Credits => self.credits_panel(ui),
            Panel::Comments => self.comments_panel(ui),
            Panel::Advisory => self.advisory_panel(ui),
        }
    }
    pub(super) fn title_options(&mut self, ui: &mut Ui, a: &Anime, side: f32) {
        #[derive(Clone, Copy)]
        enum Action {
            Series,
            Order,
            Follow(bool),
            Credits,
            Trailer,
        }
        let guide = self.has_watch_order(a);
        let follow = if !guide && a.is_series() {
            self.follow_action(a)
        } else {
            None
        };
        let credits = a.id != 0 && !a.adult;
        let trailer = !a.trailer.is_empty()
            && a.trailer
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        let enabled = guide || follow.is_some() || credits || trailer;
        let button = chrome::square_sized(ui, "More", "More options", enabled, side);
        if !button.clicked() && !button.context_menu_opened() {
            return;
        }
        let mut menu = Menu::new();
        if guide {
            menu.add(Action::Series, "Smart lists", "Series");
            menu.add(Action::Order, "Lists", "Watch order");
        } else if let Some((icon, label, follow)) = follow {
            menu.add(Action::Follow(follow), icon, label);
        }
        if credits {
            menu.add(Action::Credits, "Watch together", "Cast and extras");
        }
        if trailer {
            menu.divide();
            menu.add(Action::Trailer, "Player", "View trailer");
        }
        let popup = egui::Popup::menu(&button)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(5.);
        match menu.show(popup, None) {
            Some(Action::Series) => self.open_series(),
            Some(Action::Order) => self.open_watch_order(),
            Some(Action::Follow(follow)) => self.set_following(a, follow),
            Some(Action::Credits) => self.show_credits(ui.ctx(), a),
            Some(Action::Trailer) => ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                "https://www.youtube.com/watch?v={}",
                a.trailer
            ))),
            None => {}
        }
    }
}
