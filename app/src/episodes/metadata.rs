//! Episode metadata is display data only. Neither external episode numbers nor
//! provider IDs in this module are used to select account sync destinations.
use super::{Anime, Episode, Result, State, fetch, valid_title};
use crate::catalog;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path, sync::OnceLock};

const SIZE: u32 = 20;

pub fn page(n: u32) -> u32 {
    n.div_ceil(SIZE).max(1)
}

fn get(url: &str) -> Result<Value> {
    let bytes = fetch(url, None, &["--connect-timeout", "3", "--max-time", "9"])?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn load<T: Serialize + DeserializeOwned>(
    root: &Path,
    private: bool,
    key: &str,
    ttl: u64,
    read: impl FnOnce() -> Result<T>,
) -> Option<T> {
    if private {
        read()
    } else {
        catalog::cached(root, key, ttl, read)
    }
    .ok()
}

fn cached<T: DeserializeOwned>(root: &Path, key: &str) -> Option<T> {
    let path = root.join("catalog").join(format!("{key}.json"));
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn text(v: &Value) -> String {
    v.as_str()
        .and_then(valid_title)
        .unwrap_or_default()
        .replace('\x60', "'")
}

fn number(v: &Value) -> Option<u32> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .or_else(|| v.as_str()?.parse().ok())
}

fn key(id: u64, mal: u64) -> String {
    format!("episodes-v2-{id}-{mal}")
}

// The TV and MAL databases list the first three Steel Ball Run stages
// together. AniList has a separate entry after the first episode.
fn split(id: u64) -> bool {
    matches!(id, 190327 | 210482)
}

fn local_number(a: &Anime, n: u32) -> Option<u32> {
    let n = match a.id {
        190327 if n != 1 => return None,
        210482 if (2..=12).contains(&n) => n - 1,
        210482 => return None,
        _ => n,
    };
    (n > 0 && n <= a.episode_total().unwrap_or(100_000)).then_some(n)
}

#[derive(Clone, Serialize, Deserialize)]
struct Broadcast {
    season: u32,
    episode: u32,
    date: String,
    utc: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Mapping {
    rows: Vec<Episode>,
    broadcast: BTreeMap<u32, Broadcast>,
    imdb: String,
    tvdb: u64,
    mal: u64,
}

fn mapping(a: &Anime, previous: Option<&Mapping>) -> Result<Mapping> {
    let id = if a.id == 210482 { 190327 } else { a.id };
    let data = get(&format!("https://api.ani.zip/mappings?anilist_id={id}"))?;
    let map = &data["mappings"];
    let mal = map["mal_id"].as_u64().unwrap_or_default();
    let tvdb = map["thetvdb_id"].as_u64().unwrap_or_default();
    if map["anilist_id"] != id
        || a.mal != 0 && mal != 0 && a.mal != mal
        || split(a.id) && (mal != 61469 || tvdb != 262954)
    {
        return Err("Episode list does not match this anime.".into());
    }
    let mut result = Mapping {
        imdb: map["imdb_id"]
            .as_str()
            .filter(|s| {
                s.strip_prefix("tt").is_some_and(|n| {
                    (7..=10).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .unwrap_or_default()
            .to_owned(),
        mal,
        tvdb,
        ..Default::default()
    };
    for (key, e) in data["episodes"].as_object().ok_or("Missing episodes.")? {
        let Ok(raw) = key.parse::<u32>() else {
            continue;
        };
        let Some(n) = local_number(a, raw) else {
            continue;
        };
        let season = number(&e["seasonNumber"]).unwrap_or_default();
        let episode = number(&e["episodeNumber"]).unwrap_or_default();
        if key != &raw.to_string()
            || number(&e["episode"]) != Some(raw)
            || !e["tvdbShowId"].is_null() && e["tvdbShowId"] != tvdb
            || split(a.id) && (season != 6 || episode != raw)
        {
            continue;
        }
        result.broadcast.insert(
            n,
            Broadcast {
                season,
                episode,
                date: text(&e["airDate"]),
                utc: text(&e["airDateUtc"]),
            },
        );
        result.rows.push(Episode {
            number: n,
            title: text(&e["title"]["en"]),
            thumbnail: e["image"]
                .as_str()
                .filter(|s| s.starts_with("https://artworks.thetvdb.com/banners/"))
                .unwrap_or_default()
                .to_owned(),
            filler: false,
        });
    }
    if result.rows.is_empty() {
        return Err("No matching episodes.".into());
    }
    // Partial replies must not erase previews. Only reuse data for the
    // same series and broadcast, within the current season's bounds.
    if let Some(old) = previous.filter(|old| tvdb != 0 && tvdb == old.tvdb && mal == old.mal) {
        let mut rows = result
            .rows
            .drain(..)
            .map(|r| (r.number, r))
            .collect::<BTreeMap<_, _>>();
        for r in &old.rows {
            let n = r.number;
            if n == 0 || n > a.episode_total().unwrap_or(100_000) {
                continue;
            }
            let Some(b) = old.broadcast.get(&n) else {
                continue;
            };
            if let Some(row) = rows.get_mut(&n) {
                let current = &result.broadcast[&n];
                if current.season == b.season && current.episode == b.episode {
                    if row.title.is_empty() {
                        row.title.clone_from(&r.title);
                    }
                    if row.thumbnail.is_empty() {
                        row.thumbnail.clone_from(&r.thumbnail);
                    }
                }
            } else {
                rows.insert(n, r.clone());
                result.broadcast.insert(n, b.clone());
            }
        }
        result.rows = rows.into_values().collect();
    }
    Ok(result)
}

#[derive(Serialize, Deserialize)]
struct Kitsu {
    id: u64,
    synopsis: String,
    cover: String,
}

fn kitsu(a: &Anime, mal: u64) -> Result<Kitsu> {
    let data = get(&format!(
        "https://kitsu.io/api/edge/mappings?filter[externalSite]=myanimelist/anime&filter[externalId]={mal}&include=item"
    ))?;
    let mut ids = data["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["relationships"]["item"]["data"]["type"] == "anime"
                && m["attributes"]["externalSite"] == "myanimelist/anime"
                && number(&m["attributes"]["externalId"]).map(u64::from) == Some(mal)
        })
        .filter_map(|m| {
            m["relationships"]["item"]["data"]["id"]
                .as_str()?
                .parse::<u64>()
                .ok()
        });
    let id = ids.next().ok_or("No episode mapping.")?;
    if ids.next().is_some()
        || (mal == 61469 || split(a.id)) && (!split(a.id) || mal != 61469 || id != 49847)
    {
        return Err("Ambiguous episode mapping.".into());
    }
    let item = data["included"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|v| v["type"] == "anime" && number(&v["id"]).map(u64::from) == Some(id))
        .ok_or("Missing anime details.")?;
    let info = &item["attributes"];
    let count = number(&info["episodeCount"]);
    if split(a.id) && count != Some(12)
        || !split(a.id) && a.episode_total().zip(count).is_some_and(|(n, m)| n != m)
    {
        return Err("Episode count does not match this season.".into());
    }
    Ok(Kitsu {
        id,
        synopsis: if split(a.id) {
            String::new()
        } else {
            text(&info["synopsis"])
        },
        cover: text(&info["posterImage"]["large"]),
    })
}

fn kitsu_rows(a: &Anime, id: u64, p: u32) -> Result<Vec<Episode>> {
    let offset = (p - 1) * SIZE;
    let data = get(&format!(
        "https://kitsu.io/api/edge/anime/{id}/episodes?page[limit]={SIZE}&page[offset]={offset}&sort=number"
    ))?;
    let mut rows = vec![];
    for item in data["data"].as_array().ok_or("Missing episode list.")? {
        let e = &item["attributes"];
        let Some(n) = number(&e["number"]).and_then(|n| local_number(a, n)) else {
            continue;
        };
        if page(n) != p {
            continue;
        }
        let title = [
            &e["titles"]["en_us"],
            &e["titles"]["en"],
            &e["canonicalTitle"],
        ]
        .into_iter()
        .map(text)
        .find(|s| !s.is_empty())
        .unwrap_or_default();
        rows.push(Episode {
            number: n,
            title,
            thumbnail: text(&e["thumbnail"]["original"]),
            filler: e["filler"].as_bool().unwrap_or(false),
        });
    }
    if rows.is_empty() {
        return Err("No matching episodes.".into());
    }
    Ok(rows)
}

#[derive(Default, Serialize, Deserialize)]
pub struct Data {
    pub rows: Vec<Episode>,
    pub description: String,
    pub cover: String,
    pub aired: u32,
}

// Cinemeta groups several anime seasons under one IMDb ID. A title search or
// a local episode number alone would silently select the wrong season.
fn cinemeta(a: &Anime, map: &Mapping) -> Result<Data> {
    let movie = a.format == "MOVIE";
    let kind = if movie { "movie" } else { "series" };
    let imdb = &map.imdb;
    let data = get(&format!(
        "https://v3-cinemeta.strem.io/meta/{kind}/{imdb}.json"
    ))?;
    let meta = &data["meta"];
    if meta["imdb_id"] != imdb.as_str()
        || meta["type"] != kind
        || map.tvdb != 0 && !meta["tvdb_id"].is_null() && meta["tvdb_id"] != map.tvdb
    {
        return Err("Unrelated Cinemeta result.".into());
    }
    let mut result = Data::default();
    if movie {
        result.description = text(&meta["description"]);
        result.cover = text(&meta["poster"]);
        return Ok(result);
    }
    let mut by_number = BTreeMap::new();
    for v in meta["videos"].as_array().into_iter().flatten() {
        if let (Some(s), Some(e)) = (number(&v["season"]), number(&v["episode"]))
            && s > 0
            && e > 0
            && v["id"] == format!("{imdb}:{s}:{e}")
        {
            by_number.insert((s, e), v);
        }
    }
    for (&n, b) in &map.broadcast {
        let Some(v) = by_number.get(&(b.season, b.episode)) else {
            continue;
        };
        let Some(date) = v["released"].as_str().and_then(|d| d.get(..10)) else {
            continue;
        };
        if date != b.date && b.utc.get(..10) != Some(date) {
            continue;
        }
        let title = text(&v["name"]);
        result.rows.push(Episode {
            number: n,
            title: if title.is_empty() {
                text(&v["title"])
            } else {
                title
            },
            thumbnail: v["thumbnail"]
                .as_str()
                .filter(|s| s.starts_with("https://episodes.metahub.space/"))
                .unwrap_or_default()
                .to_owned(),
            filler: false,
        });
    }
    if result.rows.is_empty() {
        return Err("No verified broadcasts.".into());
    }
    Ok(result)
}

fn aired(map: &Mapping) -> u32 {
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemTime(&mut now);
    }
    let utc = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    map.broadcast
        .iter()
        .rev()
        .find_map(|(&n, b)| {
            (b.utc.len() == 20 && b.utc.ends_with('Z') && b.utc <= utc).then_some(n)
        })
        .unwrap_or_default()
}

// The list and player share one lookup per selected title, even if several
// pages are visible. Only missing fields need another provider.
#[derive(Default)]
pub struct Lookup {
    mapping: OnceLock<Option<Mapping>>,
    kitsu: OnceLock<Option<Kitsu>>,
    cine: OnceLock<Option<Data>>,
}

impl Lookup {
    pub fn load(
        &self,
        root: &Path,
        a: &Anime,
        p: u32,
        private: bool,
        mut early: impl FnMut(Data),
    ) -> Data {
        if a.id == 0 || !(1..=5000).contains(&p) {
            return Data::default();
        }
        let key = key(a.id, a.mal);
        let ttl = if a.episode_total().is_some() {
            7 * 86400
        } else {
            3600
        };
        // Only read a separate preview when a refresh may need the network.
        // A fresh map is decoded once for all visible pages of this title.
        if !private
            && self.mapping.get().is_none()
            && !super::fresh(&root.join("catalog").join(format!("{key}.json")), ttl)
        {
            let rows = cached_rows(root, a.id, a.mal, p);
            if !rows.is_empty() {
                early(Data {
                    rows,
                    ..Default::default()
                });
            }
        }
        let map = self
            .mapping
            .get_or_init(|| {
                if private {
                    mapping(a, None)
                } else {
                    catalog::cached_with_previous(root, &key, ttl, |old| mapping(a, old))
                }
                .ok()
            })
            .as_ref();
        let mut result = Data::default();
        let mut rows = State::default();
        let filter = |all: &[Episode]| {
            all.iter()
                .filter(|e| page(e.number) == p)
                .cloned()
                .collect::<Vec<_>>()
        };
        if let Some(info) = map {
            result.aired = aired(info);
            rows.merge(filter(&info.rows));
        }
        let start = (p - 1) * SIZE + 1;
        let end = a
            .episode_total()
            .unwrap_or_else(|| a.episodes.max(result.aired).max(start))
            .min(p * SIZE);
        let incomplete = |rows: &State| {
            (start..=end).any(|n| {
                rows.rows
                    .get(&n)
                    .is_none_or(|r| r.title.is_empty() || r.thumbnail.is_empty())
            })
        };
        let description = a.description.is_empty();
        let mal = if a.mal != 0 {
            a.mal
        } else if split(a.id) {
            61469
        } else {
            map.map_or(0, |m| m.mal)
        };
        if (incomplete(&rows) || description) && mal != 0 {
            if !rows.rows.is_empty() {
                early(Data {
                    rows: rows.rows.values().cloned().collect(),
                    aired: result.aired,
                    ..Default::default()
                });
            }
            if let Some(k) = self.kitsu.get_or_init(|| {
                load(
                    root,
                    private,
                    &format!("kitsu-{}-{}", a.id, a.mal),
                    ttl,
                    || kitsu(a, mal),
                )
            }) {
                result.description = k.synopsis.clone();
                result.cover = k.cover.clone();
                if incomplete(&rows)
                    && let Some(extra) = load(
                        root,
                        private,
                        &format!("kitsu-{}-{}-{p}", a.id, k.id),
                        ttl,
                        || kitsu_rows(a, k.id, p),
                    )
                {
                    rows.merge_fallback(extra);
                }
            }
        }
        if let Some(info) = map
            && !info.imdb.is_empty()
            && (if a.format == "MOVIE" {
                description && result.description.is_empty()
            } else {
                incomplete(&rows)
                    && info
                        .broadcast
                        .iter()
                        .any(|(&n, b)| page(n) == p && b.season != 0 && b.episode != 0)
            })
            && let Some(extra) = self.cine.get_or_init(|| {
                load(root, private, &format!("{key}-{}", info.imdb), ttl, || {
                    cinemeta(a, info)
                })
            })
        {
            rows.merge_fallback(filter(&extra.rows));
            if result.description.is_empty() {
                result.description = extra.description.clone();
            }
            if result.cover.is_empty() {
                result.cover = extra.cover.clone();
            }
        }
        result.rows = rows.rows.into_values().collect();
        result
    }
}

pub fn cached_rows(root: &Path, id: u64, mal: u64, p: u32) -> Vec<Episode> {
    let key = key(id, mal);
    let mut rows = State::default();
    let mut add = |all: Vec<Episode>| {
        rows.merge_fallback(all.into_iter().filter(|e| page(e.number) == p).collect())
    };
    let mut map = cached::<Mapping>(root, &key);
    if let Some(m) = &mut map {
        add(std::mem::take(&mut m.rows));
    }
    if let Some(k) = cached::<Kitsu>(root, &format!("kitsu-{id}-{mal}"))
        && let Some(extra) = cached(root, &format!("kitsu-{id}-{}-{p}", k.id))
    {
        add(extra);
    }
    if let Some(m) = map
        && !m.imdb.is_empty()
        && let Some(extra) = cached::<Data>(root, &format!("{key}-{}", m.imdb))
    {
        add(extra.rows);
    }
    // Previous builds cached 100 episodes at a time. A shared MAL ID is not
    // sufficient evidence to restore names for a split season.
    if !split(id) && mal != 0 && mal != 61469 {
        if let Some(old) = cached(root, &format!("artwork-{id}-{mal}")) {
            add(old);
        }
        let old_page = ((p - 1) * SIZE + 1).div_ceil(100);
        for suffix in ["", "-images"] {
            let path = root
                .join("episodes")
                .join(format!("{mal}-{old_page}{suffix}.json"));
            if let Ok(b) = fs::read(path)
                && let Ok(old) = serde_json::from_slice(&b)
            {
                add(old);
            }
        }
    }
    rows.rows.into_values().collect()
}

// Index filenames once on the search worker. Never request metadata for
// the titles in a profile as a side effect of searching for a word.
#[derive(Default)]
pub struct SearchCache {
    files: std::collections::HashSet<String>,
    kitsu: BTreeMap<(u64, u64), Vec<u32>>,
    old: BTreeMap<u64, Vec<std::path::PathBuf>>,
}
impl SearchCache {
    pub fn scan(root: &Path) -> Self {
        let mut index = Self::default();
        for file in fs::read_dir(root.join("catalog"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name();
            let Some(key) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
                continue;
            };
            if let Some(s) = key.strip_prefix("kitsu-") {
                let mut fields = s.split('-');
                if let (Some(id), Some(series), Some(p), None) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                {
                    if let (Ok(id), Ok(series), Ok(p)) = (id.parse(), series.parse(), p.parse()) {
                        index.kitsu.entry((id, series)).or_default().push(p);
                    }
                    continue;
                }
            } else if !key.starts_with("episodes-v2-") && !key.starts_with("artwork-") {
                continue;
            }
            index.files.insert(key.to_owned());
        }
        for file in fs::read_dir(root.join("episodes"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name();
            let Some((id, page)) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.split_once('-'))
            else {
                continue;
            };
            if let Ok(mal) = id.parse()
                && page.trim_end_matches("-images").parse::<u32>().is_ok()
            {
                index.old.entry(mal).or_default().push(file.path());
            }
        }
        index
    }
    pub fn rows(&self, root: &Path, id: u64, mal: u64) -> Vec<Episode> {
        let key = key(id, mal);
        let mut state = State::default();
        let mut map = self
            .files
            .contains(&key)
            .then(|| cached::<Mapping>(root, &key))
            .flatten();
        if let Some(m) = map.as_mut() {
            state.merge(std::mem::take(&mut m.rows))
        }
        let k = format!("kitsu-{id}-{mal}");
        if self.files.contains(&k)
            && let Some(k) = cached::<Kitsu>(root, &k)
            && let Some(pages) = self.kitsu.get(&(id, k.id))
        {
            for p in pages {
                if let Some(extra) = cached(root, &format!("kitsu-{id}-{}-{p}", k.id)) {
                    state.merge_fallback(extra)
                }
            }
        }
        if let Some(m) = map
            && !m.imdb.is_empty()
            && let Some(extra) = cached::<Data>(root, &format!("{key}-{}", m.imdb))
        {
            state.merge_fallback(extra.rows)
        }
        if !split(id) && mal != 0 && mal != 61469 {
            let art = format!("artwork-{id}-{mal}");
            if self.files.contains(&art)
                && let Some(extra) = cached(root, &art)
            {
                state.merge_fallback(extra)
            }
            if let Some(paths) = self.old.get(&mal) {
                for path in paths {
                    if let Ok(bytes) = fs::read(path)
                        && let Ok(rows) = serde_json::from_slice(&bytes)
                    {
                        state.merge_fallback(rows)
                    }
                }
            }
        }
        let mut rows = state.rows.into_values().collect::<Vec<_>>();
        rows.sort_by_key(|r| r.number);
        rows
    }
}
