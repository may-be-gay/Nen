//! Local playback requests are profile data. They never go to a room or to AniList.
use super::*;
use crate::library::{self, FileStamp};
use egui::{Align2, FontId, RichText, Sense, pos2, vec2};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[path = "recommend.rs"]
pub(super) mod recommend;
#[path = "personal_view.rs"]
mod view;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
enum Key {
    Episode(u64, u32),
    Edit(u64, String),
    Local(PathBuf, FileStamp),
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Video {
    key: Key,
    // A queue can contain titles that have never been played or added to a list.
    // Do not copy relations, descriptions or unneeded source data for each row.
    title: String,
    #[serde(default)]
    adult: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    cover: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    format: String,
    #[serde(default)]
    episodes: u32,
    #[serde(default)]
    total_known: bool,
    #[serde(default)]
    original: bool,
    #[serde(default)]
    catalog_only: bool,
    #[serde(default)]
    mal: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Moment {
    video: Video,
    millis: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    text: String,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) active: bool,
    moment: Option<Moment>,
    replay: Option<Key>,
    queued: Option<Key>,
    editing: Option<(usize, String)>,
    queue_page: Option<usize>,
    revision: u64,
}

impl State {
    pub(super) fn replaying(&self, p: &Playing) -> bool {
        p.temporary_replay
            || self
                .replay
                .as_ref()
                .is_some_and(|key| key.matches(&p.item, p.local_stamp))
    }
    pub(super) fn replaying_episode(&self, id: u64, n: u32) -> bool {
        self.replay == Some(Key::Episode(id, n))
    }
    pub(super) fn replaying_edit(&self, id: u64, edit: &Edit) -> bool {
        matches!(&self.replay, Some(Key::Edit(series, key)) if id == *series && *key == edit.id)
    }
    pub(super) fn close_queue(&mut self) {
        self.queue_page = None;
    }
    pub(super) fn clear_pending(&mut self) {
        self.active = false;
        self.moment = None;
        self.replay = None;
        self.queued = None;
        self.queue_page = None;
    }
}

impl Key {
    fn matches(&self, item: &Item, stamp: Option<FileStamp>) -> bool {
        match (self, item) {
            (Self::Episode(id, n), Item::Series(a, number)) => a.id == *id && n == number,
            (Self::Edit(id, key), Item::Edit(a, edit, _)) => a.id == *id && *key == edit.id,
            (Self::Local(path, old), Item::Local(current)) => {
                path == current && Some(*old) == stamp
            }
            _ => false,
        }
    }
}

impl Moment {
    pub(super) fn portable(&self) -> bool {
        self.video.portable()
    }
    pub(super) fn for_sync(&self) -> Self {
        Self {
            video: self.video.for_sync(),
            ..self.clone()
        }
    }
}
impl Video {
    pub(super) fn portable(&self) -> bool {
        self.id().is_some_and(|id| id != 0)
    }
    pub(super) fn for_sync(&self) -> Self {
        Self {
            cover: super::profile_sync::cover(&self.cover),
            mal: 0,
            catalog_only: true,
            ..self.clone()
        }
    }

    fn from_anime(a: &Anime, key: Key) -> Self {
        Self {
            key,
            title: a.title.clone(),
            adult: a.adult,
            cover: a.cover.clone(),
            format: a.format.clone(),
            episodes: a.episodes,
            total_known: a.total_known || a.airing_status == "FINISHED",
            original: a.original,
            catalog_only: a.catalog_only,
            mal: a.mal,
        }
    }

    pub(super) fn episode(a: &Anime, n: u32) -> Self {
        Self::from_anime(a, Key::Episode(a.id, n))
    }

    pub(super) fn edited(a: &Anime, edit: &Edit) -> Self {
        Self::from_anime(a, Key::Edit(a.id, edit.id.clone()))
    }

    fn current(p: &Playing) -> Option<Self> {
        Some(match &p.item {
            Item::Series(a, n) => Self::episode(a, *n),
            Item::Edit(a, edit, _) => Self::edited(a, edit),
            Item::Local(path) => Self::from_anime(
                &Anime {
                    title: path.file_stem()?.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                Key::Local(path.clone(), p.local_stamp?),
            ),
        })
    }

    fn id(&self) -> Option<u64> {
        match self.key {
            Key::Episode(id, _) | Key::Edit(id, _) => Some(id),
            Key::Local(..) => None,
        }
    }

    fn anime(&self, app: &App) -> Anime {
        let id = self.id().unwrap_or(0);
        if let Some(e) = app
            .lib
            .entries
            .get(&id)
            .filter(|e| !e.anime.title.is_empty())
        {
            return e.anime.clone();
        }
        if let Some(a) = app.smart_title(id, matches!(self.key, Key::Edit(..))) {
            return a.clone();
        }
        Anime {
            id,
            title: self.title.clone(),
            adult: self.adult,
            cover: self.cover.clone(),
            format: self.format.clone(),
            episodes: self.episodes,
            total_known: self.total_known,
            original: self.original,
            catalog_only: self.catalog_only,
            mal: self.mal,
            ..Default::default()
        }
    }

    fn visible(&self, lib: &Library) -> bool {
        lib.show_adult
            || !self.adult
                && !self
                    .id()
                    .and_then(|id| lib.entries.get(&id))
                    .is_some_and(|e| e.anime.adult)
    }

    fn label(&self, app: &App) -> String {
        match &self.key {
            Key::Episode(_, _) if self.format == "MOVIE" => "Film".into(),
            Key::Episode(id, n) => {
                if app.lib.episode_names
                    && let Some(title) = app.episode_title(*id, *n)
                {
                    return format!("Episode {n} · {title}");
                }
                format!("Episode {n}")
            }
            Key::Edit(id, key) => {
                let Some(edit) = edits::lookup(*id, key) else {
                    return "Edit unavailable".into();
                };
                let name = edits::name(*id).unwrap_or("Edit");
                if app.hide_edit(*id, Some(edit)) {
                    let number = edit.index(*id).unwrap_or(0) + 1;
                    format!("{name} · Episode {number}{}", edit.cut_suffix())
                } else {
                    format!("{name} · {}", edit.label(app.lib.episode_names))
                }
            }
            Key::Local(..) => "Local video".into(),
        }
    }
}

fn insert(queue: &mut Vec<Video>, video: Video, front: bool) -> bool {
    if let Some(index) = queue.iter().position(|v| v.key == video.key) {
        if !front || index == 0 {
            return false;
        }
        queue.remove(index);
    }
    if front {
        queue.insert(0, video)
    } else {
        queue.push(video)
    }
    true
}

#[derive(Clone, Copy)]
pub(super) enum QueueAction {
    First,
    Last,
    Remove,
}

impl App {
    pub(super) fn queue_options<T: Copy>(
        &self,
        menu: &mut Menu<T>,
        video: &Video,
        action: fn(QueueAction) -> T,
    ) {
        if !self.can_use_queue() || !video.visible(&self.lib) || video.id().is_none() {
            return;
        }
        let visible = self.visible_queue();
        let index = visible
            .iter()
            .position(|&i| self.lib.solo_queue[i].key == video.key);
        if visible.is_empty() {
            menu.add(action(QueueAction::Last), "Queue", "Add to queue");
        } else if let Some(index) = index {
            let mut items = Menu::new();
            if index != 0 {
                items.add(action(QueueAction::First), "Queue up", "Move to front");
            }
            items.add(
                action(QueueAction::Remove),
                "Queue remove",
                "Remove from queue",
            );
            menu.panel("Lists", "In queue", items);
        } else {
            let mut items = Menu::new();
            items.add(action(QueueAction::Last), "Queue down", "Add to end");
            items.add(action(QueueAction::First), "Queue up", "Add to front");
            menu.panel("Queue", "Add to queue", items);
        }
    }

    pub(super) fn queue_from_menu(&mut self, ctx: &Context, video: Video, action: QueueAction) {
        match action {
            QueueAction::First => self.queue_video(video, true),
            QueueAction::Last => self.queue_video(video, false),
            QueueAction::Remove => {
                // Resolve the video again. The queue can change while a menu is open.
                if self.can_use_queue()
                    && let Some(row) = self
                        .visible_queue()
                        .iter()
                        .position(|&i| self.lib.solo_queue[i].key == video.key)
                {
                    self.edit_queue(ctx, "remove", row);
                    self.player_notice("Removed from queue");
                }
            }
        }
    }

    fn visible_queue(&self) -> Vec<usize> {
        self.lib
            .solo_queue
            .iter()
            .enumerate()
            .filter_map(|(index, v)| (v.visible(&self.lib) && v.id().is_some()).then_some(index))
            .collect()
    }

    fn edit_queue(&mut self, ctx: &Context, action: &str, row: usize) {
        if !self.can_use_queue() {
            return;
        }
        let visible = self.visible_queue();
        let Some(&index) = visible.get(row) else {
            return;
        };
        match action {
            "play" => {
                self.sleep.advance();
                self.play_queued(ctx, index);
                return;
            }
            "up" if row > 0 => self.lib.solo_queue.swap(index, visible[row - 1]),
            "down" if row + 1 < visible.len() => self.lib.solo_queue.swap(index, visible[row + 1]),
            "remove" => {
                self.lib.solo_queue.remove(index);
            }
            _ => return,
        }
        self.queue_changed();
        if self.first_queued().is_none() {
            self.prepare_next(ctx);
        }
    }

    pub(super) fn queue_action(&mut self, ctx: &Context, action: &str) {
        if !self.can_use_queue() || self.playing.is_none() {
            return;
        }
        if let Some(page) = action
            .strip_prefix("page:")
            .and_then(|s| s.parse::<usize>().ok())
        {
            self.queue_panel(page);
            return;
        }
        if let Some(n) = action
            .strip_prefix("add:")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n > 0)
        {
            let Some(p) = self.playing.as_ref() else {
                return;
            };
            let Some(start) = p.episode_panel_start else {
                return;
            };
            let video = match &p.item {
                Item::Series(a, now_playing)
                    if *now_playing != n && n <= a.row_count() && !a.upcoming(n, now()) =>
                {
                    Video::episode(a, n)
                }
                Item::Edit(a, current, _) => {
                    let Some(edit) = edits::catalog(a.id)
                        .get(n as usize - 1)
                        .filter(|edit| edit.id != current.episode_id())
                    else {
                        return;
                    };
                    Video::edited(a, self.pace_cuts().pick(edit))
                }
                _ => return,
            };
            self.queue_video(video, false);
            self.episode_panel(ctx, start);
            return;
        }
        let Some(page) = self.personal.queue_page else {
            return;
        };
        let mut parts = action.split(':');
        let (Some(cmd), Some(rev), Some(row)) = (
            parts.next(),
            parts.next().and_then(|s| s.parse::<u64>().ok()),
            parts.next().and_then(|s| s.parse::<usize>().ok()),
        ) else {
            return;
        };
        if rev == self.personal.revision && row >= page && row < page.saturating_add(12) {
            self.edit_queue(ctx, cmd, row);
            if cmd == "play" {
                return;
            }
        }
        self.queue_panel(page);
    }

    pub(super) fn queue_panel(&mut self, page: usize) {
        let Some(p) = self.playing.as_mut() else {
            return;
        };
        // Keep the host wheel handler enabled, but ignore asynchronous title
        // updates for the episode view while the queue tab is in front.
        p.episode_panel_start = Some(0);
        let visible = self.visible_queue();
        let page = page.min(visible.len().saturating_sub(1));
        self.personal.queue_page = Some(page);
        let rows = visible
            .iter()
            .skip(page)
            .take(12)
            .map(|&index| {
                let v = &self.lib.solo_queue[index];
                json!([v.title, v.label(self)])
            })
            .collect::<Vec<_>>();
        if let Some(p) = &self.playing {
            let data = json!({"queue":true,"add":p.item.series_id().is_some(),"start":page+1,
                "total":visible.len(),"rows":rows,"revision":self.personal.revision});
            let _ = p
                .player
                .control(json!(["script-message", "nen-episodes", data.to_string()]));
        }
    }

    pub(super) fn queued_episode(&self, item: &Item, n: u32) -> bool {
        self.lib.solo_queue.iter().any(|v| match (item, &v.key) {
            (Item::Series(a, _), Key::Episode(id, ep)) => a.id == *id && n == *ep,
            (Item::Edit(a, ..), Key::Edit(id, key)) => {
                a.id == *id
                    && edits::catalog(*id)
                        .get(n.saturating_sub(1) as usize)
                        .is_some_and(|e| self.pace_cuts().pick(e).id == *key)
            }
            _ => false,
        })
    }
    pub(super) fn can_use_queue(&self) -> bool {
        !self.lib.private
            && !self.together.connected()
            && !self.playing.as_ref().is_some_and(|p| p.private)
    }

    pub(super) fn first_queued(&self) -> Option<usize> {
        if !self.can_use_queue() {
            return None;
        }
        self.lib.solo_queue.iter().position(|v| {
            v.id().is_some()
                && v.visible(&self.lib)
                && !self
                    .playing
                    .as_ref()
                    .is_some_and(|p| v.key.matches(&p.item, p.local_stamp))
        })
    }

    pub(super) fn queue_video(&mut self, video: Video, front: bool) {
        if !self.can_use_queue() || !video.visible(&self.lib) || video.id().is_none() {
            return;
        }
        if !insert(&mut self.lib.solo_queue, video, front) {
            self.player_notice("Already in the queue");
            return;
        }
        self.queue_changed();
        self.player_notice(if front {
            "First in queue"
        } else {
            "Added to queue"
        });
    }

    fn queue_changed(&mut self) {
        self.dirty = true;
        self.personal.revision = self.personal.revision.wrapping_add(1);
        self.preparation = Default::default();
        self.send_play_plan();
    }

    pub(super) fn play_queued(&mut self, ctx: &Context, index: usize) {
        if !self.can_use_queue() {
            return;
        }
        if let Some(v) = self
            .lib
            .solo_queue
            .get(index)
            .cloned()
            .filter(|v| v.id().is_some())
        {
            self.open_personal(ctx, v, None);
        }
    }

    fn open_personal(&mut self, ctx: &Context, v: Video, moment: Option<Moment>) {
        if !self.can_use_queue() || !v.visible(&self.lib) {
            self.notice = "Leave Watch together to play this video.".into();
            return;
        }
        let edit = match &v.key {
            Key::Edit(id, key) => edits::lookup(*id, key),
            _ => None,
        };
        let a = v.anime(self);
        let unavailable = match &v.key {
            Key::Episode(id, n) => {
                *id == 0
                    || *n == 0
                    || a.upcoming(*n, now())
                    || (a.total_known && a.episodes > 0 && *n > a.episodes)
            }
            Key::Edit(..) => edit.is_none(),
            Key::Local(path, stamp) => {
                moment.is_none()
                    || !library::is_video(path)
                    || !path.is_absolute()
                    || !fs::symlink_metadata(path)
                        .is_ok_and(|m| m.is_file() && !library::is_link(&m))
                    || FileStamp::read(path) != Some(*stamp)
            }
        };
        if unavailable {
            if self.playing.as_ref().is_some_and(|p| p.end) {
                self.stop();
                self.torrent = None;
            }
            self.player_notice("This video is no longer available.");
            return;
        }
        if self.playing.is_some() {
            self.stop_for_next();
        }
        self.personal.queue_page = None;
        self.personal.active = moment.is_none();
        self.personal.queued = moment.is_none().then(|| v.key.clone());
        self.personal.replay = moment.as_ref().map(|m| m.video.key.clone());
        self.personal.moment = moment;
        match v.key {
            Key::Episode(_, n) => self.start_from_shelf(ctx, a, n),
            Key::Edit(..) => {
                self.select(a);
                self.from_shelf = true;
                self.start_edit(ctx, edit.unwrap());
            }
            Key::Local(path, _) => self.play(Item::Local(path.clone()), path.as_os_str()),
        }
    }

    pub(super) fn confirm_personal_video(&mut self) {
        if self.personal.queued.is_none()
            && self.personal.moment.is_none()
            && self.personal.replay.is_none()
        {
            return;
        }
        let Some(p) = self.playing.as_ref() else {
            return;
        };
        if p.duration <= 0. || self.source_switch.is_some() {
            return;
        }
        if !self.personal.replaying(p) {
            self.personal.replay = None;
        }
        if let Some(key) = self.personal.queued.take()
            && key.matches(&p.item, p.local_stamp)
            && self.can_use_queue()
        {
            self.lib.solo_queue.retain(|v| v.key != key);
            self.queue_changed();
        }
        if let Some(m) = self.personal.moment.take()
            && let Some(end) = m.end_ms
            && let Some(p) = &self.playing
            && self.personal.replaying(p)
            && m.video.key.matches(&p.item, p.local_stamp)
            && end > m.millis
            && end as f64 <= p.duration * 1000. + 10.
        {
            let _ = p.player.control(json!([
                "script-message",
                "nen-loop",
                m.millis.to_string(),
                end.to_string()
            ]));
        }
    }

    pub(super) fn moment_start(&self, item: &Item, stamp: Option<FileStamp>) -> Option<f64> {
        let moment = self.personal.moment.as_ref()?;
        (self.can_use_queue() && moment.video.key.matches(item, stamp))
            .then_some(moment.millis as f64 / 1000.)
    }

    pub(super) fn save_loop(&mut self, data: &str) {
        let Some((a, b)) = data.split_once(':') else {
            return;
        };
        let (Ok(start), Ok(end)) = (a.parse::<f64>(), b.parse::<f64>()) else {
            return;
        };
        if start >= 0.
            && end - start >= 1.
            && self
                .playing
                .as_ref()
                .is_some_and(|p| end <= p.duration + 0.01)
            && !self.together.connected()
        {
            self.store_moment(Some((start, end)));
        }
    }

    pub(super) fn save_moment(&mut self) {
        self.store_moment(None)
    }
    fn store_moment(&mut self, range: Option<(f64, f64)>) {
        let Some(p) = self.playing.as_ref() else {
            return;
        };
        if p.private || self.lib.private || !p.video_ready || self.source_switch.is_some() {
            return;
        }
        let Some(video) = Video::current(p) else {
            self.player_notice("Video unavailable");
            return;
        };
        let millis = (range.map_or(p.position, |r| r.0).max(0.) * 1000.).round() as u64;
        let end_ms = range.map(|r| (r.1 * 1000.).round() as u64);
        if self.lib.moments.iter().any(|m| {
            m.video.key == video.key && m.millis.abs_diff(millis) < 500 && m.end_ms == end_ms
        }) {
            self.player_notice("Moment already saved");
            return;
        }
        self.lib.moments.push(Moment {
            video,
            millis,
            end_ms,
            text: String::new(),
        });
        self.dirty = true;
        self.player_notice(&format!("Saved {} to Notes", stamp(millis as f64 / 1000.)));
    }
}

impl App {
    pub(super) fn replay_episode(&mut self, ctx: &Context, a: &Anime, n: u32, millis: u64) {
        let video = Video::episode(a, n);
        self.open_personal(
            ctx,
            video.clone(),
            Some(Moment {
                video,
                millis,
                end_ms: None,
                text: String::new(),
            }),
        );
    }
}
