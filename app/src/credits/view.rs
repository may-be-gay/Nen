use super::*;
use egui::{Align2, FontId, Rect, Sense, vec2};

// Stack each pair when the two names no longer fit side by side.
const CAST_COLUMNS: f32 = 448.;
const ACTOR_COLUMN: f32 = 0.48;
const TABS: [&str; 6] = [
    "Voice cast",
    "Staff",
    "Music",
    "Extras",
    "Audio & subs",
    "Following",
];

impl State {
    pub(in crate::app) fn episode_tab(&self) -> bool {
        self.selected.is_none() && matches!(self.tab, 0 | 2)
    }
}

impl Interests {
    pub(in crate::app) fn follow_role(&self, key: &str) -> Option<&str> {
        self.creators
            .get(key)?
            .role
            .lines()
            .next()?
            .split(" (")
            .next()
    }
}

impl App {
    pub(in crate::app) fn follow_portrait(&mut self, ui: &Ui, key: &str, rect: Rect) {
        if let Some(c) = self.lib.interests.creators.get(key).cloned() {
            self.creator_face(ui, rect.center(), &c, rect.width().min(rect.height()));
        }
    }

    pub(in crate::app) fn credits_panel(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = self.selected.clone() else {
            return true;
        };
        let tabs = if self.lib.private {
            &TABS[..5]
        } else {
            &TABS[..]
        };
        if self.credits.tab >= tabs.len() {
            self.credits.tab = 0;
            self.leave_credit();
            self.credits.filter.clear();
        }
        if panels::tabs(ui, &mut self.credits.tab, tabs) {
            self.leave_credit();
            self.credits.filter.clear();
        }
        let tab = self.credits.tab;
        if let Some(person) = self.credits.selected.clone() {
            return self.credit_detail(ui, &a, &person);
        }
        let data = self.credits.media.clone();
        match tab {
            0 => self.cast_controls(ui, &a),
            1 | 5 if tab == 1 || !self.lib.interests.creators.is_empty() => {
                panels::filter(
                    ui,
                    &mut self.credits.filter,
                    "Find a person or studio",
                    ui.available_width(),
                );
            }
            _ => {}
        }
        let key = (
            a.id,
            tab,
            self.credits.page,
            egui::Id::new(&self.credits.filter),
        );
        panels::body(ui, key, |ui| {
            if tab == 4 {
                self.tracks_tab(ui, &a);
                return false;
            }
            if tab == 3 {
                self.watched_extras(ui, &a);
            }
            if tab != 5 {
                if self.credits.loading {
                    caption(
                        ui,
                        format!("{} Loading credits", dialogs::loading_marker(ui.ctx())),
                    );
                    return false;
                }
                if !self.credits.error.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        caption(ui, "Credits unavailable");
                        if panels::action(ui, "Refresh", "Try again", false).clicked() {
                            self.request_credits(
                                ui.ctx(),
                                &a,
                                self.credits.language.clone(),
                                self.credits.page,
                                false,
                            );
                        }
                    });
                    if tab != 2 && tab != 3 {
                        return false;
                    }
                }
            }
            ui.spacing_mut().item_spacing.y = 3.;
            match tab {
                0 => self.cast_rows(ui, &a),
                1 | 5 => self.creator_rows(ui, &a, tab == 5),
                2 => self.theme_rows(ui),
                _ => self.extra_links(ui, &a, &data),
            }
            false
        })
    }

    fn leave_credit(&mut self) {
        if self.credits.selected.take().is_some() {
            self.credits.detail_request = 0;
            self.credits.detail_loading = false;
            self.credits.detail_failed = false;
        }
    }

    fn open_credit(&mut self, ctx: &Context, a: &Anime, person: Creator) {
        if person.role == "Voice actor" {
            self.credits.show_all = self.lib.private;
            self.request_roles(ctx, a.id, person.id, 1, false);
            self.credits.selected = Some(person);
        } else {
            self.request_works(ctx, person, 1);
        }
    }

    fn credit_detail(&mut self, ui: &mut Ui, a: &Anime, c: &Creator) -> bool {
        let voice = c.role == "Voice actor";
        let follow = !self.lib.private && self.lib.interests.creators.contains_key(&c.key());
        let label = if follow { "Unfollow" } else { "Follow" };
        let page = self.credits.detail_page;
        let more = if voice {
            self.credits.roles["pageInfo"]["hasNextPage"] == true
        } else {
            self.credits.works.more
        };
        let filter = voice && !self.lib.private;
        let paging = !self.credits.detail_loading && (page > 1 || more);
        let pager_width = 88. + ui.spacing().item_spacing.x * 2.;
        let mut reserve = if self.lib.private {
            0.
        } else {
            panels::action_width(ui, label) + ui.spacing().item_spacing.x
        };
        let inline = paging && !filter && ui.available_width() - reserve - pager_width >= 208.;
        if inline {
            reserve += pager_width + ui.spacing().item_spacing.x;
        }
        let mut next = None;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 45.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                if chrome::square(ui, "Previous", "Back", true).clicked() {
                    self.leave_credit();
                }
                let remaining = ui.available_width() - reserve;
                let (bounds, _) =
                    ui.allocate_exact_size(vec2(remaining.max(60.), 45.), Sense::hover());
                self.creator_face(ui, bounds.left_center() + vec2(21., 0.), c, 40.);
                let area = Rect::from_min_max(bounds.min + vec2(52., 0.), bounds.max);
                if person_label(ui, area, &c.name, "") {
                    ui.interact(area, ui.id().with("creator"), Sense::hover())
                        .on_hover_text(&c.name);
                }
                if !self.lib.private
                    && panels::action(ui, if follow { "Complete" } else { "Bell" }, label, false)
                        .clicked()
                {
                    if follow {
                        self.lib.interests.creators.remove(&c.key());
                    } else {
                        self.lib.interests.creators.insert(c.key(), c.clone());
                    }
                    self.picks.invalidate();
                    self.dirty = true;
                }
                if inline {
                    next = pages(ui, page, more);
                }
            },
        );
        if self.credits.selected.is_none() {
            return false;
        }
        if filter || (paging && !inline) {
            ui.horizontal(|ui| {
                ui.set_min_height(33.);
                if filter {
                    dialogs::switch(ui, "Include unwatched", &mut self.credits.show_all);
                }
                if paging {
                    ui.add_space((ui.available_width() - pager_width).max(0.));
                    next = pages(ui, page, more);
                }
            });
        }
        if let Some(page) = next {
            if voice {
                self.request_roles(ui.ctx(), a.id, c.id, page, false)
            } else {
                self.request_works(ui.ctx(), c.clone(), page)
            }
        }
        ui.separator();
        panels::body(ui, ("person", c.key(), page, self.credits.show_all), |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            if self.credits.detail_loading {
                caption(
                    ui,
                    format!("{} Loading credits", dialogs::loading_marker(ui.ctx())),
                );
                return false;
            }
            if self.credits.detail_failed {
                caption(ui, "Credits unavailable.");
                if panels::action(ui, "Refresh", "Try again", false).clicked() {
                    if voice {
                        self.request_roles(ui.ctx(), a.id, c.id, page, false)
                    } else {
                        self.request_works(ui.ctx(), c.clone(), page)
                    }
                }
                return false;
            }
            if voice {
                let rows = past_roles(&self.lib, &self.credits.roles, a.id, self.credits.show_all);
                if rows.is_empty() {
                    caption(
                        ui,
                        if self.credits.show_all {
                            "No other roles on this page."
                        } else {
                            "No watched roles on this page."
                        },
                    )
                }
                let mut seen = HashSet::new();
                for role in &rows {
                    let id = role.anime.id;
                    if !seen.insert(id) {
                        continue;
                    }
                    let parts = rows.iter().filter(|r| r.anime.id == id);
                    let hidden =
                        role.hidden && !self.credits.revealed_roles.contains(&(id, role.character));
                    let names = if hidden {
                        "Reveal roles".to_owned()
                    } else {
                        parts
                            .map(|r| r.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    if self.title_choice(ui, &role.anime, &names) {
                        if hidden {
                            self.credits.revealed_roles.insert((id, role.character));
                        } else {
                            self.select(role.anime.clone());
                            return true;
                        }
                    }
                }
            } else {
                let works = self.credits.works.clone();
                let mut seen = HashSet::new();
                for (anime, role) in &works.titles {
                    if (!self.lib.show_adult && anime.genres.iter().any(|g| g == "Ecchi"))
                        || !seen.insert(anime.id)
                    {
                        continue;
                    }
                    let year = if anime.year > 0 {
                        format!("{} · ", anime.year)
                    } else {
                        String::new()
                    };
                    if self.title_choice(ui, anime, &format!("{year}{role}")) {
                        self.select(anime.clone());
                        return true;
                    }
                }
                if seen.is_empty() {
                    caption(ui, "No titles on this page.")
                }
            }
            false
        })
    }

    fn cast_controls(&mut self, ui: &mut Ui, a: &Anime) {
        let more = self.credits.media["characters"]["pageInfo"]["hasNextPage"] == true;
        let page = self.credits.page;
        let can_page = page > 1 || more;
        let width = ui.available_width();
        let search_width = width - 131. - if can_page { 116. } else { 0. };
        ui.horizontal_wrapped(|ui| {
            panels::filter(
                ui,
                &mut self.credits.filter,
                "Character or actor",
                if search_width < 146. {
                    width
                } else {
                    search_width
                },
            );
            let langs = [
                "Japanese",
                "English",
                "Spanish",
                "French",
                "German",
                "Italian",
                "Portuguese",
                "Chinese",
                "Korean",
                "Hebrew",
                "Hungarian",
            ];
            if let Some(lang) =
                panels::select(ui, "Voice language", &self.credits.language, &langs, 122.)
                && lang != self.credits.language
            {
                self.request_credits(ui.ctx(), a, lang, 1, false);
            }
            if !self.credits.loading
                && let Some(next) = pages(ui, page, more)
            {
                self.request_credits(ui.ctx(), a, self.credits.language.clone(), next, false)
            }
        });
    }

    fn cast_rows(&mut self, ui: &mut Ui, a: &Anime) {
        let query = self.credits.filter.trim().to_lowercase();
        let cast = self.credits.cast.clone();
        let mut last = None;
        let mut group = 0;
        let mut shown = false;
        for row in cast.iter() {
            let Some(id) = row["id"].as_u64() else {
                continue;
            };
            let Some(actor_id) = row["actor_id"].as_u64() else {
                continue;
            };
            let first = last != Some(id);
            last = Some(id);
            if first {
                group += 1
            }
            if self.lib.spoiler_protection && !self.credits.reveal.contains(&id) {
                if first && query.is_empty() {
                    let r = panels::row(ui, &format!("Reveal character {group}"), "", 44., false);
                    chrome::icon(
                        ui,
                        "Account",
                        r.rect.left_center() + vec2(25., 0.),
                        ui.visuals().weak_text_color(),
                    );
                    if r.clicked() {
                        self.credits.reveal.insert(id);
                    }
                    shown = true;
                }
                continue;
            }
            let (name, actor) = (s(&row["name"]), s(&row["actor"]));
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !actor.to_lowercase().contains(&query)
            {
                continue;
            }
            let note = match s(&row["note"]) {
                "Series credit" => "",
                n => n,
            };
            let (part, credit) = if note == "Young" || note.starts_with("Young · ") {
                ("Young", note.strip_prefix("Young · ").unwrap_or(""))
            } else {
                ("", note)
            };
            let width = ui.available_width();
            let narrow = width < CAST_COLUMNS;
            let (rect, r) =
                ui.allocate_exact_size(vec2(width, if narrow { 55. } else { 45. }), Sense::click());
            let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
            let description = format!(
                "{name}{} voiced by {actor}{}",
                if part.is_empty() { "" } else { " (young)" },
                if credit.is_empty() {
                    String::new()
                } else {
                    format!(" · {credit}")
                }
            );
            r.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &description)
            });
            if r.gained_focus() {
                r.scroll_to_me(None)
            }
            let divider = shown;
            shown = true;
            if ui.is_rect_visible(rect) {
                let hot = r.hovered() || r.has_focus();
                let muted = ui.visuals().weak_text_color();
                let right = rect.right() - 29.;
                let y = rect.center().y;
                let left = rect.left();
                let rule = ui.visuals().window_stroke.color;
                if divider {
                    ui.painter().hline(
                        left + 7. ..=rect.right() - 7.,
                        rect.top() - 1.5,
                        egui::Stroke::new(1.0_f32, rule.gamma_multiply(0.65)),
                    );
                }
                if hot {
                    ui.painter()
                        .rect_filled(rect, 5., ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let region = |x: f32, end: f32| {
                    Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(end, rect.bottom()))
                };
                let mut clipped;
                if narrow {
                    self.face(
                        ui,
                        egui::pos2(left + 24., y),
                        portrait_id(id, false),
                        s(&row["picture"]),
                        name,
                        35.,
                    );
                    self.face(
                        ui,
                        egui::pos2(left + 64., y),
                        portrait_id(actor_id, true),
                        s(&row["actor_picture"]),
                        actor,
                        35.,
                    );
                    let name = if part.is_empty() {
                        name.to_owned()
                    } else {
                        format!("Young {name}")
                    };
                    let mut line = actor.to_owned();
                    if !credit.is_empty() {
                        line.push_str(" · ");
                        line.push_str(credit);
                    }
                    clipped = person_label(ui, region(left + 93., right), &name, &line);
                } else {
                    let split = left + width * ACTOR_COLUMN;
                    self.face(
                        ui,
                        egui::pos2(left + 27., y),
                        portrait_id(id, false),
                        s(&row["picture"]),
                        name,
                        38.,
                    );
                    clipped = person_label(ui, region(left + 57., split - 14.), name, part);
                    self.face(
                        ui,
                        egui::pos2(split + 20., y),
                        portrait_id(actor_id, true),
                        s(&row["actor_picture"]),
                        actor,
                        38.,
                    );
                    clipped |= person_label(ui, region(split + 50., right), actor, credit);
                }
                chrome::icon(
                    ui,
                    "Next",
                    rect.right_center() - vec2(15., 0.),
                    if hot {
                        ui.visuals().text_color()
                    } else {
                        muted
                    },
                );
                if clipped {
                    r.clone().on_hover_text(description);
                }
            }
            if r.clicked() {
                self.open_credit(
                    ui.ctx(),
                    a,
                    Creator {
                        id: actor_id,
                        name: actor.into(),
                        role: "Voice actor".into(),
                        studio: false,
                        picture: s(&row["actor_picture"]).into(),
                    },
                );
                return;
            }
        }
        if !shown {
            caption(
                ui,
                if query.is_empty() {
                    "No voices listed for this language."
                } else {
                    "No matches on this page."
                },
            );
        }
    }

    fn creator_rows(&mut self, ui: &mut Ui, a: &Anime, follows: bool) {
        let people = if follows {
            if self.lib.private {
                return;
            }
            Arc::new(self.lib.interests.creators.values().cloned().collect())
        } else {
            self.credits.people.clone()
        };
        let q = self.credits.filter.trim().to_lowercase();
        let people = people
            .iter()
            .filter(|c| {
                q.is_empty()
                    || c.name.to_lowercase().contains(&q)
                    || c.role.to_lowercase().contains(&q)
            })
            .collect::<Vec<_>>();
        if people.is_empty() {
            caption(
                ui,
                if !q.is_empty() {
                    "No matches."
                } else if follows {
                    "You haven’t followed anyone yet."
                } else {
                    "No staff credits available."
                },
            );
            return;
        }
        let columns = if ui.available_width() >= 492. { 2 } else { 1 };
        for studio in [false, true] {
            let group = people
                .iter()
                .copied()
                .filter(|c| c.studio == studio)
                .collect::<Vec<_>>();
            if group.is_empty() {
                continue;
            }
            if studio {
                ui.add_space(10.);
                ui.separator();
            }
            for pair in group.chunks(columns) {
                ui.columns(columns, |uis| {
                    for (ui, person) in uis.iter_mut().zip(pair) {
                        let note = person
                            .role
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .split(" (")
                            .next()
                            .unwrap_or_default();
                        let r = panels::row(ui, &person.name, note, 49., false);
                        self.creator_face(ui, r.rect.left_center() + vec2(28., 0.), person, 38.);
                        if person.role != note {
                            r.clone().on_hover_text(&person.role);
                        }
                        if r.clicked() {
                            self.open_credit(ui.ctx(), a, (*person).clone());
                        }
                    }
                });
            }
        }
    }

    fn creator_face(&mut self, ui: &Ui, center: egui::Pos2, c: &Creator, side: f32) {
        if c.studio {
            ui.painter()
                .circle_filled(center, side * 0.5, ui.visuals().panel_fill);
            chrome::icon(ui, "Studio", center, ui.visuals().weak_text_color());
        } else {
            self.face(
                ui,
                center,
                portrait_id(c.id, true),
                &c.picture,
                &c.name,
                side,
            );
        }
    }
    fn face(&mut self, ui: &Ui, center: egui::Pos2, id: u64, url: &str, name: &str, side: f32) {
        let area = Rect::from_center_size(center, vec2(side, side));
        if !ui.is_rect_visible(area) {
            return;
        }
        let radius = (side * 0.5) as u8;
        ui.painter()
            .circle_filled(center, side * 0.5, ui.visuals().panel_fill);
        if !self.covers.contains_key(&id) {
            let initials: String = name
                .split_whitespace()
                .take(2)
                .filter_map(|word| word.chars().next())
                .collect();
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                initials,
                chrome::bold(13.),
                ui.visuals().weak_text_color(),
            );
        }
        if has_photo(url) || self.covers.contains_key(&id) {
            self.picture(ui, id, url, area, radius);
        }
    }

    fn theme_rows(&mut self, ui: &mut Ui) {
        let ep = self.ep.max(1);
        let all = self.credits.themes.clone();
        let songs = api::episode_themes(&all, ep);
        let people = self.credits.people.clone();
        if all.is_empty() {
            caption(ui, "No music credits available.");
            return;
        }
        let others = all
            .iter()
            .filter(|song| !songs.contains(song))
            .collect::<Vec<_>>();
        let show_all = songs.is_empty();
        for song in &songs {
            self.theme_row(ui, song, &people);
        }
        if !others.is_empty() {
            ui.add_space(if show_all { 1. } else { 13. });
            heading(
                ui,
                if show_all {
                    "Series music"
                } else {
                    "Other themes"
                },
            );
            ui.add_space(5.);
            if self.lib.spoiler_protection && !self.credits.reveal.contains(&u64::MAX) {
                if panels::action(ui, "Music", "Show all themes", false).clicked() {
                    self.credits.reveal.insert(u64::MAX);
                }
            } else {
                for song in others {
                    self.theme_row(ui, song, &people);
                }
            }
        }
    }

    fn theme_row(&mut self, ui: &mut Ui, song: &Value, people: &[Creator]) {
        let artist = s(&song["artist"]);
        let title = s(&song["title"]);
        let kind = s(&song["kind"]);
        let range = s(&song["episodes"]);
        let person = people.iter().find(|c| {
            c.name.eq_ignore_ascii_case(artist) && c.role.contains("Theme Song Performance")
        });
        let site = api::artist_site(artist);
        let width = ui.available_width();
        let numbers = range
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .replace('-', "–");
        let name = if numbers.is_empty() {
            kind.to_owned()
        } else {
            format!("{kind} · Ep. {numbers}")
        };
        let muted = ui.visuals().weak_text_color();
        let fg = ui.visuals().text_color();
        let font = FontId::proportional(12.);
        let narrow = width < 355.;
        let text = if narrow {
            name.clone()
        } else if numbers.is_empty() {
            String::new()
        } else {
            format!("Ep. {numbers}")
        };
        let limit = if narrow {
            width - 68.
        } else {
            (width * 0.4).clamp(137., 220.)
        };
        let mut job = egui::text::LayoutJob::simple(text, font.clone(), muted, limit.max(20.));
        job.halign = if narrow {
            egui::Align::LEFT
        } else {
            egui::Align::RIGHT
        };
        let range_text = ui.fonts_mut(|f| f.layout_job(job));
        let h = if narrow {
            51. + range_text.size().y
        } else {
            53_f32.max(33. + range_text.size().y)
        };
        let (rect, r) = ui.allocate_exact_size(vec2(width, h), Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{title} by {artist} · {name} · Apple Music"),
            )
        });
        if r.gained_focus() {
            r.scroll_to_me(None)
        }
        if !ui.is_rect_visible(rect) {
            return;
        }
        let center = rect.left_center() + vec2(27., 0.);
        let artist_top = if narrow {
            rect.top() + 24.
        } else {
            rect.center().y
        };
        let x = rect.left() + 58.;
        let right = rect.right()
            - if narrow {
                9.
            } else {
                range_text.size().x.max(90.) + 22.
            };
        let line = |y: f32, x2: f32| Rect::from_min_max(egui::pos2(x, y), egui::pos2(x2, y + 20.));
        let clickable = person.is_some() || site.is_some();
        let artist_width = ui
            .painter()
            .layout_no_wrap(artist.to_string(), font.clone(), muted)
            .size()
            .x;
        let artist_rect = line(artist_top, right.min(x + artist_width + 20.));
        let artist_link = clickable.then(|| {
            let response = ui
                .interact(artist_rect, r.id.with("artist"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, artist));
            response.on_hover_text(if person.is_some() {
                format!("View credits for {artist}")
            } else {
                format!("{artist} · Official site")
            })
        });
        let active = artist_link
            .as_ref()
            .is_some_and(|a| a.hovered() || a.has_focus());
        let hot = r.hovered() || r.has_focus();
        if hot || active {
            ui.painter()
                .rect_filled(rect, 5., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        if let Some(p) = person {
            self.creator_face(ui, center, p, 38.);
        } else {
            ui.painter()
                .circle_filled(center, 19., ui.visuals().panel_fill);
            chrome::icon(ui, "Music", center, muted);
        }
        let title_width = ui
            .painter()
            .layout_no_wrap(title.to_owned(), chrome::bold(13.), fg)
            .size()
            .x;
        let end = (x + title_width).min(right - 20.);
        chrome::text_line(
            ui,
            line(artist_top - 20., right - 20.),
            title,
            chrome::bold(13.),
            fg,
        );
        chrome::icon(
            ui,
            "OpenLink",
            egui::pos2(end + 10., artist_top - 10.),
            if hot { fg } else { muted },
        );
        let mut text = artist_rect;
        if clickable {
            text.max.x -= 20.;
        }
        if person.is_some() || active {
            chrome::icon(
                ui,
                if person.is_some() { "Next" } else { "OpenLink" },
                artist_rect.right_center() - vec2(8., 0.),
                if active { fg } else { muted },
            );
        }
        chrome::text_line(
            ui,
            text,
            artist,
            font.clone(),
            if active { fg } else { muted },
        );
        if narrow {
            ui.painter()
                .galley(egui::pos2(x, artist_top + 20.), range_text, muted);
        } else {
            let end = rect.right_center() - vec2(9., 0.);
            ui.painter().text(
                end - vec2(0., range_text.size().y * 0.5),
                egui::Align2::RIGHT_CENTER,
                kind,
                font,
                fg,
            );
            if !numbers.is_empty() {
                ui.painter().galley(
                    end + vec2(0., 9. - range_text.size().y * 0.5),
                    range_text,
                    muted,
                );
            }
        }
        if artist_link.is_some_and(|link| link.clicked()) {
            if let Some(c) = person {
                self.request_works(ui.ctx(), c.clone(), 1)
            } else if let Some(link) = site {
                ui.ctx().open_url(egui::OpenUrl::new_tab(link));
            }
        } else if r
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("Find {title} by {artist} on Apple Music\n{name}"))
            .clicked()
            && let Some(url) = api::music_search(song)
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }

    fn extra_links(&mut self, ui: &mut Ui, a: &Anime, data: &Value) {
        let reveal = !self.lib.spoiler_protection
            || self.credits.reveal.contains(&0)
            || !self.lib.private && self.lib.entries.get(&a.id).is_some_and(completed_run);
        let mut links = Vec::new();
        let trailer = a.trailer.len() == 11
            && a.trailer
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        let mut seen = BTreeSet::new();
        for link in array(&data["externalLinks"]) {
            let (site, href) = (s(&link["site"]), s(&link["url"]));
            if matches!(
                site,
                "Official Site" | "YouTube" | "Twitter" | "Instagram" | "TikTok" | "Bilibili TV"
            ) && href.starts_with("https://")
                && seen.insert(site)
            {
                links.push((
                    if site == "Official Site" {
                        "Official site"
                    } else {
                        site
                    },
                    href,
                ));
            }
        }
        ui.spacing_mut().item_spacing.y = 9.;
        let categories = CATEGORIES
            .iter()
            .map(|name| (*name, notes(data, name)))
            .filter(|(_, tags)| !tags.is_empty())
            .collect::<Vec<_>>();
        if !reveal && (trailer || !links.is_empty() || !categories.is_empty()) {
            if panels::action(ui, "Player", "Reveal series extras", false).clicked() {
                self.credits.reveal.insert(0);
            }
            return;
        }
        if trailer {
            self.media_link(
                ui,
                "Trailer",
                "YouTube",
                &format!("https://www.youtube.com/watch?v={}", a.trailer),
            );
        }
        if !links.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(16., 2.);
                for (label, href) in links {
                    chrome::external_link(ui, label, href);
                }
            });
        }
        if !categories.is_empty() {
            ui.add_space(6.);
            heading(ui, "Content notes");
            for (label, tags) in categories {
                ui.horizontal_wrapped(|ui| {
                    let (area, _) = ui.allocate_exact_size(vec2(111., 20.), Sense::hover());
                    chrome::text_line(
                        ui,
                        area,
                        label,
                        chrome::bold(13.),
                        ui.visuals().text_color(),
                    );
                    caption(ui, tags.join(", "));
                });
            }
        } else if seen.is_empty()
            && !trailer
            && (self.lib.private || self.credits.extras.episode == 0)
        {
            caption(ui, "No series extras available.");
        }
    }
}

fn pages(ui: &mut Ui, page: u32, more: bool) -> Option<u32> {
    if page <= 1 && !more {
        return None;
    }
    if chrome::square(ui, "Previous", "Previous page", page > 1).clicked() {
        return Some(page.saturating_sub(1).max(1));
    }
    let (r, _) = ui.allocate_exact_size(vec2(22., 32.), Sense::hover());
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        page.to_string(),
        chrome::bold(12.),
        ui.visuals().text_color(),
    );
    if chrome::square(ui, "Next", "Next page", more).clicked() {
        return Some(page + 1);
    }
    None
}

fn person_label(ui: &Ui, bounds: Rect, name: &str, note: &str) -> bool {
    let line = if note.is_empty() {
        bounds
    } else {
        Rect::from_center_size(bounds.center() - vec2(0., 9.), vec2(bounds.width(), 19.))
    };
    let mut cut = chrome::text_line(ui, line, name, chrome::bold(13.), ui.visuals().text_color());
    if !note.is_empty() {
        cut |= chrome::text_line(
            ui,
            line.translate(vec2(0., 18.)),
            note,
            FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        );
    }
    cut
}
