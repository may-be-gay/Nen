//! Smart downloads have a separate, local-only manifest per profile. The
//! library, imported lists and folder contents never confer deletion rights.
use super::*;
use crate::library::{FileStamp, is_link};
use serde::{Deserialize, Serialize};
use std::fs::File;

#[path = "smart_settings.rs"]
mod controls;
#[path = "smart_files.rs"]
mod files;
pub(super) use controls::options;
pub(super) use files::{Stamp, partial};

pub(super) const LIMIT: &str = "Smart download limit reached. Change the limit in Storage.";
const CHANGED: &str = "The video moved or changed. Nen left the file in place.";
const METADATA: &str = "Could not update smart downloads. Check the Nen data folder.";
const FOLDER: &str = "Nen Smart Downloads";
const GB: u64 = 1_000_000_000;
pub(super) const LIMITS: [(u32, &str); 5] = [
    (1, "1 GB"),
    (2, "2 GB"),
    (5, "5 GB"),
    (10, "10 GB"),
    (20, "20 GB"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Id(u64, bool);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Episode {
    Tv(u32),
    Edit(String),
}

impl Episode {
    fn key(&self, id: u64) -> (u64, u32, String) {
        match self {
            Self::Tv(n) => (id, *n, String::new()),
            Self::Edit(key) => (id, 0, key.clone()),
        }
    }
    fn from_item(item: &Item) -> Option<(Id, Self)> {
        match item {
            Item::Series(a, n) => Some((Id(a.id, false), Self::Tv(*n))),
            Item::Edit(a, e, _) => Some((Id(a.id, true), Self::Edit(e.id.clone()))),
            Item::Local(_) => None,
        }
    }

    fn watched(&self, lib: &Library, id: u64) -> bool {
        let Some(entry) = lib.entries.get(&id) else {
            return false;
        };
        match self {
            Self::Tv(n) => entry.is_watched(*n),
            Self::Edit(key) => edits::lookup(id, key).is_some_and(|e| entry.edits.finished(e)),
        }
    }
}

pub(super) struct Target {
    id: Id,
    episode: Episode,
    remaining: u64,
    pub(super) stamp: Option<Stamp>,
}

impl Transfer {
    pub(super) fn download_limit(&self) -> u64 {
        self.smart.as_ref().map_or(u64::MAX, |s| s.remaining)
    }
    fn belongs_to(&self, id: Id) -> bool {
        self.smart.as_ref().is_some_and(|s| s.id == id)
    }

    pub(super) fn validate_smart(&self, dir: &Path) -> io::Result<()> {
        if let Some(target) = &self.smart {
            if target.remaining == 0 || self.expected > target.remaining {
                return Err(io::Error::other(LIMIT));
            }
            if !plain_dir(dir) || !dir.parent().is_some_and(plain_dir) {
                return Err(io::Error::other(MISSING_FOLDER));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    episode: Episode,
    source: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    name: String,
    stamp: Stamp,
}

#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    anime: Anime,
    edited: bool,
    count: u8,
    dir: PathBuf,
    saved: Vec<Saved>,
    // These are explicit playback events, never progress inferred from a sync.
    finished: Vec<Episode>,
}

fn plain_dir(dir: &Path) -> bool {
    dir.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !is_link(&m))
}

impl Plan {
    fn id(&self) -> Id {
        Id(self.anime.id, self.edited)
    }

    fn title(&self) -> &str {
        if self.edited {
            edits::name(self.anime.id).unwrap_or(&self.anime.title)
        } else {
            &self.anime.title
        }
    }

    fn valid_dir(&self, root: &Path) -> bool {
        let Some(parent) = self.dir.parent() else {
            return false;
        };
        parent.file_name().is_some_and(|n| n == FOLDER)
            && self.dir.file_name().is_some_and(|n| {
                n.to_string_lossy()
                    .starts_with(&format!("{}-", self.anime.id))
            })
            && plain_dir(parent)
            && plain_dir(&self.dir)
            && safe_folder(&self.dir, root)
    }

    fn video(&self, s: &Saved, root: &Path) -> Option<PathBuf> {
        let name = Path::new(&s.name);
        (self.valid_dir(root)
            && name.file_name() == Some(name.as_os_str())
            && is_video(name)
            && !s.name.contains(':'))
        .then(|| self.dir.join(name))
    }

    fn ready(&self, episode: &Episode, root: &Path) -> Option<(PathBuf, usize)> {
        let s = self.saved.iter().find(|s| &s.episode == episode)?;
        let path = self.video(s, root)?;
        s.stamp.check(&path, false).ok()?;
        Some((path, s.source))
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Manifest {
    limit_gb: u32,
    plans: Vec<Plan>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            limit_gb: 5,
            plans: Vec::new(),
        }
    }
}

impl Manifest {
    fn read(path: &Path) -> io::Result<Self> {
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(m) if m.is_file() && !is_link(&m) && m.len() <= 16 * 1024 * 1024 => {}
            _ => return Err(io::Error::other(METADATA)),
        }
        let data: Self = serde_json::from_reader(io::BufReader::new(File::open(path)?))?;
        if !LIMITS.iter().any(|(n, _)| *n == data.limit_gb)
            || data
                .plans
                .iter()
                .any(|p| !(1..=3).contains(&p.count) || p.saved.len() > 3 || p.anime.id == 0)
        {
            return Err(io::Error::other(METADATA));
        }
        Ok(data)
    }

    fn save(&self, root: &Path, profile: u32) -> io::Result<()> {
        let mut tmp = NamedTempFile::new_in(root)?;
        serde_json::to_writer(tmp.as_file_mut(), self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join(format!("smart-{profile}.json")))?;
        Ok(())
    }

    fn used(&self) -> u64 {
        self.plans
            .iter()
            .flat_map(|p| &p.saved)
            .fold(0u64, |n, s| n.saturating_add(s.stamp.size))
    }

    fn get(&self, id: Id) -> Option<&Plan> {
        self.plans.iter().find(|p| p.id() == id)
    }
    fn get_mut(&mut self, id: Id) -> Option<&mut Plan> {
        self.plans.iter_mut().find(|p| p.id() == id)
    }
}

#[derive(Default)]
pub(super) struct State {
    profile: Option<u32>,
    manifest: Manifest,
    failed: bool,
    pending: Vec<Id>,
    issue: String,
}

impl App {
    pub(super) fn load_smart(&mut self) {
        let profile = self.profiles.active;
        if self.downloads.smart.profile == Some(profile) {
            return;
        }
        let mut state = State {
            profile: Some(profile),
            ..Default::default()
        };
        match Manifest::read(&self.root.join(format!("smart-{profile}.json"))) {
            Ok(manifest) => {
                state.pending = manifest.plans.iter().map(Plan::id).collect();
                state.manifest = manifest;
            }
            Err(_) => {
                state.failed = true;
                state.issue = "Could not read smart downloads. Nen left the files in place.".into();
            }
        }
        self.downloads.smart = state;
    }

    fn save_smart(&mut self, data: Manifest) -> bool {
        let state = &mut self.downloads.smart;
        if state.failed
            || state.profile != Some(self.profiles.active)
            || data.save(&self.root, self.profiles.active).is_err()
        {
            state.issue = METADATA.into();
            self.notice = METADATA.into();
            return false;
        }
        let freed = data.used() < state.manifest.used() || data.limit_gb > state.manifest.limit_gb;
        state.manifest = data;
        self.downloads.check.invalidate();
        if freed {
            for t in &mut self.downloads.queue {
                if t.smart.is_some() && matches!(&t.phase, Phase::Failed(e) if e == LIMIT) {
                    t.phase = Phase::Queued;
                }
            }
            self.repaint.request_repaint();
        }
        true
    }

    pub(super) fn smart_options(&self, series: u64, edited: bool) -> (Option<u8>, u32) {
        let data = &self.downloads.smart.manifest;
        (data.get(Id(series, edited)).map(|p| p.count), data.limit_gb)
    }

    fn reserved_smart(&self) -> u64 {
        // A paused or failed writer may still own a partial file. Reserve
        // its entire final size so resuming it cannot exceed the limit.
        self.transfer
            .iter()
            .chain(&self.downloads.queue)
            .filter(|t| {
                t.smart.is_some() && (t.output.is_some() || matches!(t.phase, Phase::Saving(_)))
            })
            .fold(self.downloads.smart.manifest.used(), |n, t| {
                n.saturating_add(t.expected)
            })
    }

    pub(super) fn set_smart_allowance(&mut self) {
        if !self.transfer.as_ref().is_some_and(|t| t.smart.is_some()) {
            return;
        }
        let data = &self.downloads.smart.manifest;
        let other = self
            .downloads
            .queue
            .iter()
            .filter(|t| t.smart.is_some() && t.output.is_some())
            .fold(data.used(), |n, t| n.saturating_add(t.expected));
        let target = self.transfer.as_mut().unwrap().smart.as_mut().unwrap();
        target.remaining = (GB * u64::from(data.limit_gb)).saturating_sub(other);
    }

    pub(super) fn set_smart_limit(&mut self, gb: u32) -> bool {
        if !LIMITS.iter().any(|(value, _)| gb == *value) {
            return false;
        }
        let mut data = self.downloads.smart.manifest.clone();
        if gb == data.limit_gb {
            return true;
        }
        if gb < data.limit_gb && self.transfer.as_ref().is_some_and(|t| t.smart.is_some()) {
            self.notice = "Pause the smart download before lowering the limit.".into();
            return false;
        }
        if GB * u64::from(gb) < self.reserved_smart() {
            self.notice = "This limit is below the space already in use.".into();
            return false;
        }
        data.limit_gb = gb;
        self.save_smart(data)
    }

    pub(super) fn enable_smart(&mut self, a: &Anime, edited: bool, dir: &Path, count: u8, gb: u32) {
        self.load_smart();
        let id = Id(a.id, edited);
        if self.lib.private
            || a.id == 0
            || (a.adult && !self.lib.show_adult)
            || !(1..=3).contains(&count)
            || self.downloads.smart.failed
            || self.downloads.smart.manifest.get(id).is_some()
            || (edited && edits::catalog(a.id).is_empty())
            || (!edited && (batch::aired_count(a) == 0 || a.format == "MOVIE"))
        {
            return;
        }
        let parent = dir.join(FOLDER);
        if !safe_folder(dir, &self.root)
            || (!parent.exists() && fs::create_dir(&parent).is_err())
            || !plain_dir(&parent)
            || !safe_folder(&parent, &self.root)
        {
            self.notice = folder::INVALID.into();
            return;
        }
        // Only a new, private subdirectory may be enrolled. Never scan a
        // pre-existing folder and treat its contents as managed downloads.
        if !self.set_smart_limit(gb) {
            return;
        }
        let Ok(folder) = tempfile::Builder::new()
            .prefix(&format!("{}-{}-", a.id, if edited { "edit" } else { "tv" }))
            .tempdir_in(parent)
        else {
            self.notice = "Cannot create a smart download folder here.".into();
            return;
        };
        // Keep the directory before publishing its name. Never recursively
        // remove a folder that could already contain the viewer's own files.
        let dir = folder.keep();
        let mut data = self.downloads.smart.manifest.clone();
        data.plans.push(Plan {
            anime: a.clone(),
            edited,
            count,
            dir,
            saved: Vec::new(),
            finished: Vec::new(),
        });
        if self.save_smart(data) {
            self.notice = "Smart downloads are on. Manage them in Settings > Storage.".into();
            self.fill_smart(id);
        }
    }

    fn fill_smart(&mut self, id: Id) {
        let Some(plan) = self.downloads.smart.manifest.get(id) else {
            return;
        };
        if self.lib.private
            || self.downloads.smart.failed
            || (plan.anime.adult && !self.lib.show_adult)
        {
            return;
        }
        if !plan.valid_dir(&self.root) {
            self.downloads.smart.issue = MISSING_FOLDER.into();
            return;
        }
        let queued = self.transfer.iter().chain(&self.downloads.queue);
        let count = usize::from(plan.count);
        let slots = count
            .saturating_sub(plan.saved.len() + queued.clone().filter(|t| t.belongs_to(id)).count());
        if slots == 0 {
            return;
        }
        let a = &plan.anime;
        let entry = self.lib.entries.get(&id.0);
        let mut jobs = Vec::new();
        let mut add = |episode: Episode, mut job: Transfer| {
            if plan.saved.iter().any(|s| s.episode == episode)
                || queued.clone().any(|t| t.same_target(&job)
                    || matches!((t.edit, job.edit), (Some(a), Some(b)) if a.series == b.series && a.edit.id == b.edit.id))
                || job.already_saved()
            { return; }
            job.smart = Some(Target {
                id,
                episode,
                remaining: 0,
                stamp: None,
            });
            jobs.push(job);
        };
        if plan.edited {
            // Never cross an incomplete arc or a gap in the published edits.
            let cuts = &self.lib.player.one_pace;
            let mut next = entry
                .and_then(|e| e.resume_edit(cuts))
                .or_else(|| edits::catalog(id.0).first().map(|e| cuts.pick(e)));
            let mut remaining = count;
            while let Some(edit) = next {
                if remaining == 0 {
                    break;
                }
                next = edit.next(id.0).map(|e| cuts.pick(e));
                if entry.is_some_and(|e| e.edits.finished(edit)) {
                    continue;
                }
                let Some(file) = edition::source_order(id.0, edit, self.lib.audio_for(id.0))
                    .iter()
                    .find_map(|i| EditFile::new(id.0, edit, *i))
                else {
                    break;
                };
                add(
                    Episode::Edit(edit.id.clone()),
                    Transfer::edited(file, plan.dir.join(file.name()), false, None),
                );
                remaining -= 1;
            }
        } else {
            let first = entry.map_or(1, |e| e.progress.saturating_add(1));
            let series = Arc::new(a.clone());
            for n in (first..=batch::aired_count(a))
                .filter(|n| !entry.is_some_and(|e| e.is_watched(*n)) && !self.skip_as_filler(a, *n))
                .take(count)
            {
                let mut job = Transfer::queued(
                    plan.dir.join(clean_name(&a.title, n)),
                    Some((series.clone(), n)),
                    false,
                );
                job.allow_search = Some(true);
                add(Episode::Tv(n), job);
            }
        }
        jobs.truncate(slots);
        self.queue_downloads(jobs);
    }

    fn update_smart(&mut self, id: Id, count: Option<u8>) {
        let mut data = self.downloads.smart.manifest.clone();
        let Some(plan) = data.get_mut(id) else {
            return;
        };
        if !plan.valid_dir(&self.root) {
            self.downloads.smart.issue = MISSING_FOLDER.into();
            return;
        }
        self.downloads.smart.issue.clear();
        // A disconnected drive is different from a single missing file.
        // Never delete a changed file to make room for a replacement.
        let before = plan.saved.len();
        let mut saved = std::mem::take(&mut plan.saved);
        saved.retain(|s| {
            plan.video(s, &self.root)
                .is_none_or(|path| !matches!(path.try_exists(), Ok(false)))
        });
        plan.saved = saved;
        if let Some(n) = count {
            let jobs = self
                .transfer
                .iter()
                .chain(&self.downloads.queue)
                .filter(|t| t.belongs_to(id))
                .count();
            if !(1..=3).contains(&n) || usize::from(n) < plan.saved.len() + jobs {
                self.downloads.smart.issue =
                    "Keep saved videos or cancel extra downloads before lowering the count.".into();
                return;
            }
            plan.count = n;
        }
        if (count.is_some() || before != plan.saved.len()) && !self.save_smart(data) {
            return;
        }
        self.retire_smart(id);
        self.fill_smart(id);
    }

    pub(super) fn smart_saved(&mut self, mut transfer: Transfer) {
        let Some(target) = transfer.smart.take() else {
            return;
        };
        let key = target.episode.key(target.id.0);
        let mut data = self.downloads.smart.manifest.clone();
        if let Some(plan) = data.get_mut(target.id)
            && let Some(stamp) = target.stamp
            && let Some(name) = transfer.destination.file_name().and_then(|s| s.to_str())
            && transfer.destination.parent() == Some(plan.dir.as_path())
            && plan.valid_dir(&self.root)
            && plan.saved.len() < usize::from(plan.count)
            && stamp.size == transfer.expected
            && stamp.size <= target.remaining
            && !self.lib.saved_downloads.contains_key(&transfer.destination)
        {
            plan.saved.push(Saved {
                episode: target.episode,
                source: transfer.edit.map_or(0, |e| e.source),
                name: name.to_owned(),
                stamp,
                hash: transfer.selected.map(|s| s.hash),
            });
            if self.save_smart(data) {
                return;
            }
        }
        // Identity or manifest publication failed. Keep the user's complete
        // copy visible, and suspend automatic saves until the next launch.
        self.downloads.check.invalidate();
        self.lib
            .availability
            .downloads
            .insert(transfer.destination.clone(), key);
        self.lib
            .saved_downloads
            .insert(transfer.destination, transfer.expected);
        self.dirty = true;
        self.downloads.smart.failed = true;
        self.downloads.smart.issue =
            "Could not verify the saved video. Nen will keep it in Saved videos.".into();
        self.downloads.queue.retain(|t| t.smart.is_none());
    }
}

impl App {
    pub(in crate::app) fn smart_recorded(&mut self) {
        let Some(p) = &self.playing else {
            return;
        };
        if self.lib.private
            || p.private
            || !p.video_ready
            || p.duration <= 0.
            || self.source_switch.is_some()
            || self.downloads.smart.manifest.plans.is_empty()
        {
            return;
        }
        let complete = match &p.item {
            Item::Series(_, _) => {
                p.end || crate::library::past_watch_threshold(p.position, p.duration)
            }
            Item::Edit(_, edit, _) => {
                p.end && p.position >= p.duration - 5. && edit.matches_duration(p.duration)
            }
            Item::Local(_) => false,
        };
        if complete
            && let Some((id, ep)) = Episode::from_item(&p.item)
            && ep.watched(&self.lib, id.0)
        {
            self.note_smart_completion(id, ep);
        }
    }

    pub(in crate::app) fn smart_finished(&mut self, item: &Item) {
        if self.lib.private
            || self.downloads.smart.manifest.plans.is_empty()
            || self.source_switch.is_some()
            || matches!(item, Item::Local(_))
        {
            return;
        }
        // App::stop records the final playback position. The TV threshold
        // may also have been reached before the end event arrived.
        self.smart_recorded();
    }

    fn note_smart_completion(&mut self, id: Id, ep: Episode) {
        let state = &self.downloads.smart;
        if state.failed
            || state
                .manifest
                .get(id)
                .is_none_or(|p| p.finished.contains(&ep))
        {
            return;
        }
        let mut data = state.manifest.clone();
        data.get_mut(id).unwrap().finished.push(ep);
        if self.save_smart(data) {
            if !self.downloads.smart.pending.contains(&id) {
                self.downloads.smart.pending.push(id);
            }
            self.repaint.request_repaint();
        }
    }

    pub(super) fn smart_tick(&mut self, ctx: &Context) {
        if self.lib.private {
            if self.transfer.as_ref().is_some_and(|t| t.smart.is_some()) {
                self.suspend_transfer(ctx);
            }
            return;
        }
        self.load_smart();
        let state = &self.downloads.smart;
        if state.failed || state.pending.is_empty() {
            return;
        }
        // Keep the playing file available for seeking, even past the watched
        // threshold. On exit, the persisted event survives a fast app close.
        if self
            .transfer
            .as_ref()
            .is_some_and(|t| t.smart.is_some() && matches!(t.phase, Phase::Saving(_)))
        {
            return;
        }
        let playing = self
            .playing
            .as_ref()
            .and_then(|p| Episode::from_item(&p.item));
        if let Some((id, ep)) = &playing
            && state.pending.as_slice() == [*id]
            && state
                .manifest
                .get(*id)
                .is_some_and(|p| p.finished.contains(ep))
        {
            return;
        }
        for id in std::mem::take(&mut self.downloads.smart.pending) {
            if let Some((current, ep)) = &playing
                && *current == id
                && self
                    .downloads
                    .smart
                    .manifest
                    .get(id)
                    .is_some_and(|p| p.finished.contains(ep))
            {
                self.downloads.smart.pending.push(id);
                continue;
            }
            self.retire_smart(id);
            self.fill_smart(id);
        }
    }

    fn retire_smart(&mut self, id: Id) {
        let Some(plan) = self.downloads.smart.manifest.get(id) else {
            return;
        };
        if plan.finished.is_empty() {
            return;
        }
        let mut data = self.downloads.smart.manifest.clone();
        let p = data.get_mut(id).unwrap();
        for episode in std::mem::take(&mut p.finished) {
            if !episode.watched(&self.lib, id.0) {
                continue;
            }
            let matches = |t: &Transfer| {
                t.smart
                    .as_ref()
                    .is_some_and(|s| s.id == id && s.episode == episode)
            };
            if self.transfer.as_ref().is_some_and(matches) {
                self.transfer = None;
            }
            self.downloads.queue.retain(|t| !matches(t));
            let Some(index) = p.saved.iter().position(|s| s.episode == episode) else {
                continue;
            };
            let s = &p.saved[index];
            let Some(path) = p.video(s, &self.root) else {
                p.finished.push(episode);
                self.downloads.smart.issue = MISSING_FOLDER.into();
                continue;
            };
            if !self.lib.saved_downloads.contains_key(&path)
                && let Err(e) = s.stamp.remove(&path)
                && e.kind() != io::ErrorKind::NotFound
            {
                // A sharing violation, replacement or reparse point is never
                // a reason to fall back to removing a pathname.
                if e.kind() != io::ErrorKind::Other {
                    p.finished.push(episode);
                    self.downloads.smart.issue =
                        "Close the video and select Update to retry.".into();
                    continue;
                }
                self.downloads.smart.issue = CHANGED.into();
            }
            p.saved.remove(index);
        }
        self.save_smart(data);
    }

    fn keep_smart(&mut self, id: Id, episode: Option<&Episode>) {
        if self.lib.private || self.downloads.smart.failed {
            return;
        }
        if episode.is_none()
            && self
                .transfer
                .as_ref()
                .is_some_and(|t| t.belongs_to(id) && matches!(t.phase, Phase::Saving(_)))
        {
            self.notice = "Wait for the current file to finish saving.".into();
            return;
        }
        let mut data = self.downloads.smart.manifest.clone();
        let Some(p) = data.get_mut(id) else {
            return;
        };
        let keep: Vec<_> = p
            .saved
            .iter()
            .filter(|s| episode.is_none_or(|key| *key == s.episode))
            .filter_map(|s| {
                let path = p.video(s, &self.root)?;
                s.stamp.check(&path, false).ok()?;
                Some((path, s.stamp.size, s.episode.key(id.0)))
            })
            .collect();
        if let Some(key) = episode {
            p.saved.retain(|s| s.episode != *key);
        } else {
            data.plans.retain(|plan| plan.id() != id);
        }
        // Remove ownership durably before exposing any copy as a manual save.
        if !self.save_smart(data) {
            return;
        }
        if episode.is_none() {
            self.downloads.queue.retain(|t| !t.belongs_to(id));
            if self.transfer.as_ref().is_some_and(|t| t.belongs_to(id)) {
                self.transfer = None;
            }
        }
        for (path, size, key) in keep {
            self.lib.availability.downloads.insert(path.clone(), key);
            self.lib.saved_downloads.insert(path, size);
        }
        self.dirty = true;
    }

    fn smart_path(&self, id: Id, ep: &Episode) -> Option<(PathBuf, usize)> {
        if self.lib.private
            || self.source_switch.is_some()
            || self.together.connected()
            || self.downloads.smart.profile != Some(self.profiles.active)
        {
            return None;
        }
        let plan = self.downloads.smart.manifest.get(id)?;
        if plan.anime.adult && !self.lib.show_adult {
            return None;
        }
        if let Episode::Tv(n) = ep
            && let Some(hash) = plan
                .saved
                .iter()
                .find(|s| &s.episode == ep)
                .and_then(|s| s.hash.as_deref())
            && self.lib.reported(id.0, *n, hash)
        {
            return None;
        }
        plan.ready(ep, &self.root)
    }

    // The first queued playback may be offline and have no library entry yet.
    // Keep its full series metadata, including the confirmed episode count.
    pub(in crate::app) fn smart_title(&self, id: u64, edited: bool) -> Option<&Anime> {
        let state = &self.downloads.smart;
        if self.lib.private || state.profile != Some(self.profiles.active) {
            return None;
        }
        let plan = state.manifest.get(Id(id, edited))?;
        (!plan.anime.adult || self.lib.show_adult).then_some(&plan.anime)
    }

    pub(in crate::app) fn smart_ready(&self, id: u64, ep: u32) -> bool {
        self.smart_path(Id(id, false), &Episode::Tv(ep)).is_some()
    }

    pub(in crate::app) fn has_smart_episode(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|a| self.smart_ready(a.id, self.ep))
    }

    pub(in crate::app) fn has_smart_edit(&self, edit: &Edit) -> bool {
        self.selected.as_ref().is_some_and(|a| {
            self.smart_path(Id(a.id, true), &Episode::Edit(edit.id.clone()))
                .is_some()
        })
    }

    pub(in crate::app) fn play_smart_episode(&mut self) -> bool {
        let Some(a) = self.selected.as_deref() else {
            return false;
        };
        let Some((path, _)) = self.smart_path(Id(a.id, false), &Episode::Tv(self.ep)) else {
            return false;
        };
        self.play_managed(Item::Series(a.clone(), self.ep), &path)
    }

    pub(in crate::app) fn play_smart_edit(&mut self, edit: &'static Edit) -> bool {
        let Some(a) = self.selected.as_deref() else {
            return false;
        };
        let Some((path, source)) = self.smart_path(Id(a.id, true), &Episode::Edit(edit.id.clone()))
        else {
            return false;
        };
        self.play_managed(Item::Edit(a.clone(), edit, source), &path)
    }

    fn play_managed(&mut self, item: Item, path: &Path) -> bool {
        let Some(stamp) = FileStamp::read(path) else {
            return false;
        };
        self.stop_for_next();
        self.cancel_source();
        self.play(item, path.as_os_str());
        if let Some(p) = &mut self.playing {
            p.local_stamp = Some(stamp);
        }
        true
    }

    pub(super) fn smart_catalog_update(&mut self) {
        if self.lib.private || self.downloads.smart.failed {
            return;
        }
        let Some(a) = &self.selected else {
            return;
        };
        let id = Id(a.id, false);
        if let Some(p) = self.downloads.smart.manifest.get(id)
            && batch::aired_count(a) > batch::aired_count(&p.anime)
        {
            let mut data = self.downloads.smart.manifest.clone();
            data.get_mut(id).unwrap().anime = a.as_ref().clone();
            if self.save_smart(data) {
                self.fill_smart(id);
            }
        }
    }
}

impl State {
    pub(super) fn check_titles(&self) -> impl Iterator<Item = (&Anime, usize)> {
        self.manifest
            .plans
            .iter()
            .map(|p| (&p.anime, p.saved.len()))
    }
    // Resolving folders and checking the identity of a managed video can block
    // on a disconnected drive. Do both on the offline check worker.
    pub(super) fn check_files(
        &self,
        root: PathBuf,
    ) -> impl FnOnce(&mut Vec<super::check::Saved>) -> Vec<(String, String)> + use<> {
        let plans = self.manifest.plans.clone();
        move |files| {
            let mut issues = Vec::new();
            for plan in plans {
                if !plan.saved.is_empty() && !plan.valid_dir(&root) {
                    issues.push((
                        plan.anime.title.clone(),
                        "Folder or drive unavailable".into(),
                    ));
                    continue;
                }
                for saved in &plan.saved {
                    let Some(path) = plan.video(saved, &root) else {
                        issues.push((
                            plan.anime.title.clone(),
                            "Folder or drive unavailable".into(),
                        ));
                        continue;
                    };
                    if let Err(e) = saved.stamp.check(&path, false) {
                        let reason = match e.kind() {
                            io::ErrorKind::NotFound => "File missing",
                            io::ErrorKind::Other => "File changed",
                            _ => "Cannot access file",
                        };
                        issues.push((saved.name.clone(), reason.into()));
                        continue;
                    }
                    files.push((
                        path,
                        saved.stamp.size,
                        Some(saved.episode.key(plan.anime.id)),
                    ));
                }
            }
            issues
        }
    }
}
