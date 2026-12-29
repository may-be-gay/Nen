use super::*;
use crate::catalog::credits::discussion;
use panels::caption;

struct Extra {
    id: u64,
    after: u32,
    title: &'static str,
    publisher: &'static str,
    url: &'static str,
}

// Minimum watched episode for each full, official feature. Keep later releases
// out of the catalog view, including their titles and thumbnails.
const EXTRAS: &[Extra] = &[
    Extra {
        id: 155015,
        after: 1,
        title: "Episode 1 · Fight choreography",
        publisher: "Netflix Anime",
        url: "https://www.youtube.com/watch?v=boFkoNjN2C0",
    },
    Extra {
        id: 105333,
        after: 12,
        title: "From storyboards to the screen",
        publisher: "Crunchyroll",
        url: "https://www.youtube.com/watch?v=ykEp0wlchiY",
    },
    Extra {
        id: 153518,
        after: 12,
        title: "Animating the opening",
        publisher: "KADOKAWA",
        url: "https://www.youtube.com/watch?v=vz7Pgkdx7fE",
    },
    Extra {
        id: 153518,
        after: 24,
        title: "Recording the voice cast",
        publisher: "KADOKAWA",
        url: "https://www.youtube.com/watch?v=06ZQ5thiDaQ",
    },
    Extra {
        id: 160831,
        after: 6,
        title: "Designing Guiron",
        publisher: "Netflix Anime",
        url: "https://www.youtube.com/watch?v=alBI_nPcsoQ",
    },
    Extra {
        id: 105143,
        after: 1,
        title: "Behind the English dub",
        publisher: "Toei Animation",
        url: "https://www.youtube.com/watch?v=dTt80bI62Sk",
    },
    Extra {
        id: 20,
        after: 220,
        title: "A message from Naruto’s voice actors",
        publisher: "VIZ",
        url: "https://www.viz.com/blog/posts/special-message-to-naruto-fans-1800",
    },
    Extra {
        id: 145064,
        after: 23,
        title: "Season 2 · Cast interviews",
        publisher: "JUJUTSU KAISEN · Japanese",
        url: "https://jujutsukaisen.jp/interview/archive.php",
    },
    Extra {
        id: 116674,
        after: 13,
        title: "Johnny Yong Bosch on meeting a fan",
        publisher: "VIZ",
        url: "https://www.youtube.com/watch?v=xJcxrBGlPc8",
    },
];

#[derive(Default)]
pub(in crate::app) struct Extras {
    offer: Option<(Anime, u32)>,
    pub(super) episode: u32,
    discussion: Option<(u64, u32, Result<Option<u64>>)>,
    loading: Option<(u64, u32)>,
}
impl Extras {
    pub(super) fn reset_episode(&mut self) {
        self.episode = 0;
    }
}
pub(in crate::app) const OFFER: &str = "Episode extras · View";
impl App {
    pub(in crate::app) fn offer_extras(&mut self, item: &Item) {
        if !self.lib.interests.offer_extras
            || self.lib.private
            || self.together.connected()
            || self
                .playing
                .as_ref()
                .is_none_or(|p| p.private || !p.end || !p.video_ready || p.duration <= 0.)
        {
            return;
        }
        let Item::Series(a, n) = item else { return };
        if a.adult || a.id == 0 {
            return;
        }
        self.credits.extras.offer = Some((a.clone(), *n));
        self.notice = OFFER.into();
    }
    pub(in crate::app) fn open_extras(&mut self, ctx: &Context) {
        let Some((a, n)) = self.credits.extras.offer.take() else {
            return;
        };
        self.select(a.clone());
        self.from_shelf = false;
        self.ep = n;
        self.show_credits(ctx, &a);
        self.credits.tab = 3;
        self.credits.extras.episode = n;
    }
    pub(in crate::app) fn receive_discussion(&mut self, id: u64, n: u32, r: Result<Option<u64>>) {
        if self.credits.extras.loading == Some((id, n)) {
            self.credits.extras.loading = None;
            self.credits.extras.discussion = Some((id, n, r));
        }
    }
    pub(super) fn watched_extras(&mut self, ui: &mut Ui, a: &Anime) {
        if self.lib.private {
            return;
        }
        let Some(e) = self.lib.entries.get(&a.id) else {
            return;
        };
        let upto = if completed_run(e) {
            a.episodes.max(e.progress).max(1)
        } else {
            e.progress
        }
        .min(10_000);
        let last = e
            .watched
            .range(1..=10_000)
            .next_back()
            .copied()
            .unwrap_or_default()
            .max(upto);
        if last == 0 {
            return;
        }
        let x = &mut self.credits.extras;
        let watched = |n| n > 0 && n <= last && (n <= upto || e.is_watched(n));
        let mut ep = if watched(x.episode) {
            x.episode
        } else if watched(self.ep) {
            self.ep
        } else {
            last
        };
        let previous = e
            .watched
            .range(1..ep)
            .next_back()
            .copied()
            .unwrap_or_default()
            .max(upto.min(ep - 1));
        let id = a.id;
        let mut lookup = false;
        ui.horizontal_wrapped(|ui| {
            if chrome::square(ui, "Previous", "Previous watched episode", previous > 0).clicked() {
                ep = previous;
            }
            let (number, _) = ui.allocate_exact_size(egui::vec2(98., 33.), egui::Sense::hover());
            ui.painter().text(
                number.center(),
                egui::Align2::CENTER_CENTER,
                format!("Episode {ep}"),
                chrome::bold(13.),
                ui.visuals().text_color(),
            );
            if chrome::square(ui, "Next", "Next watched episode", ep < last).clicked() {
                ep = if ep < upto {
                    ep + 1
                } else {
                    e.watched.range(ep + 1..).next().copied().unwrap_or(ep)
                };
            }
            let result = x
                .discussion
                .as_ref()
                .filter(|(i, n, _)| (*i, *n) == (id, ep));
            if x.loading == Some((id, ep)) {
                caption(
                    ui,
                    format!("{} Finding discussion", dialogs::loading_marker(ui.ctx())),
                );
            } else {
                match result.map(|(_, _, r)| r) {
                    Some(Ok(Some(thread))) => {
                        if panels::action(ui, "External", "Open discussion", false)
                            .on_hover_text("AniList · May contain spoilers")
                            .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                                "https://anilist.co/forum/thread/{thread}"
                            )));
                        }
                    }
                    Some(Ok(None)) => caption(ui, "No discussion found."),
                    _ => {
                        lookup = panels::action(
                            ui,
                            "Search",
                            if result.is_some() {
                                "Retry discussion search"
                            } else {
                                "Find discussion"
                            },
                            false,
                        )
                        .on_hover_text("Find this episode’s discussion on AniList")
                        .clicked();
                    }
                }
            }
        });
        x.episode = ep;
        if lookup {
            x.loading = Some((id, ep));
            let root = self.root.clone();
            self.work(ui.ctx(), move || {
                Msg::Discussion(id, ep, discussion(&root, id, ep))
            });
        }
        for extra in EXTRAS
            .iter()
            .filter(|v| v.id == id && v.after <= ep.min(upto))
        {
            self.media_link(ui, extra.title, extra.publisher, extra.url);
        }
        ui.separator();
    }

    pub(super) fn media_link(&mut self, ui: &mut Ui, name: &str, detail: &str, url: &str) {
        let clip = url
            .strip_prefix("https://www.youtube.com/watch?v=")
            .filter(|id| {
                id.len() == 11
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            });
        let row = panels::item_row(
            ui,
            name,
            detail,
            if clip.is_some() { 92. } else { 0. },
            false,
            panels::RowEnd::Icon("External"),
        );
        if let Some(id) = clip
            && ui.is_rect_visible(row.rect)
        {
            let rect = egui::Rect::from_center_size(
                row.rect.left_center() + egui::vec2(50., 0.),
                egui::vec2(80., 45.),
            );
            ui.painter().rect_filled(rect, 4., ui.visuals().panel_fill);
            let poster = format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg");
            let key = Self::edit_key(&poster);
            if !self.covers.contains_key(&key) {
                chrome::icon(ui, "Player", rect.center(), ui.visuals().weak_text_color());
            }
            self.picture(ui, key, &poster, rect, 4);
        }
        if row.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_owned()));
        }
    }
}
