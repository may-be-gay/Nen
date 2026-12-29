//! Paste a Nen link into search. The link contains a catalog ID and an
//! optional episode, cut, timestamp and message. Never serialize a library row.
use super::*;
use url::Url;

#[derive(Default)]
pub(in crate::app) struct Share {
    link: Link,
    anime: Option<Anime>,
    imported: bool,
    reveal: bool,
    missing: bool,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct Link {
    id: u64,
    episode: Option<u32>,
    edit: Option<String>,
    millis: Option<u64>,
    end_ms: Option<u64>,
    note: String,
}

fn clean(text: &str) -> bool {
    text.chars().count() <= 140
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && !text.contains(":/")
        && !text.contains('\\')
        && !text.split_whitespace().any(|word| {
            let s = word
                .trim_start_matches(['(', '[', '"', '\''])
                .to_ascii_lowercase();
            (s.starts_with('/') && s.len() > 1)
                || s.starts_with("~/")
                || s.starts_with("../")
                || s.starts_with("./")
                || s.starts_with("www.")
                || s.starts_with("file:")
                || s.starts_with("magnet:")
        })
}

// Player messages carry seconds. A saved loop has two endpoints and must
// stay distinct from a single bookmark at the same starting time.
fn times(value: &str, duration: f64) -> Option<(u64, Option<u64>)> {
    if !duration.is_finite() || duration <= 0. {
        return None;
    }
    // Match the tolerance for saved loops when mpv rounds the final frame.
    let convert = |s: &str| {
        let t = s.parse::<f64>().ok()?;
        (0.0..=(duration + 0.01).min(86400.))
            .contains(&t)
            .then(|| (t.min(duration) * 1000.).round() as u64)
    };
    let Some((start, end)) = value.split_once(':') else {
        return Some((convert(value)?, None));
    };
    let (a, b) = (convert(start)?, convert(end)?);
    (b >= a + 1000).then_some((a, Some(b)))
}
impl Link {
    fn from_video(v: &Video, millis: Option<u64>) -> Option<Self> {
        let mut out = Self {
            id: v.id()?,
            millis,
            ..Default::default()
        };
        match &v.key {
            Key::Episode(_, n) => out.episode = Some(*n),
            Key::Edit(_, key) => out.edit = Some(key.clone()),
            Key::Local(..) => return None,
        }
        Some(out)
    }
    fn valid(&self) -> bool {
        (1..=i32::MAX as u64).contains(&self.id)
            && clean(&self.note)
            && self.episode.is_none_or(|n| (1..=10_000).contains(&n))
            && self
                .edit
                .as_deref()
                .is_none_or(|key| self.episode.is_none() && edits::lookup(self.id, key).is_some())
            && self.millis.is_none_or(|ms| {
                ms <= 86_400_000 && (self.episode.is_some() || self.edit.is_some())
            })
            && self.end_ms.is_none_or(|end| {
                end <= 86_400_000 && self.millis.is_some_and(|ms| end >= ms + 1000)
            })
    }
    fn encode(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let mut url = Url::parse(&format!("nen://watch/{}", self.id)).ok()?;
        if let Some(ep) = self.episode {
            url.query_pairs_mut()
                .append_pair("episode", &ep.to_string());
        }
        if let Some(k) = &self.edit {
            url.query_pairs_mut().append_pair("edit", k);
        }
        if let Some(ms) = self.millis {
            url.query_pairs_mut().append_pair("ms", &ms.to_string());
        }
        if let Some(end) = self.end_ms {
            url.query_pairs_mut().append_pair("end", &end.to_string());
        }
        if !self.note.trim().is_empty() {
            url.query_pairs_mut().append_pair("note", self.note.trim());
        }
        Some(url.to_string())
    }
    fn decode(text: &str) -> Option<Self> {
        const PREFIX: &str = "nen://watch/";
        if text.len() > 2048
            || !text.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX)
            || text.chars().any(char::is_control)
        {
            return None;
        }
        let path = text[PREFIX.len()..].split('?').next()?;
        if !path.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id = path.parse::<u64>().ok()?;
        let url = Url::parse(text).ok()?;
        if url.fragment().is_some() {
            return None;
        }
        let mut link = Self {
            id,
            ..Default::default()
        };
        let mut used = HashSet::new();
        for (k, v) in url.query_pairs() {
            if !used.insert(k.clone()) {
                return None;
            }
            match k.as_ref() {
                "episode" => link.episode = Some(v.parse().ok()?),
                "edit" => link.edit = Some(v.into_owned()),
                "ms" => link.millis = Some(v.parse().ok()?),
                "end" => link.end_ms = Some(v.parse().ok()?),
                "note" => link.note = v.into_owned(),
                _ => return None,
            }
        }
        link.valid().then_some(link)
    }
    fn label(&self) -> String {
        let mut s = self
            .edit
            .as_deref()
            .and_then(|id| edits::lookup(self.id, id))
            .map(|e| e.label(false))
            .or_else(|| self.episode.map(|n| format!("Episode {n}")))
            .unwrap_or_default();
        if let Some(ms) = self.millis {
            s.push_str(&format!(" · {}", stamp(ms as f64 / 1000.)));
        }
        if let Some(end) = self.end_ms {
            s.push_str(&format!(" to {}", stamp(end as f64 / 1000.)));
        }
        s
    }
}

impl App {
    pub(in crate::app) fn recommend(
        &mut self,
        a: &Anime,
        episode: Option<u32>,
        edit: Option<&Edit>,
    ) {
        self.compose_share(
            a,
            Link {
                id: a.id,
                episode,
                edit: edit.map(|e| e.id.clone()),
                ..Default::default()
            },
        );
    }
    fn compose_share(&mut self, a: &Anime, link: Link) {
        if self.lib.private {
            return;
        }
        if !link.valid() {
            self.notice = "This item cannot be shared.".into();
            return;
        }
        self.share = Share {
            anime: Some(a.clone()),
            link,
            reveal: true,
            ..Default::default()
        };
        self.open_dialog(Dialog::Panel(Panel::Recommend));
    }
    pub(super) fn share_saved_moment(&mut self, index: usize) {
        let Some(moment) = self.lib.moments.get(index) else {
            return;
        };
        // Do not prefill a sender's personal note.
        if let Some(mut link) = Link::from_video(&moment.video, Some(moment.millis)) {
            link.end_ms = moment.end_ms;
            self.compose_share(&moment.video.anime(self), link);
        }
    }
    pub(in crate::app) fn share_playing(&mut self, ctx: &Context, value: &str) {
        let Some(p) = &self.playing else { return };
        if p.private || self.lib.private || !p.video_ready || self.source_switch.is_some() {
            return;
        }
        let Some((start, end_ms)) = times(value, p.duration) else {
            return;
        };
        let Some(mut link) = Video::current(p).and_then(|v| Link::from_video(&v, Some(start)))
        else {
            return;
        };
        link.end_ms = end_ms;
        let Some(encoded) = link.encode() else { return };
        ctx.copy_text(encoded);
        self.player_notice(if end_ms.is_some() {
            "Loop link copied"
        } else {
            "Moment link copied"
        });
    }
    pub(in crate::app) fn import_share(&mut self, ctx: &Context) {
        let parsed = Link::decode(self.query.trim());
        self.query.clear();
        self.dismiss_search();
        let Some(link) = parsed else {
            self.notice = "Invalid Nen recommendation.".into();
            return;
        };
        let id = link.id;
        let adult = self.lib.show_adult;
        let local = self
            .lib
            .entries
            .get(&id)
            .filter(|v| v.anime.id == id && !self.lib.private)
            .map(|v| v.anime.clone())
            .or_else(|| self.selected.as_deref().filter(|a| a.id == id).cloned())
            .filter(|a| adult || !a.adult && !a.genres.iter().any(|g| g == "Ecchi"));
        if local.is_none() {
            let offline = self.offline.clone();
            self.work(ctx, move || {
                Msg::Recommendation(
                    id,
                    offline
                        .title(id, adult)
                        .or_else(|| catalog::by_id(id, adult).ok()),
                )
            });
        }
        self.share = Share {
            link,
            anime: local,
            imported: true,
            ..Default::default()
        };
        self.open_dialog(Dialog::Panel(Panel::Recommend));
    }
    pub(in crate::app) fn accept_recommendation(&mut self, id: u64, anime: Option<Anime>) {
        if self.dialog == Some(Dialog::Panel(Panel::Recommend))
            && self.share.imported
            && self.share.link.id == id
        {
            self.share.anime = anime.filter(|a| {
                a.id == id
                    && (self.lib.show_adult || !a.adult && !a.genres.iter().any(|g| g == "Ecchi"))
            });
            self.share.missing = self.share.anime.is_none();
        }
    }
    pub(in crate::app) fn share_panel(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = &self.share.anime else {
            ui.label(if self.share.missing {
                "This title isn’t available."
            } else {
                "Finding title"
            });
            return false;
        };
        let a = a.clone();
        let has_details = self.share.link.episode.is_some()
            || self.share.link.edit.is_some()
            || !self.share.link.note.is_empty();
        ui.spacing_mut().item_spacing.y = 12.;
        ui.horizontal(|ui| {
            if !a.cover.is_empty() && ui.available_width() >= 184. {
                let (rect, _) = ui.allocate_exact_size(vec2(52., 78.), Sense::hover());
                ui.painter().rect_filled(rect, 4., ui.visuals().panel_fill);
                self.poster(ui, &a, rect, 1.);
                ui.add_space(5.);
            }
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.;
                if !a.cover.is_empty() && ui.available_width() > 150. {
                    ui.add_space(if has_details { 7. } else { 15. });
                }
                panels::heading(ui, &a.title);
                let mut meta = Vec::new();
                if !a.format.is_empty() {
                    meta.push(discover::format_name(&a.format).to_owned());
                }
                if a.year > 0 {
                    meta.push(a.year.to_string());
                }
                if !meta.is_empty() {
                    panels::caption(ui, meta.join(" · "));
                }
                if self.share.imported
                    && has_details
                    && chrome::disclosure(ui, "Show details", "Hide details", self.share.reveal)
                {
                    self.share.reveal = !self.share.reveal;
                }
                if self.share.reveal {
                    let label = self.share.link.label();
                    if !label.is_empty() {
                        ui.label(label);
                    }
                }
            });
        });
        if !self.share.imported {
            let field = ui.add(chrome::input(
                egui::TextEdit::singleline(&mut self.share.link.note)
                    .hint_text(egui::RichText::new("Add a message").weak())
                    .margin(egui::Margin::symmetric(10, 7))
                    .char_limit(140)
                    .desired_width(f32::INFINITY),
            ));
            field.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Optional message")
            });
            let link = self.share.link.encode();
            let copy = ui
                .horizontal_wrapped(|ui| {
                    let copy = ui
                        .add_enabled_ui(link.is_some(), |ui| {
                            panels::action(ui, "Copy", "Copy link", true)
                                .on_hover_text("Paste the link into Nen’s search bar.")
                                .clicked()
                        })
                        .inner;
                    if link.is_none() {
                        panels::caption(ui, "Remove links and file paths.");
                    }
                    copy
                })
                .inner;
            if let Some(link) = link
                && (copy || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                ui.ctx().copy_text(link);
                self.notice = "Recommendation copied.".into();
                return true;
            }
            return false;
        }
        let link = &self.share.link;
        if self.share.reveal && !link.note.is_empty() {
            ui.label(&link.note);
        }
        let edit = link.edit.as_deref().and_then(|id| edits::lookup(a.id, id));
        let ep = link.episode.unwrap_or(1);
        let available = edit.is_some()
            || !a.upcoming(ep, now())
                && a.episode_total().is_none_or(|total| ep <= total)
                && (a.format != "MOVIE" || ep == 1);
        let video = edit
            .map(|e| Video::edited(&a, e))
            .unwrap_or_else(|| Video::episode(&a, ep));
        let millis = link.millis;
        let end_ms = link.end_ms;
        let visible = self.share.reveal || link.episode.is_none() && edit.is_none();
        if !available && visible {
            panels::caption(ui, "This episode isn’t available yet.");
        }
        ui.horizontal_wrapped(|ui| {
            if available && visible && self.can_use_queue() {
                if let Some(millis) = millis {
                    let m = Moment {
                        video: video.clone(),
                        millis,
                        end_ms,
                        text: String::new(),
                    };
                    let looped = m.end_ms.is_some();
                    if panels::action(
                        ui,
                        "Player",
                        if looped { "Play loop" } else { "Play moment" },
                        true,
                    )
                    .clicked()
                    {
                        self.open_personal(ui.ctx(), video, Some(m));
                        return true;
                    }
                    if chrome::square_sized(
                        ui,
                        "Bookmark",
                        if looped { "Save loop" } else { "Save moment" },
                        true,
                        32.,
                    )
                    .clicked()
                    {
                        if !self.lib.moments.iter().any(|v| {
                            v.video.key == m.video.key
                                && v.millis.abs_diff(millis) < 500
                                && v.end_ms == m.end_ms
                        }) {
                            self.lib.moments.push(m);
                            self.dirty = true;
                        }
                        self.notice = "Saved to Notes.".into();
                        return true;
                    }
                }
                let enqueue = if millis.is_some() {
                    chrome::square_sized(ui, "Queue", "Queue episode", true, 32.)
                } else {
                    panels::action(ui, "Queue", "Add to queue", false)
                };
                if enqueue.clicked() {
                    self.queue_video(video, false);
                    return true;
                }
            }
            if chrome::quiet_button(ui, "View title", true) {
                self.select(a);
                return true;
            }
            false
        })
        .inner
    }
}
