use super::*;
#[path = "extras.rs"]
mod extras;
#[path = "credits/view.rs"]
mod view;
use crate::catalog::credits::{self as api, array, s};
pub(super) use extras::OFFER;
use panels::{caption, heading};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub(crate) struct Interests {
    pub(super) offer_extras: bool,
    creators: BTreeMap<String, Creator>,
    warnings: BTreeSet<String>,
    pub(super) sequels: BTreeMap<u64, Anime>,
    pub(super) announcements: BTreeMap<u64, Anime>,
    pub(super) exclude: BTreeMap<u64, String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Creator {
    id: u64,
    name: String,
    role: String,
    studio: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    picture: String,
}
impl Creator {
    fn key(&self) -> String {
        format!(
            "{}:{}",
            if self.studio {
                "studio"
            } else if self.role == "Voice actor" {
                "voice"
            } else {
                "staff"
            },
            self.id
        )
    }
}

#[derive(Default)]
pub(super) struct State {
    extras: extras::Extras,
    request: u64,
    loading: bool,
    page: u32,
    detail_page: u32,
    detail_request: u64,
    detail_loading: bool,
    detail_failed: bool,
    tab: usize,
    language: String,
    media: Arc<Value>,
    cast: Arc<Vec<Value>>,
    people: Arc<Vec<Creator>>,
    themes: Arc<Vec<Value>>,
    roles: Arc<Value>,
    show_all: bool,
    selected: Option<Creator>,
    works: Arc<api::Works>,
    error: String,
    checked: HashSet<u64>,
    pending: Option<&'static Edit>,
    note_details: bool,
    reveal: HashSet<u64>,
    revealed_roles: HashSet<(u64, u64)>,
    filter: String,
}

impl State {
    fn set_media(&mut self, media: Value, themes: &Value, ep: u32) {
        // Reuse the same rows while scrolling, filtering and opening a profile.
        self.cast = Arc::new(api::cast(&media, Some(ep.max(1))));
        self.people = Arc::new(staff(&media));
        self.themes = Arc::new(api::theme_list(themes));
        self.media = Arc::new(media);
    }

    fn start_detail(&mut self, page: u32) -> u64 {
        self.detail_page = page;
        self.detail_request = next_request_id();
        self.detail_loading = true;
        self.detail_failed = false;
        self.revealed_roles.clear();
        self.detail_request
    }
}

pub(super) enum Reply {
    Advisory(u64, u64, Result<Value>),
    Credits(u64, u64, Option<u64>, Result<Value>, Value),
    Roles(u64, u64, Option<u64>, u64, Result<Value>),
    Works(u64, u64, Result<api::Works>),
}
fn names(key: &str) -> &'static [&'static str] {
    match key {
        "Violence" => &["Gore", "Torture", "Body Horror", "War", "Cannibalism"],
        "Sexual content" => &[
            "Nudity",
            "Sexual Violence",
            "Rape",
            "Sexual Abuse",
            "Incest",
        ],
        "Self-harm" => &["Suicide", "Self-Harm"],
        "Abuse" => &["Bullying", "Abuse", "Child Abuse", "Domestic Abuse"],
        "Substances" => &["Drugs", "Alcohol", "Smoking"],
        _ => &[],
    }
}
const CATEGORIES: [&str; 5] = [
    "Violence",
    "Sexual content",
    "Self-harm",
    "Abuse",
    "Substances",
];
fn notes(media: &Value, category: &str) -> Vec<String> {
    array(&media["tags"])
        .iter()
        .filter(|t| {
            t["rank"].as_u64().unwrap_or(0) >= 50 && names(category).contains(&s(&t["name"]))
        })
        .map(|t| s(&t["name"]).to_owned())
        .collect()
}
fn staff(media: &Value) -> Vec<Creator> {
    let mut rows: Vec<Creator> = vec![];
    for key in ["studios", "staff"] {
        let studio = key == "studios";
        for edge in array(&media[key]["edges"]) {
            let Some(id) = edge["node"]["id"].as_u64() else {
                continue;
            };
            let name = &edge["node"]["name"];
            let name = if studio { s(name) } else { s(&name["full"]) };
            let role = if !studio {
                s(&edge["role"])
            } else if edge["isMain"] == true {
                "Main studio"
            } else {
                "Supporting studio"
            };
            if let Some(existing) = rows.iter_mut().find(|c| c.id == id && c.studio == studio) {
                if !role.is_empty() && !existing.role.lines().any(|r| r == role) {
                    existing.role.push('\n');
                    existing.role.push_str(role);
                }
            } else if !name.is_empty() {
                rows.push(Creator {
                    id,
                    name: name.to_owned(),
                    role: role.to_owned(),
                    studio,
                    picture: s(&edge["node"]["image"]["medium"]).into(),
                })
            }
        }
    }
    rows
}
struct PastRole {
    character: u64,
    name: String,
    anime: Anime,
    hidden: bool,
}

fn completed_run(e: &crate::library::Entry) -> bool {
    e.status == "COMPLETED"
        || e.completed.is_some()
        || e.repeat > 0
        || e.history.iter().any(|run| run.completed.is_some())
}

fn past_roles(lib: &Library, rows: &Value, here: u64, all: bool) -> Vec<PastRole> {
    let mut out = Vec::new();
    for edge in array(&rows["edges"]) {
        let node = &edge["node"];
        if node["isAdult"] != false {
            continue;
        }
        let Some(a) = catalog::parse(node) else {
            continue;
        };
        if a.id == here || (!lib.show_adult && a.genres.iter().any(|g| g == "Ecchi")) {
            continue;
        }
        // The actor's filmography has no first appearance dates. A partly
        // watched series may include characters the viewer has not met.
        let entry = lib.entries.get(&a.id).filter(|_| !lib.private);
        let finished = entry.is_some_and(completed_run);
        let watched = finished
            || entry.is_some_and(|e| {
                e.progress > 0 || !e.watched.is_empty() || e.status == "REPEATING"
            });
        if !all && !watched {
            continue;
        }
        for c in array(&edge["characters"]) {
            let Some(character) = c["id"].as_u64().filter(|id| *id > 0) else {
                continue;
            };
            let name = s(&c["name"]["full"]);
            if !name.is_empty() {
                out.push(PastRole {
                    character,
                    name: name.to_owned(),
                    anime: a.clone(),
                    hidden: lib.spoiler_protection && !finished,
                });
            }
        }
    }
    out
}
fn attach_notes(lib: &Library, item: &Item, cast: &mut [Value]) {
    let Some(id) = item.series_id() else { return };
    if lib.private || lib.notes.is_empty() {
        return;
    }
    let prefix = format!("{id}:");
    let mut notes = Vec::new();
    let edits = if let Item::Edit(_, e, _) = item {
        e.index(id).map(|n| &edits::catalog(id)[..=n])
    } else {
        None
    };
    for (key, note) in lib
        .notes
        .range(prefix.clone()..)
        .take_while(|(k, _)| k.starts_with(&prefix))
    {
        let suffix = &key[prefix.len()..];
        let rank = match item {
            _ if suffix == "0" => 0,
            Item::Series(_, n) => match suffix.parse::<u32>() {
                Ok(ep) if ep <= *n => ep,
                _ => continue,
            },
            Item::Edit(..) => match edits.and_then(|rows| {
                rows.iter()
                    .position(|e| Some(e.episode_id()) == suffix.strip_prefix("edit:"))
            }) {
                Some(index) => index as u32 + 1,
                _ => continue,
            },
            _ => continue,
        };
        let words = note
            .text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect::<HashSet<_>>();
        notes.push((rank, words, &note.text));
    }
    notes.sort_by_key(|(rank, ..)| std::cmp::Reverse(*rank));
    for c in cast {
        let given = s(&c["given"]).to_lowercase();
        if given.chars().count() < 2 {
            continue;
        }
        if let Some((_, _, note)) = notes.iter().find(|(_, words, _)| words.contains(&given)) {
            c["personal"] = json!(
                note.split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(180)
                    .collect::<String>()
            );
        }
    }
}
// Keep playback-specific URLs and song actions on the host. Never let a
// player message supply a file name or a remote URL.
#[derive(Default)]
pub(super) struct PlayerCredits {
    photos: HashMap<u64, String>,
    queue: std::collections::VecDeque<u64>,
    pending: HashSet<u64>,
    ready: HashSet<u64>,
    songs: Vec<Value>,
}
fn portrait_id(id: u64, person: bool) -> u64 {
    (1 << 63) | (1 << 61) | (u64::from(person) << 60) | id
}
fn has_photo(url: &str) -> bool {
    !url.contains("/default.") && App::picture_url(url)
}
impl PlayerCredits {
    fn set_page(&mut self, cast: &mut [Value], songs: Vec<Value>) {
        self.photos.clear();
        self.queue.clear();
        self.songs = songs;
        for row in cast {
            for (field, id, output, person) in [
                ("picture", "id", "portrait", false),
                ("actor_picture", "actor_id", "actor_portrait", true),
            ] {
                let pic = row[field].take();
                let Some(url) = pic.as_str().filter(|url| has_photo(url)) else {
                    continue;
                };
                let Some(id) = row[id].as_u64() else { continue };
                let key = portrait_id(id, person);
                self.photos.insert(key, url.to_owned());
                row[output] = json!(format!("{key:x}"));
            }
        }
    }
}
impl Playing {
    fn send_portrait(&self, key: u64) {
        let _ = self.player.control(json!([
            "script-message",
            "nen-portrait",
            format!("{key:x}")
        ]));
    }
}
impl App {
    fn load_portraits(&mut self, ctx: &Context) {
        loop {
            let Some(p) = self.playing.as_mut() else {
                return;
            };
            let c = &mut p.previews.credits;
            if c.pending.len() >= 3 {
                return;
            }
            let Some(key) = c.queue.pop_front() else {
                return;
            };
            let Some(url) = c.photos.get(&key).cloned() else {
                continue;
            };
            if !c.pending.insert(key) {
                continue;
            }
            let dir = p.player.preview_dir().to_owned();
            let covers = self.root.join("covers");
            self.work(ctx, move || {
                let ok = Self::read_picture(&covers, key, &url).is_some_and(|img| {
                    fs::write(
                        dir.join(format!("credit-{key:x}.bgra")),
                        player_tools::player_image(&img, [38, 38], false, 19.),
                    )
                    .is_ok()
                });
                Msg::Portrait(dir, key, ok)
            });
        }
    }
    pub(super) fn receive_portrait(&mut self, ctx: &Context, dir: PathBuf, key: u64, ok: bool) {
        let Some(p) = self
            .playing
            .as_mut()
            .filter(|p| p.player.preview_dir() == dir)
        else {
            return;
        };
        let c = &mut p.previews.credits;
        c.pending.remove(&key);
        if ok {
            c.ready.insert(key);
            if c.photos.contains_key(&key) {
                p.send_portrait(key);
            }
        }
        self.load_portraits(ctx);
    }
    fn request_credits(
        &mut self,
        ctx: &Context,
        a: &Anime,
        language: String,
        page: u32,
        player: bool,
    ) {
        let stamp = next_request_id();
        self.credits.request = stamp;
        self.credits.loading = true;
        self.credits.error.clear();
        self.credits.language = language.clone();
        self.credits.page = page;
        self.credits.reveal.clear();
        let (id, mal, root) = (
            a.id,
            if a.catalog_only { 0 } else { a.mal },
            self.root.clone(),
        );
        let g = player.then_some(self.generation);
        self.work(ctx, move || {
            let (media, themes) = thread::scope(|scope| {
                let theme = scope.spawn(|| api::themes(&root, mal).unwrap_or_default());
                (
                    api::credits(&root, id, &language, page),
                    theme.join().unwrap_or_default(),
                )
            });
            Msg::Credits(Reply::Credits(stamp, id, g, media, themes))
        });
    }
    fn request_roles(&mut self, ctx: &Context, id: u64, actor: u64, page: u32, player: bool) {
        let stamp = self.credits.start_detail(page);
        let root = self.root.clone();
        let g = player.then_some(self.generation);
        self.work(ctx, move || {
            Msg::Credits(Reply::Roles(
                stamp,
                id,
                g,
                actor,
                api::roles(&root, actor, page),
            ))
        });
    }
    fn request_works(&mut self, ctx: &Context, c: Creator, page: u32) {
        let stamp = self.credits.start_detail(page);
        let root = self.root.clone();
        self.credits.selected = Some(c.clone());
        self.credits.works = Default::default();
        self.work(ctx, move || {
            Msg::Credits(Reply::Works(
                stamp,
                c.id,
                api::works(&root, c.studio, c.id, page),
            ))
        });
    }
    pub(super) fn credit_action(&mut self, ctx: &Context, action: &str) -> bool {
        let Some(p) = &self.playing else { return false };
        let a = match &p.item {
            Item::Series(a, _) | Item::Edit(a, ..) => a.clone(),
            _ => return false,
        };
        if let Some(key) = action.strip_prefix("portrait:") {
            let Ok(key) = u64::from_str_radix(key, 16) else {
                return true;
            };
            let c = &p.previews.credits;
            if !c.photos.contains_key(&key) {
                return true;
            }
            if c.ready.contains(&key) {
                p.send_portrait(key);
            } else if !c.pending.contains(&key)
                && !c.queue.contains(&key)
                && let Some(p) = self.playing.as_mut()
            {
                p.previews.credits.queue.push_back(key);
                self.load_portraits(ctx);
            }
        } else if let Some(index) = action.strip_prefix("song:") {
            if let Some(url) = index
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| p.previews.credits.songs.get(i))
                .and_then(api::music_search)
            {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        } else if let Some(name) = action.strip_prefix("artist:") {
            if let Some(site) = api::artist_site(name) {
                ctx.open_url(egui::OpenUrl::new_tab(site));
            }
        } else if let Some(arg) = action.strip_prefix("credits:") {
            let (lang, page) = arg.split_once(':').unwrap_or((arg, "1"));
            if a.adult {
                self.credits.request = next_request_id();
                self.credits.loading = false;
                let _ = p.player.control(json!([
                    "script-message",
                    "nen-credits",
                    json!({"language":lang,"message":"No credits for this track"}).to_string()
                ]));
            } else {
                self.request_credits(
                    ctx,
                    &a,
                    lang.to_string(),
                    page.parse::<u32>().unwrap_or(1).clamp(1, 200),
                    true,
                );
            }
        } else if let Some(roles) = action.strip_prefix("roles:") {
            let (actor, page) = roles.split_once(':').unwrap_or((roles, "1"));
            if !self.lib.private
                && !p.private
                && let Ok(actor) = actor.parse::<u64>()
                && actor > 0
            {
                self.request_roles(
                    ctx,
                    a.id,
                    actor,
                    page.parse::<u32>().unwrap_or(1).clamp(1, 200),
                    true,
                );
            }
        } else {
            return false;
        }
        true
    }
    pub(super) fn receive_credits(&mut self, msg: Reply) {
        // Opening a followed person's profile must not cancel an in-flight cast request.
        match &msg {
            Reply::Works(stamp, ..) | Reply::Roles(stamp, ..) => {
                if *stamp != self.credits.detail_request {
                    return;
                }
                self.credits.detail_loading = false;
            }
            Reply::Credits(stamp, ..) | Reply::Advisory(stamp, ..) => {
                if *stamp != self.credits.request {
                    return;
                }
                self.credits.loading = false;
            }
        }
        match msg {
            Reply::Advisory(_, id, media) => {
                if self.dialog != Some(Dialog::Panel(Panel::Advisory))
                    || self.selected.as_ref().is_none_or(|a| a.id != id)
                {
                    return;
                }
                if let Ok(media) = media
                    && media["id"] == id
                    && media["tags"].is_array()
                {
                    self.credits.media = Arc::new(media);
                    if !self
                        .lib
                        .interests
                        .warnings
                        .iter()
                        .any(|c| !notes(&self.credits.media, c).is_empty())
                    {
                        self.continue_advisory(&self.repaint.clone());
                    }
                } else {
                    self.credits.error = "Content notes are unavailable.".into();
                }
            }
            Reply::Credits(_, id, g, media, themes) => {
                if media.is_err() {
                    self.credits.error = "Cast data is unavailable.".into()
                }
                let media = media.unwrap_or_default();
                if let Some(g) = g {
                    let Some(p) = self
                        .playing
                        .as_mut()
                        .filter(|p| self.generation == g && p.item.series_id() == Some(id))
                    else {
                        return;
                    };
                    let ep = match p.item {
                        Item::Series(_, n) => Some(n),
                        _ => None,
                    };
                    let mut cast = match &p.item {
                        Item::Edit(_, edit, _) => api::cast_for_edit(&media, &edit.episodes),
                        _ => api::cast(&media, ep),
                    };
                    if !p.private {
                        attach_notes(&self.lib, &p.item, &mut cast);
                    }
                    let music = ep.map(|n| api::songs(&themes, n)).unwrap_or_default();
                    p.previews.credits.set_page(&mut cast, music);
                    let mut data = json!({"cast":cast,"music":p.previews.credits.songs,"language":self.credits.language,"page":self.credits.page,"more":media["characters"]["pageInfo"]["hasNextPage"]==true});
                    if !self.credits.error.is_empty() {
                        data["message"] =
                            json!(if api::voice_language(&self.credits.language).is_some() {
                                "Cast data is unavailable"
                            } else {
                                "No credits for this track"
                            });
                    }
                    let _ = p.player.control(json!([
                        "script-message",
                        "nen-credits",
                        data.to_string()
                    ]));
                } else if self.selected.as_ref().is_some_and(|a| a.id == id) {
                    self.credits.set_media(media, &themes, self.ep);
                }
            }
            Reply::Roles(_, id, g, actor, rows) => {
                self.credits.detail_failed = rows.is_err();
                let rows = rows.unwrap_or_default();
                if let Some(g) = g {
                    let Some(p) = self
                        .playing
                        .as_ref()
                        .filter(|p| self.generation == g && p.item.series_id() == Some(id))
                    else {
                        return;
                    };
                    if self.lib.private || p.private {
                        return;
                    }
                    let past = past_roles(&self.lib, &rows, id, false)
                        .into_iter()
                        .map(|role| {
                            if role.hidden {
                                json!({"title":role.anime.title,"role":role.name})
                            } else {
                                json!(format!("{} · {}", role.name, role.anime.title))
                            }
                        })
                        .collect::<Vec<_>>();
                    let data = json!({"rows":past,"page":self.credits.detail_page,"more":rows["pageInfo"]["hasNextPage"]==true,"error":self.credits.detail_failed});
                    let _ = p.player.control(json!([
                        "script-message",
                        "nen-roles",
                        actor.to_string(),
                        data.to_string()
                    ]));
                } else {
                    self.credits.roles = Arc::new(rows)
                }
            }
            Reply::Works(_, id, works)
                if self.credits.selected.as_ref().is_some_and(|c| c.id == id) =>
            {
                self.credits.detail_failed = works.is_err();
                self.credits.works = Arc::new(works.unwrap_or_default());
            }
            _ => {}
        }
    }
    pub(super) fn show_credits(&mut self, ctx: &Context, a: &Anime) {
        self.credits.tab = 0;
        self.credits.extras.reset_episode();
        self.credits.reveal.clear();
        self.credits.selected = None;
        self.credits.detail_request = 0;
        self.credits.detail_loading = false;
        self.credits.detail_failed = false;
        self.credits.revealed_roles.clear();
        self.credits.filter.clear();
        self.credits.cast = Default::default();
        self.credits.people = Default::default();
        self.credits.media = Default::default();
        self.credits.themes = Default::default();
        self.open_dialog(Dialog::Panel(Panel::Credits));
        let pref = self.lib.audio_for(a.id);
        self.request_credits(
            ctx,
            a,
            if api::voice_language(pref).is_some() {
                pref
            } else {
                "Japanese"
            }
            .to_owned(),
            1,
            false,
        );
    }

    pub(super) fn content_preferences(&mut self, ui: &mut Ui) {
        ui.label(egui::RichText::new("Content notes before playback").font(chrome::bold(15.)))
            .on_hover_text("Show matching AniList tags once per title in this session.");
        ui.add_space(4.);
        let cols = (ui.available_width() / 158.).floor().clamp(1., 3.) as usize;
        for row in CATEGORIES.chunks(cols) {
            ui.columns(cols, |columns| {
                for (column, &key) in columns.iter_mut().zip(row) {
                    let mut yes = self.lib.interests.warnings.contains(key);
                    if dialogs::switch(column, key, &mut yes) {
                        if yes {
                            self.lib.interests.warnings.insert(key.into());
                        } else {
                            self.lib.interests.warnings.remove(key);
                        }
                        self.credits.checked.clear();
                        self.dirty = true;
                    }
                }
            });
        }
    }
    pub(super) fn check_advisory(&mut self, ctx: &Context, edit: Option<&'static Edit>) -> bool {
        if self.lib.interests.warnings.is_empty() || self.playing.is_some() {
            return false;
        }
        let Some(a) = self
            .selected
            .clone()
            .filter(|a| a.id > 0 && !self.credits.checked.contains(&a.id))
        else {
            return false;
        };
        self.credits.pending = edit;
        self.credits.note_details = false;
        self.credits.error.clear();
        self.open_dialog(Dialog::Panel(Panel::Advisory));
        let (id, root, request) = (a.id, self.root.clone(), next_request_id());
        self.credits.request = request;
        if self.credits.media["id"] == id && self.credits.media["tags"].is_array() {
            self.credits.loading = false;
            if !self
                .lib
                .interests
                .warnings
                .iter()
                .any(|c| !notes(&self.credits.media, c).is_empty())
            {
                self.credits.checked.insert(id);
                self.credits.pending = None;
                self.dialog = None;
                return false;
            }
        } else {
            self.credits.media = Default::default();
            self.credits.loading = true;
            self.work(ctx, move || {
                Msg::Credits(Reply::Advisory(request, id, api::content_notes(&root, id)))
            });
        }
        true
    }
    fn continue_advisory(&mut self, ctx: &Context) {
        let Some(a) = &self.selected else { return };
        self.credits.checked.insert(a.id);
        self.dialog = None;
        if let Some(edit) = self.credits.pending.take() {
            self.open_edit(ctx, edit)
        } else if self.together.connected() {
            self.session_media(ctx, Ok(a.as_ref().clone()));
        } else {
            self.open_episode(ctx)
        }
    }
    pub(super) fn advisory_panel(&mut self, ui: &mut Ui) -> bool {
        let Some(a) = self.selected.clone() else {
            return true;
        };
        let mut categories = Vec::new();
        let mut details = Vec::new();
        for key in CATEGORIES {
            if self.lib.interests.warnings.contains(key) {
                let tags = notes(&self.credits.media, key);
                if !tags.is_empty() {
                    categories.push(key);
                    details.extend(tags);
                }
            }
        }
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(48., 72.), egui::Sense::hover());
            self.poster(ui, &a, r, 1.);
            ui.add_space(4.);
            ui.vertical(|ui| {
                heading(ui, &a.title);
                if self.credits.loading {
                    caption(
                        ui,
                        format!(
                            "{} Checking content notes",
                            dialogs::loading_marker(ui.ctx())
                        ),
                    );
                } else if !self.credits.error.is_empty() {
                    caption(ui, "Content notes unavailable.");
                } else if !categories.is_empty() {
                    ui.label(categories.join(" · "));
                    if chrome::disclosure(
                        ui,
                        "Show details",
                        "Hide details",
                        self.credits.note_details,
                    ) {
                        self.credits.note_details = !self.credits.note_details;
                    }
                    if self.credits.note_details {
                        caption(ui, details.join(", "));
                    }
                }
            });
        });
        ui.add_space(8.);
        ui.separator();
        ui.add_space(3.);
        ui.horizontal(|ui| {
            if panels::action(ui, "Player", "Continue", true).clicked() {
                self.continue_advisory(ui.ctx());
            }
            ui.button("Cancel").clicked()
        })
        .inner
    }
}

impl Interests {
    pub(super) fn follows(&self) -> Vec<(String, (bool, u64, String))> {
        self.creators
            .iter()
            .map(|(key, c)| (key.clone(), (c.studio, c.id, c.name.clone())))
            .collect()
    }
    pub(super) fn unfollow(&mut self, key: &str) {
        self.creators.remove(key);
    }
}
