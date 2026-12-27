use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Anime {
    pub id: u64,
    pub mal: u64,
    pub related: Vec<(String, Anime)>,
    pub title: String,
    pub aliases: Vec<String>,
    pub adult: bool,
    pub original: bool,
    pub next_episode: u32,
    pub next_airing: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_airing: Option<(u32, u64)>,
    pub total_known: bool,
    pub cover: String,
    pub description: String,
    pub episodes: u32,
    pub score: u32,
    pub genres: Vec<String>,
    pub year: u32,
    pub format: String,
    pub trailer: String,
    pub airing_status: String,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchRun {
    pub started: u64,
    pub completed: Option<u64>,
    pub count: u32,
    pub episodes: BTreeMap<u32, EpisodeProgress>,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EpisodeProgress {
    pub position: f64,
    pub duration: f64,
    pub watched: bool,
    pub manual: bool,
    pub updated: u64,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub anime: Anime,
    #[serde(skip_serializing_if = "crate::edits::History::empty")]
    pub edits: crate::edits::History,
    pub status: String,
    pub favorite: bool,
    pub progress: u32,
    pub count_updated: u64,
    pub repeat: u32,
    // Keep completed runs separate from the active run and its resume positions.
    pub history: Vec<WatchRun>,
    pub started: u64,
    pub completed: Option<u64>,
    pub manual: BTreeSet<u32>,
    pub episode_updated: BTreeMap<u32, u64>,
    pub hidden_continue: bool,
    pub watched: BTreeSet<u32>,
    pub episode: u32,
    pub positions: BTreeMap<u32, f64>,
    pub durations: BTreeMap<u32, f64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub episode_titles: BTreeMap<u32, String>,
    pub sources: BTreeMap<u32, (String, Option<u64>, usize)>,
    pub updated: u64,
    pub lists: Vec<String>,
}
impl Entry {
    // Resume the most recent file, even if a later episode was marked watched by hand.
    // An imported list without a file starts at the next episode.
    pub fn continue_episode(&self) -> u32 {
        self.last_played().unwrap_or_else(|| self.next_episode())
    }
    fn next_episode(&self) -> u32 {
        self.progress.saturating_add(1).clamp(
            1,
            if self.anime.episodes == 0 {
                10000
            } else {
                self.anime.episodes
            },
        )
    }
    pub fn shuffle_episode(&self) -> u32 {
        if self.status == "COMPLETED" {
            return 1;
        }
        self.most_recent(true)
            .unwrap_or_else(|| self.next_episode())
    }
    pub fn recent(&self) -> bool {
        !self.hidden_continue
            && self.anime.format != "MUSIC"
            && (matches!(self.status.as_str(), "CURRENT" | "REPEATING")
                || self.last_played().is_some())
    }
    // A manually edited episode count selects the next episode without
    // scrolling the series description out of view.
    pub fn last_played(&self) -> Option<u32> {
        self.most_recent(false)
    }
    fn most_recent(&self, unfinished: bool) -> Option<u32> {
        self.positions
            .keys()
            .filter(|&&n| !unfinished || !self.is_watched(n))
            .filter(|&&n| {
                // A corrected source starts at zero and still belongs on
                // Continue watching, ahead of the previous watched episode.
                self.positions[&n] > 0.
                    || self.is_watched(n)
                    || n == self.episode && self.sources.contains_key(&n)
            })
            .max_by_key(|&&n| {
                (
                    self.episode_updated.get(&n).copied().unwrap_or(0),
                    n == self.episode,
                )
            })
            .copied()
    }
    pub(crate) fn touch(&mut self, episode: Option<u32>) -> u64 {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.updated = ms / 1000;
        if self.started == 0 {
            self.started = ms;
        }
        if let Some(n) = episode {
            self.episode_updated.insert(n, ms);
        }
        ms
    }
    pub fn start_rewatch(&mut self) -> bool {
        if self.status != "COMPLETED" {
            return false;
        }
        let ms = self.touch(None);
        let mut run = WatchRun {
            started: self.started,
            completed: Some(self.completed.take().unwrap_or(ms)),
            count: self.progress,
            episodes: Default::default(),
        };
        for &n in self
            .episode_updated
            .keys()
            .chain(self.positions.keys())
            .chain(&self.watched)
            .chain(&self.manual)
            .chain(self.durations.keys())
        {
            run.episodes.entry(n).or_insert_with(|| EpisodeProgress {
                watched: self.is_watched(n),
                manual: self.manual.contains(&n),
                updated: self.episode_updated.get(&n).copied().unwrap_or(ms),
                position: self.positions.get(&n).copied().unwrap_or_default(),
                duration: self.durations.get(&n).copied().unwrap_or_default(),
            });
        }
        self.history.push(run);
        self.edits = Default::default();
        self.started = ms;
        self.episode_updated.clear();
        self.count_updated = 0;
        self.manual.clear();
        self.positions.clear();
        self.durations.clear();
        self.watched.clear();
        self.progress = 0;
        self.episode = 1;
        self.hidden_continue = false;
        self.status = "REPEATING".into();
        true
    }
    pub fn set_status(&mut self, status: &str) {
        let ms = self.touch(None);
        if status == "COMPLETED" && self.completed.is_none() {
            self.completed = Some(ms);
            if !self.history.is_empty() {
                self.repeat = self.repeat.saturating_add(1);
            }
        }
        self.status = status.into();
    }
    pub fn edit_progress(&mut self, count: u32) {
        // A deliberate reset can lower the count. Raising it to fill a gap
        // also releases any later episodes already completed through edits.
        self.edits.protected &= count >= self.progress;
        self.count_updated = self.touch(None);
        self.progress = count;
        self.watched.retain(|&n| n > count);
        if self.edits.protected {
            self.advance_pending();
        }
        self.episode = self.progress.saturating_add(1);
    }
    pub fn record_episode(&mut self, n: u32, position: f64, duration: f64, ended: bool) {
        self.edits.last = None;
        self.touch(Some(n));
        self.hidden_continue = false;
        self.episode = n;
        self.positions.insert(n, if ended { 0. } else { position });
        self.durations.insert(n, duration);
        if self.status.is_empty() || self.status == "PLANNING" {
            self.status = "CURRENT".into();
        }
        if !self.manual.contains(&n) && (ended || duration > 0. && position / duration > 0.85) {
            self.mark_watched(n);
            self.check_completion();
        }
    }
    pub(crate) fn check_completion(&mut self) {
        if self.anime.episodes > 0
            && self.progress >= self.anime.episodes
            && (self.anime.total_known || self.anime.airing_status == "FINISHED")
        {
            self.set_status("COMPLETED");
        }
    }
    pub fn complete_episode(&mut self, n: u32) {
        self.touch(Some(n));
        self.manual.insert(n);
        if self.status.is_empty() || self.status == "PLANNING" {
            self.status = "CURRENT".into();
        }
        self.mark_watched(n);
        self.check_completion();
    }
    pub fn reset_time(&mut self, n: u32) {
        self.touch(Some(n));
        self.positions.remove(&n);
    }
    pub fn is_watched(&self, n: u32) -> bool {
        n <= self.progress || self.watched.contains(&n)
    }
    pub fn mark_watched(&mut self, n: u32) {
        if n > self.progress {
            self.watched.insert(n);
            self.advance_pending();
        }
    }
    pub(crate) fn advance_pending(&mut self) {
        while let Some(next) = self.progress.checked_add(1) {
            if self.watched.remove(&next) {
                self.progress = next;
            } else if let Some(target) = self.completed_after_filler(next) {
                self.progress = target;
                self.watched.retain(|&n| n > target);
            } else {
                break;
            }
        }
    }
}
// Local to a profile. Notes can outlive a list entry and never create a sync record.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonalNote {
    pub title: String,
    pub adult: bool,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub version: u32,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub preferred_edits: BTreeSet<u64>,
    pub entries: BTreeMap<u64, Entry>,
    pub folders: Vec<PathBuf>,
    pub local_enabled: bool,
    pub local_positions: BTreeMap<PathBuf, f64>,
    pub local_stamps: BTreeMap<PathBuf, FileStamp>,
    pub private: bool,
    pub discord_presence: bool,
    pub light: bool,
    #[serde(default)]
    pub system_theme: bool,
    pub recent_searches: Vec<String>,
    pub episode_offsets: BTreeMap<u64, i32>,
    pub public_user: String,
    pub audio: String,
    pub series_audio: BTreeMap<u64, String>,
    pub source_provider: String,
    pub volume: u8,
    pub lists: Vec<String>,
    pub pin: bool,
    pub shelves: Vec<String>,
    pub hidden: Vec<String>,
    pub list_order: Vec<String>,
    pub hidden_lists: Vec<String>,
    pub compact: bool,
    pub show_adult: bool,
    pub episode_names: bool,
    pub hide_anilist: bool,
    pub hide_mal: bool,
    pub subtitle_language: String,
    pub subtitle_size: u8,
    pub subtitle_scale: Option<u16>,
    pub subtitle_delay: f64,
    pub subtitle_position: u8,
    pub subtitle_colour: [u8; 3],
    pub subtitle_outline: [u8; 3],
    pub subtitle_shadow: bool,
    pub blur_unwatched: bool,
    pub spoiler_protection: bool,
    pub notes: BTreeMap<String, PersonalNote>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub solo_queue: Vec<crate::app::personal::Video>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moments: Vec<crate::app::personal::Moment>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reminders: BTreeMap<u64, crate::app::schedule::Reminder>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub skip_filler: BTreeSet<u64>,
    pub watch_millis: BTreeMap<u32, u64>,
    pub cache_limit_gb: u32,
    pub saved_downloads: BTreeMap<PathBuf, u64>,
    pub download_folder: Option<PathBuf>,
    pub close_to_tray: bool,
    pub exit_after_downloads: bool,
    pub together_history: Vec<crate::app::together::WatchPoint>,
    pub player: crate::options::Options,
    pub manual_source: bool,
    pub qualities: Vec<u16>,
    pub auto_next: bool,
    pub seek_seconds: u16,
    pub speed_slider: bool,
    pub skip_themes: bool,
    pub skip_recaps: bool,
    pub prepare_next: bool,
    pub skip_times: BTreeMap<String, BTreeMap<String, (f64, f64)>>,
    pub hide_zero_seeds: bool,
}
const HOME: [&str; 20] = [
    "Continue watching",
    "New episodes",
    "Trending",
    "Friends watching",
    "Action",
    "Romance",
    "Adventure",
    "Comedy",
    "Drama",
    "Fantasy",
    "Sci-Fi",
    "Mystery",
    "Sports",
    "Slice of Life",
    "Supernatural",
    "Thriller",
    "Horror",
    "Music",
    "Psychological",
    "Mecha",
];

impl Default for Library {
    fn default() -> Self {
        Self {
            version: 1,
            preferred_edits: Default::default(),
            entries: Default::default(),
            folders: vec![],
            local_enabled: false,
            local_positions: Default::default(),
            local_stamps: Default::default(),
            private: false,
            discord_presence: false,
            light: false,
            system_theme: true,
            recent_searches: vec![],
            episode_offsets: Default::default(),
            public_user: String::new(),
            audio: "jpn".into(),
            series_audio: Default::default(),
            source_provider: "all".into(),
            volume: 80,
            lists: vec![],
            pin: false,
            shelves: vec![],
            hidden: HOME[7..].iter().map(|name| name.to_string()).collect(),
            list_order: vec![],
            hidden_lists: vec![],
            compact: false,
            show_adult: false,
            episode_names: true,
            hide_anilist: false,
            hide_mal: true,
            subtitle_language: "eng".into(),
            subtitle_size: 55,
            subtitle_scale: None,
            subtitle_delay: 0.,
            subtitle_position: 5,
            subtitle_colour: [255; 3],
            subtitle_outline: [0; 3],
            subtitle_shadow: true,
            blur_unwatched: false,
            spoiler_protection: false,
            notes: Default::default(),
            reminders: Default::default(),
            solo_queue: vec![],
            moments: vec![],
            skip_filler: Default::default(),
            watch_millis: Default::default(),
            cache_limit_gb: 0,
            saved_downloads: Default::default(),
            download_folder: None,
            close_to_tray: false,
            exit_after_downloads: false,
            together_history: vec![],
            player: Default::default(),
            manual_source: false,
            qualities: vec![1080, 720, 480, 360],
            auto_next: false,
            seek_seconds: 5,
            speed_slider: true,
            skip_themes: false,
            skip_recaps: false,
            prepare_next: false,
            skip_times: Default::default(),
            hide_zero_seeds: true,
        }
    }
}
impl Library {
    pub fn audio_for(&self, id: u64) -> &str {
        self.anime_audio(id).unwrap_or(&self.audio)
    }
    pub fn local_resume(&self, path: &Path, stamp: Option<FileStamp>) -> f64 {
        if self
            .local_stamps
            .get(path)
            .is_some_and(|&saved| Some(saved) != stamp)
        {
            return 0.;
        }
        self.local_positions.get(path).copied().unwrap_or_default()
    }
    pub fn record_local(
        &mut self,
        path: &Path,
        stamp: Option<FileStamp>,
        position: f64,
        duration: f64,
    ) {
        if position > 0. && position < duration - 5. {
            self.local_positions.insert(path.to_owned(), position);
            if let Some(stamp) = stamp {
                self.local_stamps.insert(path.to_owned(), stamp);
            }
        } else {
            self.local_positions.remove(path);
            self.local_stamps.remove(path);
        }
    }
    pub fn subtitle_adjustment(&mut self, key: &str, value: f64) -> bool {
        match key {
            "delay" if (-3600.0..=3600.0).contains(&value) => {
                self.subtitle_delay = (value * 10.).round() / 10.
            }
            "size" if (50.0..=250.0).contains(&value) => {
                self.subtitle_scale = Some(value.round() as u16)
            }
            "position" if (0.0..=100.0).contains(&value) => {
                self.subtitle_position = value.round() as u8
            }
            _ => return false,
        }
        true
    }
    pub fn subtitle_percent(&self) -> u16 {
        self.subtitle_scale
            .unwrap_or((u16::from(self.subtitle_size) * 100 + 27) / 55)
            .clamp(50, 250)
    }
    pub fn home_order(&self) -> Vec<String> {
        let defaults = HOME;
        let mut order = vec![];
        for name in self.shelves.iter().map(String::as_str).chain(defaults) {
            if defaults.contains(&name) && !order.iter().any(|s| s == name) {
                order.push(name.to_owned());
            }
        }
        order
    }
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut lib: Self = serde_json::from_reader(io::BufReader::new(File::open(path)?))?;
        if lib.version != 1 {
            return Err(io::Error::other(
                "This library needs a different version of Nen.",
            ));
        }
        lib.seek_seconds = lib.seek_seconds.clamp(1, 60);
        for id in [crate::edits::ONE_PIECE, crate::edits::BLEACH] {
            if let Some(entry) = lib.entries.get_mut(&id)
                && entry.anime.id == id
            {
                entry.restore_edit_progress();
            }
        }
        Ok(lib)
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut tmp = NamedTempFile::new_in(
            path.parent()
                .ok_or_else(|| io::Error::other("Missing library folder"))?,
        )?;
        let mut writer = io::BufWriter::new(tmp.as_file_mut());
        serde_json::to_writer_pretty(&mut writer, self)?;
        writer.into_inner().map_err(|e| e.into_error())?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn entry(&mut self, a: &Anime) -> &mut Entry {
        self.entries.entry(a.id).or_insert_with(|| Entry {
            anime: a.clone(),
            ..Default::default()
        })
    }
    pub fn delete_watch(&mut self, id: u64) {
        if let Some(e) = self.entries.get_mut(&id) {
            if e.favorite || !e.lists.is_empty() {
                *e = Entry {
                    anime: std::mem::take(&mut e.anime),
                    favorite: e.favorite,
                    lists: std::mem::take(&mut e.lists),
                    ..Entry::default()
                };
            } else {
                self.entries.remove(&id);
            }
        }
    }
    pub fn change_list(&mut self, old: &str, new: Option<&str>) {
        fn change(items: &mut Vec<String>, old: &str, new: Option<&str>) {
            if let Some(name) = new {
                for s in items.iter_mut().filter(|v| *v == old) {
                    *s = name.into();
                }
            } else {
                items.retain(|v| v != old);
            }
        }
        change(&mut self.lists, old, new);
        change(&mut self.list_order, old, new);
        change(&mut self.hidden_lists, old, new);
        for e in self.entries.values_mut() {
            change(&mut e.lists, old, new);
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Profiles {
    // Machine-specific. A profile change or a library import must not turn it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<crate::network::Binding>,
    #[serde(default = "legacy_zoom")]
    pub zoom_steps: i8,
    pub active: u32,
    pub names: BTreeMap<u32, String>,
    // Account display names from Electron are only hints. They cannot authorize sync.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reconnect: BTreeMap<u32, BTreeMap<String, String>>,
    #[serde(default = "default_updates")]
    pub auto_updates: bool,
}
// Existing portable profiles used the same scale as one zoom step out in Nen.
fn legacy_zoom() -> i8 {
    -1
}
fn default_updates() -> bool {
    true
}
impl Profiles {
    pub fn files(root: &Path, id: u32) -> [PathBuf; 4] {
        [
            Self::path(root, id),
            root.join(format!("AniList-{id}.bin")),
            root.join(format!("MyAnimeList-{id}.bin")),
            root.join(format!("smart-{id}.json")),
        ]
    }
    pub fn delete(&mut self, root: &Path, id: u32) -> io::Result<()> {
        if self.active == id || self.names.len() < 2 || !self.names.contains_key(&id) {
            return Err(io::Error::other("Select a different profile first."));
        }
        let files = Self::files(root, id);
        for f in &files {
            match fs::symlink_metadata(f) {
                Ok(m) if !m.is_file() || is_link(&m) => {
                    return Err(io::Error::other("Invalid profile file."));
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        // Publish the new index before removing any files. Never reuse an ID
        // while credentials or a library file from that ID are still present.
        let mut next = self.clone();
        next.names.remove(&id);
        next.reconnect.remove(&id);
        next.save(root)?;
        *self = next;
        for f in files.into_iter().rev() {
            if let Err(e) = fs::remove_file(f)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn read(root: &Path) -> io::Result<Self> {
        match File::open(root.join("profiles.json")) {
            Ok(f) => {
                let p: Self = serde_json::from_reader(f)?;
                if !p.names.contains_key(&p.active) {
                    return Err(io::Error::other("The active profile is missing."));
                }
                Ok(p)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self {
                network: None,
                active: 0,
                zoom_steps: if root.join("library.json").exists() {
                    -1
                } else {
                    0
                },
                names: BTreeMap::from([(0, "Default".into())]),
                reconnect: BTreeMap::new(),
                auto_updates: true,
            }),
            Err(e) => Err(e),
        }
    }
    pub fn path(root: &Path, id: u32) -> PathBuf {
        if id == 0 {
            root.join("library.json")
        } else {
            root.join(format!("profile-{id}.json"))
        }
    }
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let mut tmp = NamedTempFile::new_in(root)?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join("profiles.json"))?;
        Ok(())
    }
}
pub(crate) const VIDEO_EXTENSIONS: &[&str] =
    &["mkv", "mp4", "avi", "mov", "m4v", "webm", "ts", "m2ts"];

pub fn is_video(p: &Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    pub size: u64,
    pub modified: u64,
}
impl FileStamp {
    pub fn read(path: &Path) -> Option<Self> {
        let file = fs::metadata(path).ok()?;
        let ms = file
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        Some(Self {
            size: file.len(),
            modified: ms as u64,
        })
    }
}

pub fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Directory junctions are also reparse points on Windows.
    metadata.file_attributes() & 0x400 != 0
}

pub fn local_subtitles(video: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem()) else {
        return vec![];
    };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut found = vec![];
    for dir in [
        folder.to_owned(),
        folder.join("Subs"),
        folder.join("Subtitles"),
    ] {
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && !is_link(&m)) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file = entry.path();
            let extension = file
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            if !matches!(extension.as_str(), "srt" | "vtt" | "ass" | "ssa") {
                continue;
            }
            let sub = file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            if sub
                .strip_prefix(&stem)
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(['.', ' ', '_']))
                && fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && !is_link(&m))
            {
                found.push(file);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn watching_out_of_order_keeps_gaps() {
    let mut entry = Entry::default();
    entry.mark_watched(3);
    entry.mark_watched(1);
    assert_eq!(entry.progress, 1);
    assert!(entry.is_watched(3));
    assert!(!entry.is_watched(2));
    entry.mark_watched(2);
    assert_eq!(entry.progress, 3);
    assert!(entry.watched.is_empty());
}
#[test]
fn old_library_and_separate_profiles_keep_their_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut profiles = Profiles::read(root).unwrap();
    let old = Profiles::path(root, 0);
    fs::write(
        &old,
        r#"{"version":1,"subtitle_size":66,"public_user":"first"}"#,
    )
    .unwrap();
    let lib = Library::read(&old).unwrap();
    assert_eq!(lib.subtitle_percent(), 120);
    assert_eq!(lib.seek_seconds, 5);
    assert!(lib.speed_slider);
    Library::default().save(&Profiles::path(root, 1)).unwrap();
    profiles.names.insert(1, "Second".into());
    profiles.active = 1;
    profiles.save(root).unwrap();
    let selected = Profiles::read(root).unwrap().active;
    assert!(
        Library::read(&Profiles::path(root, selected))
            .unwrap()
            .public_user
            .is_empty()
    );
    assert_eq!(Library::read(&old).unwrap().public_user, "first");
}
#[test]
fn saves_and_rejects_future_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.json");
    let mut l = Library::default();
    l.private = true;
    l.seek_seconds = 12;
    l.save(&path).unwrap();
    assert!(Library::read(&path).unwrap().private);
    assert_eq!(Library::read(&path).unwrap().seek_seconds, 12);
    for (raw, expected) in [(0, 1), (360, 60)] {
        l.seek_seconds = raw;
        l.save(&path).unwrap();
        assert_eq!(Library::read(&path).unwrap().seek_seconds, expected);
    }
    l.version = 2;
    l.save(&path).unwrap();
    assert!(Library::read(&path).is_err());
}

#[test]
fn repeated_viewing_keeps_the_first_run_and_counts_completion_once() {
    let mut entry = Entry {
        anime: Anime {
            id: 21,
            episodes: 2,
            total_known: true,
            ..Anime::default()
        },
        status: "PLANNING".into(),
        ..Entry::default()
    };
    assert!(!entry.start_rewatch());
    entry.record_episode(1, 85., 100., false);
    assert!(!entry.is_watched(1));
    assert_eq!(entry.status, "CURRENT");
    entry.record_episode(1, 85.1, 100., false);
    entry.complete_episode(2);
    assert_eq!(entry.status, "COMPLETED");
    assert_eq!(entry.repeat, 0);
    // Replaying one episode does not reset the entire series.
    entry.record_episode(1, 10., 100., false);
    assert_eq!(entry.status, "COMPLETED");
    assert_eq!(entry.progress, 2);
    assert!(entry.start_rewatch());
    assert_eq!(entry.history[0].episodes[&1].position, 10.);
    assert!(entry.history[0].episodes[&2].manual);
    assert!(entry.history[0].completed.is_some());
    assert!(entry.positions.is_empty());
    assert_eq!(entry.progress, 0);
    assert_eq!(entry.status, "REPEATING");
    entry.record_episode(2, 0., 100., true);
    assert_eq!(entry.status, "REPEATING");
    entry.record_episode(1, 0., 100., true);
    assert_eq!(entry.status, "COMPLETED");
    entry.set_status("COMPLETED");
    assert_eq!(entry.repeat, 1);
    assert!(entry.start_rewatch());
    assert_eq!(entry.history.len(), 2);
}

#[test]
fn editing_lists_preserves_the_watch_record_and_favorite() {
    let mut lib = Library::default();
    lib.lists.push("Weekend".into());
    lib.hidden_lists = lib.lists.clone();
    lib.list_order = lib.lists.clone();
    let e = lib.entries.entry(42).or_default();
    e.favorite = true;
    e.lists = lib.lists.clone();
    e.status = "PAUSED".into();
    e.edit_progress(6);
    assert_eq!(e.last_played(), None);
    e.record_episode(7, 2., 120., false);
    assert_eq!(e.last_played(), Some(7));
    e.reset_time(7);
    assert_eq!(e.last_played(), None);
    assert_eq!(e.status, "PAUSED");
    assert!(!e.positions.contains_key(&7));
    lib.change_list("Weekend", Some("Shorts"));
    assert_eq!(lib.entries[&42].lists, ["Shorts"]);
    assert_eq!(lib.list_order, ["Shorts"]);
    assert_eq!(lib.hidden_lists, ["Shorts"]);
    lib.change_list("Shorts", None);
    assert!(lib.hidden_lists.is_empty() && lib.entries[&42].lists.is_empty());
    assert_eq!(lib.entries[&42].progress, 6);
    lib.delete_watch(42);
    assert_eq!(lib.entries[&42].progress, 0);
    assert!(lib.entries[&42].favorite);
    assert!(lib.entries[&42].status.is_empty());
}

#[test]
fn local_files_resume_only_the_same_video_and_find_matching_subtitles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("Test 1.mp4");
    fs::write(&file, "Original").unwrap();
    fs::create_dir(root.join("Subs")).unwrap();
    for p in [
        "Test 1.en.srt",
        "Subs/Test 1.ssa",
        "Test 12.ass",
        "Test 1.zip",
        "Other.srt",
    ] {
        fs::write(root.join(p), "").unwrap();
    }
    assert_eq!(local_subtitles(&file).len(), 2);
    let mut lib = Library::default();
    let original = FileStamp::read(&file);
    lib.record_local(&file, original, 25., 60.);
    assert_eq!(lib.local_resume(&file, original), 25.);
    fs::write(&file, "New").unwrap();
    assert_eq!(lib.local_resume(&file, FileStamp::read(&file)), 0.);
    lib.record_local(&file, original, 56., 60.);
    assert_eq!(lib.local_resume(&file, original), 0.);
}

// Cache roots can be junctions. Only remove Nen-owned child directories,
// and never traverse a redirected root or an imported library folder.
pub fn clear_downloads(root: &Path) -> io::Result<()> {
    crate::stream_cache::clear_previous_downloads(root)?;
    let base = root.canonicalize()?;
    let path = base.join("catalog");
    if path.try_exists()? {
        if path.canonicalize()? != path || is_link(&path.symlink_metadata()?) {
            return Err(io::Error::other("Unexpected cache path."));
        }
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|ext| ext == "json")
            {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}
#[test]
fn cache_clear_preserves_unrelated_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let owned = root.join("downloads").join("1".repeat(40));
    let other = root.join("downloads/local");
    fs::create_dir_all(&owned).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(root.join("library.json"), b"original").unwrap();
    clear_downloads(root).unwrap();
    assert!(!owned.exists());
    assert!(other.is_dir());
    assert_eq!(fs::read(root.join("library.json")).unwrap(), b"original");
}

#[test]
fn only_an_inactive_profile_can_be_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let mut profiles = Profiles::read(root).unwrap();
    profiles.names.insert(1, "Extra".into());
    for id in 0..=1 {
        for path in Profiles::files(root, id) {
            fs::write(path, b"test").unwrap();
        }
    }
    assert!(profiles.delete(root, 0).is_err());
    assert!(profiles.delete(root, 2).is_err());
    profiles.delete(root, 1).unwrap();
    assert_eq!(Profiles::read(root).unwrap().names.len(), 1);
    assert!(Profiles::files(root, 1).iter().all(|p| !p.exists()));
    assert!(Profiles::files(root, 0).iter().all(|p| p.exists()));
}

#[test]
fn subtitle_adjustments_are_validated_and_persisted() {
    let mut lib = Library::default();
    assert!(lib.subtitle_adjustment("delay", -0.3));
    assert!(lib.subtitle_adjustment("size", 110.));
    assert!(lib.subtitle_adjustment("position", 9.));
    assert!(!lib.subtitle_adjustment("position", 101.));
    assert!(!lib.subtitle_adjustment("size", 0.));
    assert!(!lib.subtitle_adjustment("delay", f64::NAN));
    let bytes = serde_json::to_vec(&lib).unwrap();
    let saved: Library = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        (
            saved.subtitle_delay,
            saved.subtitle_percent(),
            saved.subtitle_position
        ),
        (-0.3, 110, 9)
    );
}

#[test]
fn continue_card_uses_same_file_and_count_as_playback() {
    let mut e = Entry::default();
    e.status = "CURRENT".into();
    e.progress = 7;
    e.anime.episodes = 12;
    assert_eq!(e.continue_episode(), 8);
    e.progress = 12;
    assert_eq!(e.continue_episode(), 12);
    e.status = "COMPLETED".into();
    assert!(!e.recent());
    e.record_episode(3, 22., 1200., false);
    assert!(e.recent());
    assert_eq!(e.continue_episode(), 3);
    e.hidden_continue = true;
    assert!(!e.recent());
    e.start_rewatch();
    assert_eq!(e.continue_episode(), 1);
}

#[test]
fn repaired_episode_at_zero_is_still_the_resume_target() {
    let mut e = Entry::default();
    e.record_episode(1, 1403., 1423., false);
    e.record_episode(2, 0., 1422., false);
    e.sources.insert(2, ("source".into(), None, 3));
    assert_eq!(e.continue_episode(), 2);
    assert!(!e.is_watched(2));
    assert_eq!(e.progress, 1);
}

#[test]
fn shelf_shuffle_skips_finished_files() {
    let mut e = Entry::default();
    e.progress = 4;
    assert_eq!(e.shuffle_episode(), 5);
    e.record_episode(7, 30., 1200., false);
    e.record_episode(8, 1200., 1200., true);
    assert_eq!(e.shuffle_episode(), 7);
    e.status = "COMPLETED".into();
    assert_eq!(e.shuffle_episode(), 1);
}
