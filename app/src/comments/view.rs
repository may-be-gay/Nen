use super::*;
use egui::{Align, FontId, Layout, Rect, RichText, Sense, UiBuilder, vec2};
use std::sync::OnceLock;

pub(in crate::app) fn button_rect(row: Rect) -> Rect {
    Rect::from_center_size(row.right_center() - vec2(24., 0.), vec2(32., 32.))
}

pub(in crate::app) fn episode_button(
    ui: &Ui,
    area: Rect,
    row: &egui::Response,
    popup: bool,
) -> bool {
    let response = ui.interact(area, row.id.with("comments"), Sense::click());
    let hot = response.hovered() || response.has_focus();
    let v = ui.visuals();
    if hot {
        ui.painter()
            .rect_filled(area, 4, v.widgets.hovered.weak_bg_fill);
    }
    chrome::icon(
        ui,
        "Contact",
        area.center(),
        if hot {
            v.text_color()
        } else {
            v.weak_text_color()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Episode comments")
    });
    !popup
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Episode comments")
            .clicked()
}

#[derive(Default)]
pub(super) struct Portraits {
    images: HashMap<String, Arc<OnceLock<Option<TextureHandle>>>>,
}

impl Portraits {
    fn show(&mut self, ui: &mut Ui, author: &User) {
        let (rect, _) = ui.allocate_exact_size(vec2(32., 32.), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let url = &author.avatar;
        if !url.is_empty()
            && !self.images.contains_key(url)
            && self
                .images
                .values()
                .filter(|slot| slot.get().is_none())
                .count()
                < 4
        {
            if self.images.len() >= 100 {
                self.images.retain(|_, slot| slot.get().is_none());
            }
            let dest = Arc::new(OnceLock::new());
            self.images.insert(url.clone(), dest.clone());
            let ctx = ui.ctx().clone();
            let url = url.clone();
            thread::spawn(move || {
                let _ = dest.set(accounts::load_comment_avatar(&ctx, &url));
                ctx.request_repaint();
            });
        }
        if let Some(Some(texture)) = self.images.get(url).and_then(|slot| slot.get()) {
            egui::Image::new((texture.id(), rect.size()))
                .corner_radius(16)
                .paint_at(ui, rect);
        } else {
            ui.painter()
                .circle_filled(rect.center(), 16., ui.visuals().text_edit_bg_color());
            chrome::icon(ui, "Account", rect.center(), ui.visuals().weak_text_color());
        }
    }
}

fn age(seconds: u64) -> String {
    let elapsed = now().saturating_sub(seconds);
    match elapsed {
        0..60 => "Just now".into(),
        60..3600 => format!("{}m ago", elapsed / 60),
        3600..86400 => format!("{}h ago", elapsed / 3600),
        86400..604800 => format!("{}d ago", elapsed / 86400),
        _ => accounts::sync_time(seconds)
            .and_then(|s| s.split_once(',').map(|(d, _)| d.to_owned()))
            .unwrap_or_else(|| format!("{}d ago", elapsed / 86400)),
    }
}

fn vote_button(
    ui: &mut Ui,
    positive: bool,
    count: u64,
    active: bool,
    enabled: bool,
    hint: &str,
) -> bool {
    let label = if positive { "Like" } else { "Dislike" };
    let font = FontId::proportional(11.5);
    let fg = if active {
        ui.visuals().hyperlink_color
    } else {
        ui.visuals().weak_text_color()
    };
    let text = ui.painter().layout_no_wrap(count.to_string(), font, fg);
    let (r, response) = ui.allocate_exact_size(
        vec2(30. + text.size().x.ceil(), 24.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hot = enabled && (response.hovered() || response.has_focus());
    let color = if hot && !active {
        ui.visuals().text_color()
    } else {
        fg
    };
    if active || hot {
        ui.painter()
            .rect_filled(r, 4, ui.visuals().widgets.hovered.bg_fill);
    }
    let c = r.left_center() + vec2(11., 0.);
    let sign = if positive { 1. } else { -1. };
    let point = |x: f32, y: f32| c + vec2(x, y * sign);
    ui.painter().rect_stroke(
        Rect::from_two_pos(point(-6., -1.), point(-3.5, 5.5)),
        0.8,
        (1., color),
        egui::StrokeKind::Middle,
    );
    ui.painter().add(egui::Shape::line(
        vec![
            point(-3.5, -1.),
            point(-1., -3.),
            point(0.3, -6.4),
            point(1.6, -6.2),
            point(2.1, -5.),
            point(1.6, -1.),
            point(5.3, -1.),
            point(6.3, 0.2),
            point(5., 4.9),
            point(4.1, 5.6),
            point(-1., 5.6),
            point(-3.5, 4.5),
        ],
        (1.05, color),
    ));
    ui.painter().galley_with_override_text_color(
        r.left_center() + vec2(24., -text.size().y / 2.),
        text,
        color,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            enabled,
            active,
            format!("{label} · {count}"),
        )
    });
    if !enabled {
        if !hint.is_empty() {
            response.on_hover_text(hint);
        }
        return false;
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

#[derive(Clone, Copy)]
enum Choice {
    Hide,
    Delete,
    Report(&'static str),
    Vote(i8),
}

impl App {
    pub(in crate::app) fn comments_heading(&mut self, ui: &mut Ui, area: Rect) {
        let has_hidden = if self.lib.private || self.gate.is_guest() {
            !self.comments.private_hidden.is_empty()
        } else {
            !self.lib.hidden_commenters.is_empty()
        };
        let State {
            identity,
            session,
            discussion,
            ..
        } = &mut self.comments;
        let Some(discussion) = discussion else { return };
        let feed = discussion.screen == Screen::Feed;
        let width = if feed && has_hidden { 66. } else { 32. };
        let mut title = area.with_max_x(area.right() - width);
        let inset = if area.width() < 354. { 16. } else { 27. };
        title.min.x += inset;
        let top = title.top();
        let (heading, subtitle) = match discussion.screen {
            Screen::Feed => ("Comments", &discussion.title),
            Screen::Hidden => ("Hidden users", &discussion.title),
            Screen::Delete(_) => ("Delete comment?", &discussion.title),
            Screen::Report(_, "user") => ("Report user", &discussion.title),
            Screen::Report(..) => ("Report comment", &discussion.title),
        };
        chrome::text_line(
            ui,
            title.with_min_y(top + 13.).with_max_y(top + 44.),
            heading,
            chrome::bold(22.),
            ui.visuals().text_color(),
        );
        let subtitle_area = title.with_min_y(top + 43.).with_max_y(top + 63.);
        if chrome::text_line(
            ui,
            subtitle_area,
            subtitle,
            FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        ) {
            ui.interact(
                subtitle_area,
                ui.id().with("discussion title"),
                Sense::hover(),
            )
            .on_hover_text(subtitle);
        }
        let controls =
            Rect::from_center_size(area.right_center() - vec2(width / 2., 0.), vec2(width, 32.));
        let mut bar = ui.new_child(
            UiBuilder::new()
                .id_salt("discussion controls")
                .max_rect(controls)
                .layout(Layout::left_to_right(Align::Center)),
        );
        bar.spacing_mut().item_spacing.x = 2.;
        let enabled = discussion.pending.is_none();
        if !feed {
            if bar
                .add_enabled_ui(enabled, |ui| {
                    chrome::tool(ui, "Previous", "Back", true, false)
                })
                .inner
                .clicked()
            {
                discussion.back();
            }
            return;
        }
        bar.add_enabled_ui(enabled, |ui| {
            if chrome::tool(ui, "Refresh", "Refresh comments", true, false).clicked() {
                discussion.refresh(ui.ctx(), identity.as_ref(), session.as_ref());
            }
            if has_hidden && chrome::tool(ui, "Hide user", "Hidden users", true, false).clicked() {
                discussion.message.clear();
                discussion.screen = Screen::Hidden;
            }
        });
    }

    pub(in crate::app) fn comments_panel(&mut self, ui: &mut Ui) -> bool {
        let mut state = std::mem::take(&mut self.comments);
        let Some(view) = state.discussion.as_mut() else {
            return true;
        };
        view.poll(
            ui.ctx(),
            state.identity.as_ref(),
            &mut state.session,
            &self.log,
        );
        let session = state.session.as_ref();
        let identity = state.identity.as_ref();
        ui.spacing_mut().item_spacing = vec2(8., 6.);
        ui.push_id(("comments", view.key.clone(), self.profiles.active), |ui| {
            ui.set_width(ui.available_width());
            if !view.message.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    panels::caption(ui, &view.message);
                    if view.screen == Screen::Feed
                        && (!view.loaded || (identity.is_some() && session.is_none()))
                        && view.pending.is_none()
                        && chrome::quiet_button(ui, "Retry", false)
                    {
                        view.refresh(ui.ctx(), identity, session);
                    }
                });
            }
            match view.screen {
                Screen::Feed => {
                    view.composer(ui, self, identity, session);
                    let local = self.lib.private || self.gate.is_guest();
                    let hidden = if local {
                        &mut state.private_hidden
                    } else {
                        &mut self.lib.hidden_commenters
                    };
                    if view.feed(ui, identity, session, hidden) && !local {
                        self.dirty = true;
                    }
                }
                Screen::Hidden => {
                    let local = self.lib.private || self.gate.is_guest();
                    let hidden = if local {
                        &mut state.private_hidden
                    } else {
                        &mut self.lib.hidden_commenters
                    };
                    if show_hidden(ui, hidden) && !local {
                        self.dirty = true;
                    }
                }
                Screen::Report(id, target) => {
                    if view.report(ui, id, target) {
                        view.submit(ui.ctx(), identity, session, Action::Report(id, target));
                    }
                }
                Screen::Delete(id) => {
                    view.target(ui, id);
                    if view.controls(ui, "Delete", true) {
                        view.submit(ui.ctx(), identity, session, Action::Delete(id));
                    }
                }
            }
        });
        self.comments = state;
        false
    }
}

impl Discussion {
    fn back(&mut self) {
        self.screen = Screen::Feed;
        self.message.clear();
    }

    fn controls(&mut self, ui: &mut Ui, name: &str, enabled: bool) -> bool {
        let idle = self.pending.is_none();
        ui.horizontal_wrapped(|ui| {
            let submit = ui
                .add_enabled(idle && enabled, accounts::account_button(ui, name, true))
                .clicked();
            if ui
                .add_enabled(idle, accounts::account_button(ui, "Cancel", false))
                .clicked()
            {
                self.back();
            }
            if !idle {
                ui.spinner();
            }
            submit
        })
        .inner
    }

    fn target(&mut self, ui: &mut Ui, id: u64) {
        let Some(row) = self.items.iter().find(|c| c.id == id) else {
            return;
        };
        ui.horizontal(|ui| {
            self.portraits.show(ui, &row.author);
            ui.add(
                egui::Label::new(RichText::new(&row.author.name).font(chrome::bold(13.)))
                    .truncate(),
            );
        });
        let text = if row.spoiler && !self.revealed.contains(&row.id) {
            "Spoiler"
        } else {
            &row.body
        };
        let mut job = egui::text::LayoutJob::simple(
            text.to_owned(),
            FontId::proportional(13.),
            ui.visuals().weak_text_color(),
            ui.available_width(),
        );
        job.wrap.max_rows = 3;
        ui.label(ui.painter().layout_job(job));
        ui.separator();
    }

    fn report(&mut self, ui: &mut Ui, id: u64, target: &'static str) -> bool {
        ui.push_id(("report", id, target), |ui| {
            self.target(ui, id);
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                for (reason, label) in [
                    ("spam", "Spam"),
                    ("harassment", "Harassment"),
                    ("spoiler", "Unmarked spoiler"),
                    ("inappropriate", "Inappropriate content"),
                    ("other", "Other"),
                ] {
                    ui.radio_value(&mut self.reason, Some(reason), label);
                }
                ui.add_space(6.);
                ui.add(chrome::input(
                    egui::TextEdit::multiline(&mut self.detail)
                        .hint_text(RichText::new("Details (optional)").weak())
                        .desired_width(f32::INFINITY)
                        .char_limit(500)
                        .desired_rows(3)
                        .margin(egui::Margin::symmetric(10, 8)),
                ));
            });
            let valid = self.reason.is_some() && self.detail.lines().count() <= 21;
            if self.detail.lines().count() > 21 {
                panels::caption(ui, "Use up to 21 lines.");
            }
            self.controls(ui, "Send report", valid)
        })
        .inner
    }

    fn composer(
        &mut self,
        ui: &mut Ui,
        app: &mut App,
        who: Option<&Identity>,
        session: Option<&SignedIn>,
    ) {
        let Some(who) = who else {
            if !app.lib.private && !app.gate.is_guest() {
                ui.horizontal_wrapped(|ui| {
                    if chrome::quiet_button(ui, "Connect AniList or MyAnimeList", true) {
                        app.open_dialog(Dialog::Settings);
                        app.tab = "Account";
                    }
                });
            }
            return;
        };
        if let Some(user) = session.filter(|s| s.0.blocked) {
            let until = user.0.blocked_until;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(32., 32.), Sense::hover());
                let color = ui.visuals().weak_text_color();
                let center = rect.center();
                let label = if until == 0 {
                    let line = egui::Stroke::new(1.3_f32, color);
                    ui.painter().circle_stroke(center, 7.5, line);
                    let offset = vec2(5.3, 5.3);
                    ui.painter()
                        .line_segment([center - offset, center + offset], line);
                    "Permanently blocked from commenting".to_owned()
                } else {
                    chrome::icon(ui, "Changelog", center, color);
                    accounts::sync_stamp(until)
                        .map(|end| format!("Commenting paused until {end}"))
                        .unwrap_or_else(|| "Commenting paused".to_owned())
                };
                ui.label(RichText::new(label).size(13.))
                    .on_hover_text("You can read comments and delete your own.");
            });
            return;
        }
        ui.horizontal_top(|ui| {
            app.comment_portrait(ui, 32.).on_hover_text(&who.name);
            ui.vertical(|ui| {
                let width = ui.available_width();
                ui.set_width(width);
                let field = ui.id().with("comment");
                let submit = ui.memory(|m| m.has_focus(field))
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
                let busy = self.pending.is_some();
                let input = chrome::vertical_scroll()
                    .id_salt("draft")
                    .auto_shrink([false, true])
                    .max_height(84.)
                    .show(ui, |ui| {
                        ui.add_enabled(
                            !busy,
                            chrome::input(
                                egui::TextEdit::multiline(&mut self.text)
                                    .id(field)
                                    .desired_rows(1)
                                    .hint_text(RichText::new("Add a comment").weak())
                                    .char_limit(1500)
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::Margin::symmetric(11, 9)),
                            ),
                        )
                    })
                    .inner;
                if input.changed() {
                    self.nonce = None;
                }
                ui.spacing_mut().interact_size.y = 36.;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled_ui(!busy, |ui| {
                            dialogs::switch(ui, "Spoiler", &mut self.spoiler)
                        })
                        .inner
                    {
                        self.nonce = None;
                    }
                    let count = self.text.chars().count();
                    let too_long = self.text.trim().lines().count() > 61;
                    let can_send = !busy && !self.text.trim().is_empty() && !too_long;
                    if too_long {
                        panels::caption(ui, "Use up to 61 lines.");
                    } else if count >= 1200 {
                        panels::caption(ui, format!("{count} / 1500"));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let send =
                            ui.add_enabled(can_send, accounts::account_button(ui, "Post", true));
                        if can_send && (send.clicked() || submit) {
                            self.submit(ui.ctx(), Some(who), session, Action::Post);
                        }
                    });
                });
            });
        });
    }

    fn feed(
        &mut self,
        ui: &mut Ui,
        who: Option<&Identity>,
        session: Option<&SignedIn>,
        hidden: &mut BTreeMap<String, String>,
    ) -> bool {
        ui.separator();
        let signed = session.map(|s| &s.0);
        let can_write = signed.is_some_and(|s| !s.blocked);
        let can_identify = who.is_none() || signed.is_some();
        let idle = self.pending.is_none();
        let mut changed = false;
        panels::body(ui, ("thread", self.scroll_id), |ui| {
            let mut action = None;
            let mut any = false;
            for item in &self.items {
                let author = &item.author;
                let mine = signed.is_some_and(|me| me.me.id == author.id);
                if !mine && hidden.contains_key(&author.id) {
                    continue;
                }
                if any {
                    ui.separator();
                }
                any = true;
                ui.push_id(item.id, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        self.portraits.show(ui, author);
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 3.;
                            let mut menu = Menu::new();
                            if mine {
                                menu.add(Choice::Delete, "Remove", "Delete comment");
                            } else {
                                menu.add(Choice::Hide, "Hide user", "Hide user");
                                if can_write {
                                    menu.divide();
                                    menu.add(Choice::Report("comment"), "Report", "Report comment");
                                    menu.add(Choice::Report("user"), "Account", "Report user");
                                }
                            }
                            ui.horizontal(|ui| {
                                let time = age(item.created);
                                let time_width = ui
                                    .painter()
                                    .layout_no_wrap(
                                        time.clone(),
                                        FontId::proportional(11.),
                                        ui.visuals().weak_text_color(),
                                    )
                                    .size()
                                    .x
                                    .ceil();
                                let name_width = (ui.available_width() - time_width - 50.).max(10.);
                                ui.allocate_ui_with_layout(
                                    vec2(name_width, 20.),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&author.name).font(chrome::bold(13.)),
                                            )
                                            .truncate(),
                                        )
                                    },
                                )
                                .inner
                                .on_hover_text(&author.name);
                                ui.add(
                                    egui::Label::new(RichText::new(time).weak().size(11.))
                                        .truncate(),
                                )
                                .on_hover_text(
                                    accounts::sync_time(item.created).unwrap_or_default(),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(choice) =
                                        menu.more(ui, "Comment actions", idle && can_identify, 26.)
                                    {
                                        action = Some((item.id, choice));
                                    }
                                });
                            });
                            if item.spoiler && !self.revealed.contains(&item.id) {
                                if chrome::quiet_button(ui, "Show spoiler", true) {
                                    self.revealed.insert(item.id);
                                }
                            } else {
                                ui.add(
                                    egui::Label::new(RichText::new(&item.body).size(13.))
                                        .wrap()
                                        .selectable(true),
                                );
                            }
                            ui.horizontal(|ui| {
                                let hint = if mine {
                                    "Your comment"
                                } else if who.is_none() {
                                    "Connect AniList or MyAnimeList to vote"
                                } else if !can_write {
                                    "Voting disabled"
                                } else {
                                    ""
                                };
                                for (value, count) in [(1, item.likes), (-1, item.dislikes)] {
                                    let active = item.vote == value;
                                    if vote_button(
                                        ui,
                                        value > 0,
                                        count,
                                        active,
                                        can_write && idle && !mine,
                                        hint,
                                    ) {
                                        action = Some((
                                            item.id,
                                            Choice::Vote(if active { 0 } else { value }),
                                        ));
                                    }
                                }
                                if item.spoiler
                                    && self.revealed.contains(&item.id)
                                    && chrome::quiet_button(ui, "Hide spoiler", false)
                                {
                                    self.revealed.remove(&item.id);
                                }
                            });
                        });
                    });
                });
            }
            if !any && self.loaded {
                ui.add_space(10.);
                ui.vertical_centered(|ui| {
                    if self.items.is_empty() {
                        ui.weak("No comments yet");
                    } else if chrome::quiet_button(ui, "Hidden users", true) {
                        self.screen = Screen::Hidden;
                    }
                });
            }
            if !idle {
                ui.vertical_centered(|ui| ui.spinner());
            } else if self.more && ui.button("Show older comments").clicked() {
                self.submit(ui.ctx(), who, session, Action::List { older: true });
            }
            if let Some((id, choice)) = action {
                self.message.clear();
                match choice {
                    Choice::Hide => {
                        if let Some(c) = self.items.iter().find(|c| c.id == id) {
                            hidden.insert(c.author.id.clone(), c.author.name.clone());
                            self.message = format!("{} hidden", c.author.name);
                            changed = true;
                        }
                    }
                    Choice::Vote(value) => {
                        self.submit(ui.ctx(), who, session, Action::Vote(id, value))
                    }
                    Choice::Report(target) => {
                        self.screen = Screen::Report(id, target);
                        self.reason = None;
                        self.detail.clear();
                    }
                    Choice::Delete => self.screen = Screen::Delete(id),
                }
            }
        });
        changed
    }
}

fn show_hidden(ui: &mut Ui, hidden: &mut BTreeMap<String, String>) -> bool {
    let mut undo = None;
    ui.push_id("hidden users", |ui| {
        if hidden.is_empty() {
            panels::caption(ui, "No hidden users");
        }
        for (id, name) in hidden.iter() {
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui(vec2((ui.available_width() - 86.).max(1.), 32.), |ui| {
                        ui.add(egui::Label::new(name).truncate())
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Unhide").clicked() {
                            undo = Some(id.clone());
                        }
                    });
                });
            });
            ui.separator();
        }
    });
    undo.is_some_and(|id| hidden.remove(&id).is_some())
}
