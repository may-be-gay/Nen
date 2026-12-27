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
    #[serde(rename = "mal_id")]
    pub number: u32,
    pub title: String,
    pub filler: bool,
    #[serde(default)]
    pub thumbnail: String,
}
pub fn page(root: &Path, mal: u64, page: u32) -> Result<Vec<Episode>> {
    let dir = root.join("episodes");
    let cache = dir.join(format!("{mal}-{page}.json"));
    let cached = fs::read(&cache)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Episode>>(&bytes).ok())
        .filter(|rows| !rows.is_empty());
    // Published episode names rarely change. Recheck an incomplete final page
    // sooner so newly released episodes can appear.
    if let Some(rows) = &cached
        && fresh(&cache, if rows.len() >= 100 { 7 * 86400 } else { 3600 })
    {
        return Ok(rows.clone());
    }

    #[derive(Deserialize)]
    struct Response {
        data: Vec<Episode>,
    }

    let jikan = || -> Result<Response> {
        let raw = fetch(
            &format!("https://api.jikan.moe/v4/anime/{mal}/episodes?page={page}"),
            None,
            &[],
        )?;
        serde_json::from_slice(&raw).map_err(|e| e.to_string())
    };
    let rows = match jikan() {
        Ok(r) => r.data,
        Err(_) => return cached.map_or_else(|| thumbnails(root, mal, page), Ok),
    };
    if !rows.is_empty() {
        let _ = fs::create_dir_all(&dir);
        if let Ok(bytes) = serde_json::to_vec(&rows) {
            let _ = fs::write(&cache, bytes);
        }
    }
    Ok(rows)
}
pub fn thumbnails(root: &Path, mal: u64, page: u32) -> Result<Vec<Episode>> {
    let dir = root.join("episodes");
    let path = dir.join(format!("{mal}-{page}-images.json"));
    if fresh(&path, 7 * 86400)
        && let Ok(bytes) = fs::read(&path)
        && let Ok(rows) = serde_json::from_slice(&bytes)
    {
        return Ok(rows);
    }
    let rows = kitsu(mal, page).or_else(|e| {
        fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or(e)
    })?;
    if rows.iter().any(|e| !e.thumbnail.is_empty())
        && let Ok(bytes) = serde_json::to_vec(&rows)
    {
        let _ = fs::create_dir_all(dir);
        let _ = fs::write(path, bytes);
    }
    Ok(rows)
}
fn kitsu(mal: u64, page: u32) -> Result<Vec<Episode>> {
    use serde_json::Value;
    let get = |url: String| -> Result<Value> {
        serde_json::from_slice(&fetch(&url, None, &[])?).map_err(|e| e.to_string())
    };
    let mappings = get(format!(
        "https://kitsu.io/api/edge/mappings?filter[externalSite]=myanimelist/anime&filter[externalId]={mal}&include=item"
    ))?;
    let mut ids = mappings["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["relationships"]["item"]["data"]["type"] == "anime"
                && m["attributes"]["externalSite"] == "myanimelist/anime"
                && (m["attributes"]["externalId"] == mal
                    || m["attributes"]["externalId"]
                        .as_str()
                        .and_then(|n| n.parse::<u64>().ok())
                        == Some(mal))
        })
        .filter_map(|m| {
            m["relationships"]["item"]["data"]["id"]
                .as_str()?
                .parse::<u64>()
                .ok()
        });
    let id = ids.next().ok_or("No episode mapping available")?;
    if ids.next().is_some() {
        return Err("Ambiguous episode mapping".into());
    }
    let mut rows = vec![];
    for off in (0..100).step_by(20) {
        let offset = (page - 1) * 100 + off;
        let data = get(format!(
            "https://kitsu.io/api/edge/anime/{id}/episodes?page[limit]=20&page[offset]={offset}&sort=number"
        ))?;
        for row in data["data"].as_array().ok_or("Missing episode list")? {
            let a = &row["attributes"];
            if let (Some(n), title) = (
                a["number"].as_u64(),
                a["titles"]["en_us"]
                    .as_str()
                    .or_else(|| a["titles"]["en"].as_str())
                    .or_else(|| a["canonicalTitle"].as_str())
                    .unwrap_or_default(),
            ) {
                rows.push(Episode {
                    number: n as u32,
                    title: title.into(),
                    thumbnail: a["thumbnail"]["original"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    filler: a["filler"].as_bool().unwrap_or(false),
                });
            }
        }
        if data["links"]["next"].is_null() {
            break;
        }
    }
    Ok(rows)
}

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
    entry.episode_titles.insert(ep, title.to_owned());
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
    let path = root
        .join("catalog")
        .join(format!("media-{id}-{adult}.json"));
    if let Ok(bytes) = fs::read(path)
        && let Ok((anime, rows)) = serde_json::from_slice::<(Anime, Vec<Episode>)>(&bytes)
        && anime.id == id
    {
        if fits_title(&anime, &rows)
            && let Some(title) = find_title(rows, ep)
        {
            return Some(title);
        }
        if mal == 0 {
            mal = anime.mal;
        }
    }
    if mal == 0 {
        return None;
    }
    let page = ep.div_ceil(100);
    ["", "-images"].into_iter().find_map(|suffix| {
        let path = root
            .join("episodes")
            .join(format!("{mal}-{page}{suffix}.json"));
        find_title(serde_json::from_slice(&fs::read(path).ok()?).ok()?, ep)
    })
}

#[derive(Default)]
pub struct State {
    pub requested: bool,
    pub labels_requested: bool,
    pub pages: HashSet<(u64, u32, bool)>,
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
        if !self.labels.items.is_empty() {
            if offset.is_none() && self.labels.needs_mapping {
                return "";
            }
            return match n
                .checked_add_signed(offset.unwrap_or_default())
                .and_then(|key| self.labels.items.get(&key))
            {
                Some(Kind::Filler) => "Filler",
                Some(Kind::Mixed) => "Mixed",
                _ => "",
            };
        }
        if self.rows.get(&n).is_some_and(|r| r.filler) {
            "Filler"
        } else {
            ""
        }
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

pub fn labels(root: &Path, id: u64, mal: u64) -> Result<Labels> {
    use serde_json::Value;
    let dir = root.join("episodes");
    let path = dir.join(format!("labels-{id}.json"));
    if fresh(&path, 86400)
        && let Ok(data) = fs::read(&path)
        && let Ok(cached) = serde_json::from_slice(&data)
    {
        return Ok(cached);
    }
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
        labels.needs_mapping = row["anilist_id"] != id
            || !series["previous_series"].is_null() && series["previous_series"] != false;
        for item in rows {
            let Some(n) = item["episode_number"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
            else {
                continue;
            };
            let kind = match item["status"].as_str() {
                Some("canon") => Kind::Canon,
                Some("mixed") => Kind::Mixed,
                Some("filler") => Kind::Filler,
                _ => continue,
            };
            if series["anilist_episode_count"]
                .as_u64()
                .is_some_and(|count| count > 0 && count < u64::from(n))
            {
                labels.needs_mapping = true;
            }
            labels.items.insert(n, kind);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_titles_are_specific_to_the_show_and_episode_page() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("episodes")).unwrap();
        fs::write(
            root.join("episodes/21-2.json"),
            br#"[{"mal_id":101,"title":"Episode 101","filler":false}]"#,
        )
        .unwrap();
        fs::write(
            root.join("episodes/21-2-images.json"),
            br#"[{"mal_id":101,"title":"The call","filler":false}]"#,
        )
        .unwrap();
        assert_eq!(
            cached_title(root, 21, 21, 101, false).as_deref(),
            Some("The call")
        );
        assert_eq!(cached_title(root, 21, 21, 102, false), None);
        assert_eq!(cached_title(root, 22, 22, 101, false), None);
    }

    #[test]
    fn unrelated_playlists_and_cached_names_cannot_replace_a_season_list() {
        let mut series = Anime {
            episodes: 23,
            total_known: true,
            airing_status: "FINISHED".into(),
            related: vec![("PREQUEL".into(), Anime::default())],
            ..Default::default()
        };
        let playlist = |n: u32| {
            (1..=n)
                .map(|number| Episode {
                    number,
                    title: format!("Earlier season {number}"),
                    thumbnail: String::new(),
                    filler: false,
                })
                .collect::<Vec<_>>()
        };
        assert!(!fits_title(&series, &playlist(24)));
        assert!(!fits_title(&series, &playlist(13)));
        assert!(fits_title(&series, &playlist(23)));
        series.episodes = 102;
        assert!(!fits_title(&series, &playlist(175)));
        series.related.clear();
        assert!(fits_title(&series, &playlist(13)));
        let mut primary = playlist(1);
        primary[0].title = "Local season premiere".into();
        let mut state = State::default();
        state.merge_fallback(playlist(1));
        state.merge(primary);
        state.merge_fallback(playlist(1));
        assert_eq!(state.rows[&1].title, "Local season premiere");
    }
    #[test]
    fn streamed_metadata_does_not_erase_names_or_filler() {
        let mut state = State::default();
        state.merge(streaming(&serde_json::json!({"streamingEpisodes":[{"title":"Episode 12 - TBA","thumbnail":"poster"}]})));
        state.merge(vec![Episode {
            number: 12,
            title: "The day".into(),
            thumbnail: String::new(),
            filler: true,
        }]);
        assert_eq!(state.rows[&12].title, "The day");
        assert_eq!(state.rows[&12].thumbnail, "poster");
        assert_eq!(state.badge(12, None, false), "Filler");
        state.labels.needs_mapping = true;
        state.labels.items.insert(24, Kind::Mixed);
        assert_eq!(state.badge(12, None, false), "");
        assert_eq!(state.badge(12, Some(12), false), "Mixed");
        assert_eq!(state.badge(12, Some(12), true), "");
    }
    #[test]
    fn release_boundary_and_unknown_movie_count() {
        let a = Anime {
            episodes: 12,
            next_episode: 3,
            next_airing: 12345,
            ..Default::default()
        };
        assert!(!a.upcoming(2, 10000));
        assert!(a.upcoming(3, 12344));
        assert!(!a.upcoming(3, 12345));
        assert!(a.upcoming(4, 12345));
        let movie = Anime {
            format: "MOVIE".into(),
            airing_status: "FINISHED".into(),
            ..Default::default()
        };
        assert_eq!(movie.row_count(), 1);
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
