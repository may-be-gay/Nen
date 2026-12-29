//! Public search fallback. No profile, account or search data goes to the mirror.
use super::{Anime, Filters, Page, Result, calendar, fetch};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

const MANIFEST: &str = "https://nen.crygup.com/catalog/v1.json";
const DOWNLOAD: &str = "https://nen.crygup.com/catalog/v1.json.gz";
pub const FILE: &str = "nen-v1.json.gz";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_JSON: u64 = 32 * 1024 * 1024;
const DAY: Duration = Duration::from_secs(86400);

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    date: String,
    titles: usize,
    bytes: usize,
    sha256: String,
}

#[derive(Deserialize)]
struct Title {
    id: u64,
    #[serde(default)]
    previous: u64,
    mal: u64,
    title: String,
    aliases: Vec<String>,
    format: String,
    status: String,
    year: u32,
    season: String,
    episodes: u32,
    adult: bool,
    score: u32,
    cover: String,
    genres: Vec<String>,
    tags: Vec<usize>,
    #[serde(skip)]
    search: String,
}

#[derive(Deserialize)]
struct Index {
    version: u32,
    date: String,
    titles: usize,
    tags: Vec<String>,
    entries: Vec<Title>,
    #[serde(skip)]
    by_id: HashMap<u64, usize>,
    #[serde(skip)]
    links: HashMap<u64, (&'static str, usize)>,
}

fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn keywords(title: &str, aliases: &[String]) -> String {
    let mut text = normalized(title);
    for alias in aliases {
        text.push('\0');
        text.push_str(&normalized(alias));
    }
    text
}

fn relevance(names: &str, q: &str) -> Option<u8> {
    if q.is_empty() {
        return Some(0);
    }
    if !names.contains(q) {
        return None;
    }
    let mut best = 4;
    for (i, name) in names.split('\0').enumerate() {
        if name == q {
            return Some((i != 0) as u8);
        }
        if name.starts_with(q) {
            best = best.min(if i == 0 { 2 } else { 3 });
        }
    }
    Some(best)
}

fn matches(
    f: &Filters,
    year: u32,
    season: &str,
    format: &str,
    status: &str,
    genres: &[String],
) -> bool {
    (f.year.is_empty() || f.year.parse::<u32>().ok() == Some(year))
        && (f.season.is_empty() || f.season == season)
        && (f.format.is_empty() || f.format == format)
        && (f.status.is_empty() || f.status == status)
        && (f.genre.is_empty() || genres.iter().any(|g| g.eq_ignore_ascii_case(&f.genre)))
}

impl Title {
    fn anime(&self) -> Anime {
        Anime {
            id: self.id,
            mal: self.mal,
            title: self.title.clone(),
            aliases: self.aliases.clone(),
            format: self.format.clone(),
            year: self.year,
            airing_status: self.status.clone(),
            episodes: self.episodes,
            total_known: self.status == "FINISHED" && self.episodes > 0,
            adult: self.adult,
            genres: self.genres.clone(),
            score: self.score,
            cover: self.cover.clone(),
            catalog_only: true,
            ..Default::default()
        }
    }
}

impl Index {
    fn anime(&self, title: &Title, adult: bool) -> Anime {
        let mut a = title.anime();
        if let Some(&(kind, i)) = self.links.get(&title.id)
            && (adult || !self.entries[i].adult)
        {
            a.related.push((kind.into(), self.entries[i].anime()));
        }
        a
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let mut data = Vec::new();
        GzDecoder::new(bytes)
            .take(MAX_JSON + 1)
            .read_to_end(&mut data)
            .ok()?;
        if data.len() as u64 > MAX_JSON {
            return None;
        }
        let mut index: Self = serde_json::from_slice(&data).ok()?;
        if index.version != 1
            || !(18_000..=100_000).contains(&index.titles)
            || index.titles != index.entries.len()
            || index.date.len() != 10
            || index.tags.len() > 2048
        {
            return None;
        }
        for (i, r) in index.entries.iter_mut().enumerate() {
            if r.id == 0
                || r.id > i32::MAX as u64
                || index.by_id.insert(r.id, i).is_some()
                || r.mal > i32::MAX as u64
                || r.title.trim().is_empty()
                || r.title.len() > 1200
                || r.aliases.len() > 80
                || r.aliases.iter().any(|a| a.len() > 1200)
                || r.tags.iter().any(|&i| i >= index.tags.len())
                || r.episodes > 100_000
                || r.score > 100
                || !matches!(
                    r.format.as_str(),
                    "TV" | "TV_SHORT" | "MOVIE" | "SPECIAL" | "ONA" | "OVA"
                )
            {
                return None;
            }
            r.search = keywords(&r.title, &r.aliases);
        }
        for (i, r) in index.entries.iter().enumerate() {
            if r.previous == 0 {
                continue;
            }
            let &j = index.by_id.get(&r.previous)?;
            let prev = &index.entries[j];
            if i == j
                || prev.format != r.format
                || prev.episodes == 0
                || prev.year > r.year
                || index.links.contains_key(&r.id)
                || index.links.contains_key(&prev.id)
            {
                return None;
            }
            index.links.insert(r.id, ("PREQUEL", j));
            index.links.insert(prev.id, ("SEQUEL", i));
        }
        Some(index)
    }
}

// The normal online path only checks a small manifest once a day. Decode on
// a changed download or when the first local search actually needs the data.
#[derive(Clone)]
pub struct Store {
    path: Arc<PathBuf>,
    index: Arc<Mutex<Option<Arc<Index>>>>,
    refresh: Arc<Mutex<Option<Instant>>>,
}

impl Store {
    pub fn new(root: &Path) -> Self {
        Self {
            path: Arc::new(root.join("catalog").join(FILE)),
            index: Default::default(),
            refresh: Default::default(),
        }
    }

    fn disk(&self) -> Option<Vec<u8>> {
        let meta = self.path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
            return None;
        }
        fs::read(&*self.path).ok()
    }

    pub fn refresh(&self) {
        self.refresh_index(false);
    }

    fn refresh_index(&self, required: bool) {
        // Readers can keep searching the last index during an update.
        let mut attempted = self.refresh.lock().unwrap_or_else(|e| e.into_inner());
        if !required
            && self
                .path
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d < DAY)
        {
            return;
        }
        if attempted.is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
            return;
        }
        *attempted = Some(Instant::now());
        if let Some(index) = self.update() {
            let mut active = self.index.lock().unwrap_or_else(|e| e.into_inner());
            if required || active.is_some() {
                *active = Some(Arc::new(index));
            }
        }
    }

    fn update(&self) -> Option<Index> {
        let manifest: Manifest = serde_json::from_slice(
            &fetch(
                MANIFEST,
                None,
                &["--max-filesize", "4096", "--max-time", "5"],
            )
            .ok()?,
        )
        .ok()?;
        if manifest.version != 1 || !(1..=MAX_BYTES).contains(&manifest.bytes) {
            return None;
        }
        let valid = |bytes: &[u8]| {
            bytes.len() == manifest.bytes
                && Sha256::digest(bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
                    == manifest.sha256
        };
        if self.disk().is_some_and(|b| valid(&b)) {
            let _ = fs::File::options()
                .write(true)
                .open(&*self.path)
                .and_then(|f| f.set_modified(SystemTime::now()));
            return None;
        }
        let bytes = fetch(
            DOWNLOAD,
            None,
            &[
                "--max-filesize",
                &manifest.bytes.to_string(),
                "--max-time",
                "15",
            ],
        )
        .ok()?;
        if !valid(&bytes) {
            return None;
        }
        let index = Index::decode(&bytes)?;
        if index.titles != manifest.titles || index.date != manifest.date {
            return None;
        }
        let dir = self.path.parent()?;
        fs::create_dir_all(dir).ok()?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).ok()?;
        tmp.write_all(&bytes).ok()?;
        tmp.persist(&*self.path).ok()?;
        Some(index)
    }

    fn read(&self) -> Option<Arc<Index>> {
        let mut active = self.index.lock().unwrap_or_else(|e| e.into_inner());
        if active.is_none() {
            *active = self.disk().and_then(|b| Index::decode(&b)).map(Arc::new);
        }
        active.clone()
    }

    fn get(&self) -> Option<Arc<Index>> {
        self.read().or_else(|| {
            self.refresh_index(true);
            self.read()
        })
    }

    pub fn options(&self) -> Result<(Vec<String>, Vec<String>)> {
        let index = self.get().ok_or("No local catalog available.")?;
        let genres: BTreeSet<_> = index
            .entries
            .iter()
            .flat_map(|t| t.genres.iter().cloned())
            .collect();
        Ok((genres.into_iter().collect(), index.tags.clone()))
    }

    pub fn title(&self, id: u64, adult: bool) -> Option<Anime> {
        let index = self.get()?;
        let t = &index.entries[*index.by_id.get(&id)?];
        (adult || !t.adult).then(|| index.anime(t, adult))
    }

    // List imports and search suggestions can lack the relation that tells
    // the player where the second part of a season starts.
    pub fn details(&self, card: &Anime, adult: bool) -> Option<Anime> {
        let fallback = self.title(card.id, adult)?;
        if card.catalog_only {
            return (card.related.is_empty() && !fallback.related.is_empty()).then_some(fallback);
        }
        if card.title.is_empty() {
            return Some(fallback);
        }
        if !fallback.matches_official(card) {
            return None;
        }
        if card.row_count() == 0 || card.format.is_empty() {
            return Some(fallback);
        }
        if fallback.related.is_empty() || !card.related.is_empty() {
            return None;
        }
        let mut combined = card.clone();
        combined.related = fallback.related;
        combined.catalog_only = true;
        Some(combined)
    }

    pub fn shelf(&self, name: &str, page: u32, adult: bool) -> Result<Vec<Anime>> {
        let filters = Filters {
            adult,
            genre: if name == "Trending" {
                String::new()
            } else {
                name.into()
            },
            ..Default::default()
        };
        Ok(self.page(filters, "", page, 45, &[])?.into_parts(page).0)
    }

    // Only materialize full Anime objects for the current page. Library entries
    // take precedence over a less recent public snapshot of the same ID.
    pub fn page(
        &self,
        mut f: Filters,
        query: &str,
        page: u32,
        size: u32,
        library: &[Anime],
    ) -> Result<Page> {
        let size = size.clamp(1, 100);
        let page = page.clamp(1, 100);
        let index = self.get();
        if index.is_none() && library.is_empty() {
            return Err("No local catalog available.".into());
        }
        if f.this_season {
            let (year, season) = calendar();
            if f.year.is_empty() {
                f.year = year.to_string();
            }
            if f.season.is_empty() {
                f.season = season.to_owned();
            }
        }
        let q = normalized(query);
        let mut hits = Vec::new();
        let mut known = HashMap::new();
        if !query.is_empty() && q.is_empty() {
            return Ok(Page::Legacy(vec![]));
        }
        if let Some(data) = &index {
            let tag = data
                .tags
                .iter()
                .position(|s| s.eq_ignore_ascii_case(&f.tag));
            for title in &data.entries {
                if !f.adult && title.adult
                    || !f.tag.is_empty() && !tag.is_some_and(|i| title.tags.contains(&i))
                    || !matches(
                        &f,
                        title.year,
                        &title.season,
                        &title.format,
                        &title.status,
                        &title.genres,
                    )
                {
                    continue;
                }
                if let Some(rank) = relevance(&title.search, &q) {
                    if !library.is_empty() {
                        known.insert(title.id, hits.len());
                    }
                    hits.push((rank, Some(title), None));
                }
            }
        }
        for a in library {
            if a.id == 0 || (!f.adult && (a.adult || a.genres.iter().any(|g| g == "Ecchi"))) {
                continue;
            }
            let rank = relevance(&keywords(&a.title, &a.aliases), &q);
            if let Some(&i) = known.get(&a.id) {
                if let Some(better) = rank {
                    hits[i].0 = hits[i].0.min(better);
                }
                hits[i].2 = Some(a);
            } else if let Some(rank) = rank
                && f.tag.is_empty()
                && matches(&f, a.year, "", &a.format, &a.airing_status, &a.genres)
            {
                hits.push((rank, None, Some(a)));
            }
        }
        if !q.is_empty() {
            // Later seasons often repeat the first series' English name.
            // Resolve identical aliases by original air year, then by ID.
            hits.sort_by_key(|(rank, record, local)| {
                if *rank > 1 {
                    return (*rank, 0, 0);
                }
                let (year, id) = if let Some(a) = local {
                    (a.year, a.id)
                } else {
                    record.map_or((0, 0), |r| (r.year, r.id))
                };
                (*rank, if year == 0 { u32::MAX } else { year }, id)
            });
        }
        let last = (hits.len() as u32).div_ceil(size).clamp(1, 100);
        let items = hits
            .into_iter()
            .skip((page.saturating_sub(1) * size) as usize)
            .take(size as usize)
            .filter_map(|(_, record, local)| {
                local
                    .cloned()
                    .or_else(|| Some(index.as_ref()?.anime(record?, f.adult)))
            })
            .collect();
        Ok(Page::Catalog {
            items,
            last,
            more: page < last,
        })
    }
}
