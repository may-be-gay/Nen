use crate::catalog::{Result, fetch};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
pub fn streaming(media: &serde_json::Value) -> Vec<Episode> {
    let pattern = regex_lite::Regex::new(r"(?i)(?:episode\s*)?(\d+)\s*[-:–]\s*(.+)").unwrap();
    media["streamingEpisodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let parts = pattern.captures(r["title"].as_str()?)?;
            Some(Episode {
                number: parts[1].parse().ok()?,
                title: parts[2].trim().to_owned(),
                thumbnail: r["thumbnail"].as_str().unwrap_or_default().to_owned(),
                filler: false,
            })
        })
        .collect()
}

// A provider can attach the first season's playlist to several AniList IDs.
// Never map out-of-range broadcast numbers to a local episode by guessing.
pub fn fits_title(a: &Anime, rows: &[Episode]) -> bool {
    let total = a.episodes;
    if rows.is_empty() || total == 0 {
        return true;
    }
    let mut seen = HashSet::with_capacity(rows.len());
    if rows
        .iter()
        .any(|r| r.number == 0 || r.number > total || !seen.insert(r.number))
    {
        return false;
    }
    // A partial playlist of an earlier season can also fit under this
    // season's upper bound. Wait for the season-specific episode provider.
    !(a.total_known
        && a.airing_status == "FINISHED"
        && rows.len() != total as usize
        && a.related
            .iter()
            .any(|(kind, _)| matches!(kind.as_str(), "PREQUEL" | "PARENT")))
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Episode {
    #[serde(alias = "mal_id")]
    pub number: u32,
    pub title: String,
    pub filler: bool,
    #[serde(default)]
    pub thumbnail: String,
}
pub mod metadata;

use crate::library::Anime;
use crate::library::Entry;
use std::collections::{HashMap, HashSet};

pub fn valid_title(text: &str) -> Option<&str> {
    let text = text.trim();
    (!placeholder(text)).then_some(text)
}

pub fn saved_title(entry: &Entry, ep: u32) -> Option<&str> {
    valid_title(entry.episode_titles.get(&ep)?)
}

pub fn save_title(entry: &mut Entry, ep: u32, title: &str) -> bool {
    if !entry.positions.contains_key(&ep) || saved_title(entry, ep).is_some() {
        return false;
    }
    let Some(title) = valid_title(title) else {
        return false;
    };
    entry.set_episode_title(ep, title.to_owned());
    true
}

pub fn player_label(ep: u32, title: Option<&str>, names: bool) -> String {
    match title.and_then(valid_title) {
        Some(name) if names => format!("{name} · Episode {ep}"),
        _ => format!("Episode {ep}"),
    }
}

pub fn find_title(rows: Vec<Episode>, ep: u32) -> Option<String> {
    rows.into_iter()
        .find(|r| r.number == ep && !placeholder(&r.title))
        .map(|r| r.title)
}

// Restore missing names from the same files used by the episode view.
pub fn cached_title(root: &Path, id: u64, mut mal: u64, ep: u32, adult: bool) -> Option<String> {
    let mut streaming_name = None;
    let path = root
        .join("catalog")
        .join(format!("media-{id}-{adult}.json"));
    if let Ok(bytes) = fs::read(path)
        && let Ok((anime, rows)) = serde_json::from_slice::<(Anime, Vec<Episode>)>(&bytes)
        && anime.id == id
    {
        if fits_title(&anime, &rows) {
            streaming_name = find_title(rows, ep);
        }
        if mal == 0 {
            mal = anime.mal;
        }
    }
    find_title(metadata::cached_rows(root, id, mal, metadata::page(ep)), ep).or(streaming_name)
}

#[derive(Default)]
pub struct State {
    pub requested: bool,
    pub labels_requested: bool,
    pub labels_ready: bool,
    pub lookup: std::sync::Arc<metadata::Lookup>,
    pub pages: HashSet<(u64, u32)>,
    pub rows: HashMap<u32, Episode>,
    pub labels: Labels,
    pub scroll_to: Option<u32>,
    pub offset: i32,
}

impl State {
    pub fn merge(&mut self, rows: Vec<Episode>) {
        self.merge_rows(rows, true);
    }

    pub fn merge_fallback(&mut self, rows: Vec<Episode>) {
        self.merge_rows(rows, false);
    }

    fn merge_rows(&mut self, rows: Vec<Episode>, season_specific: bool) {
        for mut e in rows {
            if placeholder(&e.title) {
                e.title.clear();
            }
            if let Some(old) = self.rows.get_mut(&e.number) {
                if old.title.is_empty() || season_specific && !e.title.is_empty() {
                    old.title = e.title;
                }
                if old.thumbnail.is_empty() || season_specific && !e.thumbnail.is_empty() {
                    old.thumbnail = e.thumbnail;
                }
                old.filler |= e.filler;
            } else {
                self.rows.insert(e.number, e);
            }
        }
    }
    pub fn badge(&self, n: u32, offset: Option<i32>, original: bool) -> &'static str {
        if original {
            return "";
        }
        if offset.is_none() && self.labels.needs_mapping {
            return "";
        }
        if !self.labels.items.is_empty() {
            return match n
                .checked_add_signed(offset.unwrap_or_default())
                .and_then(|key| self.labels.items.get(&key))
            {
                Some(Kind::Filler) => "Filler",
                Some(Kind::Mixed) => "Mixed",
                _ => "",
            };
        }
        if self.labels_ready && self.rows.get(&n).is_some_and(|r| r.filler) {
            "Filler"
        } else {
            ""
        }
    }

    // Trackers store one consecutive count. The autoplay switch controls
    // playback only. A viewer can also pick the next episode by hand.
    pub fn credit_skipped_filler(&self, entry: &mut Entry, offset: Option<i32>) -> bool {
        if entry.anime.id == 0 || entry.anime.original || entry.anime.format == "MOVIE" {
            return false;
        }
        let before = entry.progress;
        while let Some(start) = entry.progress.checked_add(1) {
            let Some(&target) = entry.watched.range(start..).next() else {
                break;
            };
            // Require an actual TV completion after the gap, not a tracker
            // import, a reset, or a partial cut. Edits have their own guide.
            if entry.has_synced_progress() && !entry.local_pending.contains(&target)
                || target > entry.anime.episode_total().unwrap_or(100_000)
                || !entry.episode_updated.contains_key(&target)
                || entry.watched_at.get(&target).copied().unwrap_or(0) <= entry.count_updated
                || entry.manual.range(start..target).next().is_some()
                || !(start..target).all(|n| self.badge(n, offset, false) == "Filler")
            {
                break;
            }
            // Do not invent playback timestamps or watch time for skipped rows.
            entry.progress = target - 1;
            entry.advance_pending();
        }
        if before == entry.progress {
            return false;
        }
        entry.check_completion();
        true
    }
}

#[derive(Serialize, Deserialize)]
enum Kind {
    Canon,
    Filler,
    Mixed,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Labels {
    items: HashMap<u32, Kind>,
    pub needs_mapping: bool,
}
impl Labels {
    pub fn has_filler(&self) -> bool {
        self.items.values().any(|k| matches!(k, Kind::Filler))
    }
}

pub fn cached_labels(root: &Path, id: u64) -> Option<Labels> {
    let path = root.join("episodes").join(format!("labels-{id}.json"));
    if !fresh(&path, 86400) {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn labels(root: &Path, id: u64, mal: u64) -> Result<Labels> {
    use serde_json::Value;
    if let Some(cached) = cached_labels(root, id) {
        return Ok(cached);
    }
    let dir = root.join("episodes");
    let path = dir.join(format!("labels-{id}.json"));
    let get = |endpoint: &str| -> Result<Value> {
        let raw = fetch(
            &format!("https://anifillerpedia.wiki/api/v1/series{endpoint}"),
            None,
            &[],
        )?;
        serde_json::from_slice(&raw).map_err(|e| e.to_string())
    };
    let mut data = get(&format!("?anilist_id={id}"))?;
    if data["items"].as_array().is_some_and(Vec::is_empty) && mal > 0 {
        data = get(&format!("?mal_id={mal}"))?;
    }
    let rows = data["items"].as_array().ok_or("No series list")?;
    let mut labels = Labels::default();
    if let Some(row) = rows
        .iter()
        .find(|r| r["anilist_id"] == id)
        .or_else(|| rows.iter().find(|r| mal > 0 && r["mal_id"] == mal))
    {
        let provider = row["id"].as_u64().ok_or("Bad episode label ID")?;
        let series = get(&format!("/{provider}"))?;
        let data = get(&format!("/{provider}/episodes"))?;
        let rows = data
            .as_array()
            .or_else(|| data["items"].as_array())
            .ok_or("No episode labels")?;
        let total = series["anilist_episode_count"].as_u64().filter(|&n| n > 0);
        let previous = !series["previous_series"].is_null() && series["previous_series"] != false;
        let mut out_of_range = false;
        for item in rows {
            let Some(n) = item["episode_number"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
            else {
                continue;
            };
            if n == 0
                || item["series_id"]
                    .as_u64()
                    .is_some_and(|key| key != provider)
            {
                continue;
            }
            let kind = match item["status"].as_str() {
                Some("canon") => Kind::Canon,
                Some("mixed") => Kind::Mixed,
                Some("filler") => Kind::Filler,
                _ => continue,
            };
            out_of_range |= total.is_some_and(|count| u64::from(n) > count);
            // Conflicting labels can never authorize skipping an episode.
            labels
                .items
                .entry(n)
                .and_modify(|k| *k = Kind::Mixed)
                .or_insert(kind);
        }
        // A sequel can use its own numbering. Require the exact AniList ID
        // and a complete 1..=total mapping before using it without an offset.
        let complete =
            series["anilist_id"] == id && total == Some(labels.items.len() as u64) && !out_of_range;
        labels.needs_mapping = row["anilist_id"] != id || out_of_range || (previous && !complete);
    }
    if let Ok(bytes) = serde_json::to_vec(&labels) {
        let _ = fs::create_dir_all(dir);
        let _ = fs::write(path, bytes);
    }
    Ok(labels)
}
fn fresh(path: &Path, ttl: u64) -> bool {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < ttl)
}
fn placeholder(title: &str) -> bool {
    let text = title.trim().to_ascii_lowercase();
    matches!(text.as_str(), "" | "tba" | "tbd" | "untitled")
        || text
            .strip_prefix("episode")
            .is_some_and(|n| n.trim().parse::<u32>().is_ok())
}
impl Anime {
    pub fn row_count(&self) -> u32 {
        if self.episodes == 0 && self.format == "MOVIE" && self.airing_status == "FINISHED" {
            1
        } else {
            self.episodes.max(self.next_episode)
        }
    }
    pub fn upcoming(&self, n: u32, now: u64) -> bool {
        if self.next_episode > 0 {
            n > self.next_episode
                || n == self.next_episode && (self.next_airing == 0 || self.next_airing > now)
        } else {
            self.airing_status == "NOT_YET_RELEASED"
        }
    }
}

pub fn air_date(seconds: u64) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    if seconds == 0 {
        return None;
    }
    let ticks = seconds.checked_add(11644473600)?.checked_mul(10_000_000)?;
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // Windows uses 100 ns intervals since 1601. A null zone uses the user's time zone.
    if unsafe {
        FileTimeToSystemTime(&time, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
    } {
        return None;
    }
    let month = [
        "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .get(local.wMonth as usize)?;
    Some(format!("{month} {}", local.wDay))
}
