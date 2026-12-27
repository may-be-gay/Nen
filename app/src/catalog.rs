use crate::library::Anime;
#[path = "sources.rs"]
pub mod sources;
use serde_json::{Value, json};
use std::{
    io::Write,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
pub type Result<T> = std::result::Result<T, String>;
pub fn command(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(exe);
    c.creation_flags(0x08000000);
    c
}
pub fn fetch(url: &str, body: Option<Value>, args: &[&str]) -> Result<Vec<u8>> {
    if let Some(value) = body {
        let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
        let mut args = args.to_vec();
        args.extend(["-H", "Content-Type: application/json"]);
        return fetch_bytes(url, Some(&bytes), &args);
    }
    fetch_bytes(url, None, args)
}
pub(crate) fn fetch_bytes(url: &str, body: Option<&[u8]>, args: &[&str]) -> Result<Vec<u8>> {
    let mut c = command("curl.exe");
    let _access = crate::network::curl(&mut c, url)?;
    c.args([
        "--silent",
        "--show-error",
        "--fail",
        "--connect-timeout",
        "6",
        "--max-time",
        "22",
        "--max-filesize",
        "8388608",
        "--globoff",
    ])
    .args(args);
    if body.is_some() {
        c.args(["--data-binary", "@-"]).stdin(Stdio::piped());
    }
    let mut child = c
        .arg("--")
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(bytes) = body
        && let Err(error) = child.stdin.take().unwrap().write_all(bytes)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error.to_string());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}
fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn airing(node: &Value) -> Option<(u32, u64)> {
    Some((
        node["episode"].as_u64()?.try_into().ok()?,
        node["airingAt"].as_u64()?,
    ))
}

fn latest_airing(schedule: &Value, now: u64) -> Option<(u32, u64)> {
    let rows = schedule["nodes"].as_array()?;
    // Media.airingSchedule has no sort argument and includes future episodes.
    // A page ending before today may be incomplete for a long-running series.
    // In that case let New episodes use the saved detail record instead.
    if schedule["pageInfo"]["hasNextPage"] == true
        && !rows.iter().filter_map(airing).any(|(_, at)| at > now)
    {
        return None;
    }
    rows.iter()
        .filter_map(airing)
        .filter(|&(episode, at)| episode > 0 && at > 0 && at <= now)
        .max_by_key(|&(_, at)| at)
}

pub fn parse(v: &Value) -> Option<Anime> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_owned();
    Some(Anime {
        id: v["id"].as_u64()?,
        adult: v["isAdult"] == true,
        original: v["source"] == "ORIGINAL",
        next_episode: v["nextAiringEpisode"]["episode"]
            .as_u64()
            .unwrap_or_default() as u32,
        next_airing: v["nextAiringEpisode"]["airingAt"]
            .as_u64()
            .unwrap_or_default(),
        last_airing: v
            .get("airingSchedule")
            .and_then(|s| latest_airing(s, unix_time())),
        total_known: v["episodes"].is_u64(),
        mal: v["idMal"].as_u64().unwrap_or(0),
        aliases: [&v["title"]["romaji"], &v["title"]["native"]]
            .into_iter()
            .chain(v["synonyms"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned)
            .collect(),
        related: v["relations"]["edges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["node"]["type"] == "ANIME" && e["node"]["format"] != "MUSIC")
            .filter_map(|e| Some((s(&e["relationType"]), parse(&e["node"])?)))
            .collect(),
        title: s(v["title"]
            .get("english")
            .filter(|v| v.is_string())
            .unwrap_or(&v["title"]["romaji"])),
        cover: s(&v["coverImage"]["large"]),
        description: s(&v["description"])
            .replace("<br>", "\n")
            .replace("<br />", "\n"),
        episodes: v["episodes"]
            .as_u64()
            .or_else(|| {
                v["nextAiringEpisode"]["episode"]
                    .as_u64()
                    .map(|n| n.saturating_sub(1))
            })
            .unwrap_or(0) as u32,
        year: v["seasonYear"].as_u64().unwrap_or(0) as u32,
        score: v["averageScore"].as_u64().unwrap_or(0) as u32,
        genres: v["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        format: s(&v["format"]),
        airing_status: s(&v["status"]),
        trailer: if v["trailer"]["site"] == "youtube" {
            s(&v["trailer"]["id"])
        } else {
            String::new()
        },
    })
}
#[derive(Clone, Default, PartialEq)]
pub struct Filters {
    pub genre: String,
    pub tag: String,
    pub year: String,
    pub season: String,
    pub format: String,
    pub status: String,
    pub this_season: bool,
    pub adult: bool,
}
pub fn calendar() -> (u16, &'static str) {
    let mut date = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut date);
    }
    let season = match date.wMonth {
        1..=3 => "WINTER",
        4..=6 => "SPRING",
        7..=9 => "SUMMER",
        _ => "FALL",
    };
    (date.wYear, season)
}
impl Filters {
    fn variables(&self, search: &str, page: u32, size: u32) -> Value {
        let (year, season) = calendar();
        let optional = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
        let sort = if !search.is_empty() {
            "SEARCH_MATCH"
        } else if self.this_season {
            "POPULARITY_DESC"
        } else {
            "TRENDING_DESC"
        };
        let mut vars = json!({
            "page": page, "size": size, "sort": sort,
            "q": optional(search),
            "genre": (!self.genre.is_empty()).then_some([&self.genre]),
            "tag": (!self.tag.is_empty()).then_some([&self.tag]),
            "year": self.year.parse::<u16>().ok().or_else(||self.this_season.then_some(year)),
            "season": if self.this_season && self.season.is_empty(){json!(season)}else{optional(&self.season)},
            "format": optional(&self.format), "status": optional(&self.status),
            "adult": (!self.adult).then_some(false),
            "excluded": (!self.adult).then_some(["Ecchi"])
        });
        vars.as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        vars
    }
}
pub fn filter_options() -> Result<(Vec<String>, Vec<String>)> {
    let bytes = fetch(
        "https://graphql.anilist.co",
        Some(json!({"query":"{GenreCollection MediaTagCollection {name isAdult}}"})),
        &[],
    )?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let rows = |key: &str| {
        value["data"][key]
            .as_array()
            .ok_or("Missing AniList filter options")
    };
    let mut genres: Vec<_> = rows("GenreCollection")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let mut tags: Vec<_> = rows("MediaTagCollection")?
        .iter()
        .filter(|v| v["isAdult"] != true)
        .filter_map(|v| v["name"].as_str().map(str::to_owned))
        .collect();
    genres.sort();
    tags.sort();
    Ok((genres, tags))
}
#[cfg(test)]
pub fn catalog(search: &str, page: u32, adult: bool) -> Result<Vec<Anime>> {
    media(
        &Filters {
            adult,
            ..Default::default()
        },
        search,
        page,
        30,
    )
}
// Cache only public, unpersonalized catalog pages. Search and account data
// must never be written to this cache. Keep a stale copy for offline use.
pub fn cached<T: serde::Serialize + serde::de::DeserializeOwned>(
    root: &std::path::Path,
    key: &str,
    ttl: u64,
    load: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let dir = root.join("catalog");
    let path = dir.join(format!("{key}.json"));
    let previous = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<T>(&b).ok());
    if path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < ttl)
        && let Some(value) = previous
    {
        return Ok(value);
    }
    match load() {
        Ok(value) => {
            if std::fs::create_dir_all(&dir).is_ok()
                && let Ok(mut tmp) = tempfile::NamedTempFile::new_in(dir)
                && serde_json::to_writer(tmp.as_file_mut(), &value).is_ok()
            {
                let _ = tmp.persist(path);
            }
            Ok(value)
        }
        Err(e) => previous.ok_or(e),
    }
}
#[test]
fn public_catalog_can_recover_after_throttling() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    assert_eq!(cached(r, "public", 300, || Ok(123)), Ok(123));
    assert_eq!(cached(r, "public", 300, || panic!("cache miss")), Ok(123));
    assert_eq!(cached(r, "public", 0, || Err("429".to_owned())), Ok(123));
    assert!(cached::<u32>(r, "adult", 0, || Err("429".to_owned())).is_err());
}
pub fn shelf(name: &str, page: u32, adult: bool) -> Result<Vec<Anime>> {
    let genre = if name == "Trending" {
        String::new()
    } else {
        name.to_owned()
    };
    media(
        &Filters {
            genre,
            adult,
            ..Default::default()
        },
        "",
        page,
        45,
    )
}
pub fn suggestions(search: &str, adult: bool) -> Result<Vec<Anime>> {
    media(
        &Filters {
            adult,
            ..Default::default()
        },
        search,
        1,
        6,
    )
}
#[cfg(test)]
pub fn filtered(search: &str, page: u32, filters: &Filters) -> Result<Vec<Anime>> {
    media(filters, search, page, 24)
}
fn media(filters: &Filters, search: &str, page: u32, size: u32) -> Result<Vec<Anime>> {
    Ok(page_data(filters, search, page, size)?.into_parts(page).0)
}

// Keep page boundaries stable across resizes. 36 fills 3, 6 and 9 columns.
pub const BROWSE_SIZE: u32 = 36;

// Older public cache entries hold only the titles. Keep them usable offline.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Page {
    Catalog {
        items: Vec<Anime>,
        last: u32,
        more: bool,
    },
    Legacy(Vec<Anime>),
}
impl Page {
    pub fn into_parts(self, number: u32) -> (Vec<Anime>, u32, bool) {
        match self {
            Self::Catalog { items, last, more } => {
                (items, last.max(number).min(100), more && number < 100)
            }
            Self::Legacy(items) => {
                let more = items.len() == 24 && number < 100;
                (items, number + u32::from(more), more)
            }
        }
    }
}

pub fn page_data(filters: &Filters, search: &str, page: u32, size: u32) -> Result<Page> {
    let query = r#"query($q:String,$page:Int,$size:Int,$sort:[MediaSort],$adult:Boolean,$excluded:[String],$genre:[String],$tag:[String],$year:Int,$season:MediaSeason,$format:MediaFormat,$status:MediaStatus){
        Page(page:$page,perPage:$size){pageInfo{lastPage hasNextPage} media(type:ANIME,format_not:MUSIC,isAdult:$adult,genre_not_in:$excluded,search:$q,sort:$sort,genre_in:$genre,tag_in:$tag,seasonYear:$year,season:$season,format:$format,status:$status){
            id idMal title{english romaji native} synonyms status isAdult source coverImage{large} seasonYear averageScore genres format episodes nextAiringEpisode{episode airingAt}
            airingSchedule(perPage:25){pageInfo{hasNextPage} nodes{episode airingAt}}
            description(asHtml:false) trailer{id site}
            relations{edges{relationType node{id idMal type title{english romaji} status isAdult coverImage{large} format episodes seasonYear averageScore}}}
        }}}"#;
    let data = fetch(
        "https://graphql.anilist.co",
        Some(json!({"query":query,"variables":filters.variables(search,page,size)})),
        &[],
    )?;
    let v: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    let data = &v["data"]["Page"];
    let rows = data["media"]
        .as_array()
        .ok_or("AniList did not return a catalog.")?;
    let info = &data["pageInfo"];
    let more = info["hasNextPage"]
        .as_bool()
        .unwrap_or(rows.len() == size as usize);
    let last = info["lastPage"].as_u64().unwrap_or_default().min(100) as u32;
    Ok(Page::Catalog {
        items: rows.iter().filter_map(parse).collect(),
        last: last.max(page + u32::from(more)),
        more,
    })
}
pub fn by_id(id: u64, adult: bool) -> Result<Anime> {
    details(id, adult).map(|(a, _)| a)
}
type Details = (Anime, Vec<crate::episodes::Episode>);
pub fn details(id: u64, adult: bool) -> Result<Details> {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, OnceLock},
        time::{Duration, Instant},
    };
    // The detail view and source search may request the same title concurrently.
    // Share the pending result, without blocking lookups of other titles.
    type Request = (Instant, Arc<OnceLock<Result<Details>>>);
    static PAGES: OnceLock<Mutex<HashMap<(u64, bool), Request>>> = OnceLock::new();
    let request = {
        let mut pages = PAGES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        pages.retain(|_, (start, entry)| match entry.get() {
            Some(Ok(_)) => start.elapsed() < Duration::from_secs(300),
            Some(Err(_)) => start.elapsed() < Duration::from_secs(3),
            None => true,
        });
        if pages.len() >= 32
            && !pages.contains_key(&(id, adult))
            && let Some(key) = pages
                .iter()
                .filter(|(_, (_, r))| r.get().is_some())
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            pages.remove(&key);
        }
        pages
            .entry((id, adult))
            .or_insert_with(|| (Instant::now(), Arc::default()))
            .1
            .clone()
    };
    request.get_or_init(|| fetch_details(id, adult)).clone()
}
fn fetch_details(id: u64, adult: bool) -> Result<Details> {
    let query = r#"query($id:Int!,$until:Int!){Media(type:ANIME,id:$id){
        id idMal title{english romaji native} synonyms status isAdult coverImage{large}
        seasonYear averageScore genres format episodes source nextAiringEpisode{episode airingAt}
        streamingEpisodes{title thumbnail}
        description(asHtml:false) trailer{id site}
        relations{edges{relationType node{id idMal type title{english romaji} status isAdult genres coverImage{large} format episodes seasonYear averageScore}}}
    }
    latest:Page(perPage:1){airingSchedules(mediaId:$id,airingAt_lesser:$until,sort:TIME_DESC){episode airingAt}}
    }"#;
    let until = (unix_time() + 1).min(i32::MAX as u64);
    let bytes = fetch(
        "https://graphql.anilist.co",
        Some(json!({"query":query,"variables":{"id":id,"until":until}})),
        &[],
    )?;
    let response: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let row = &response["data"]["Media"];
    if !adult
        && (row["isAdult"] != false
            || row["genres"]
                .as_array()
                .is_some_and(|genres| genres.iter().any(|v| v == "Ecchi")))
    {
        return Err("This title is unavailable with your current filters.".into());
    }
    parse(row)
        .filter(|a| a.id == id)
        .map(|mut a| {
            a.last_airing = response["data"]["latest"]["airingSchedules"]
                .get(0)
                .and_then(airing);
            let mut rows = crate::episodes::streaming(row);
            if !crate::episodes::fits_title(&a, &rows) {
                rows.clear();
            }
            a.related.retain(|(_, child)| {
                adult || !child.adult && !child.genres.iter().any(|genre| genre == "Ecchi")
            });
            (a, rows)
        })
        .ok_or_else(|| "AniList did not return that title.".into())
}
pub struct Change {
    pub date: String,
    pub title: String,
    pub sha: String,
}
pub fn changelog(page: u32) -> Result<(Vec<Change>, bool)> {
    let bytes = fetch(
        &format!(
            "https://api.github.com/repos/may-be-gay/Nen/commits?sha=main&per_page=20&page={page}"
        ),
        None,
        &["-H", "User-Agent: Nen-desktop"],
    )?;
    let rows: Vec<Value> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let more = rows.len() == 20 && page < 100;
    Ok((
        rows.iter()
            .filter(|r| !r["parents"].as_array().is_some_and(|v| v.len() > 1))
            .filter_map(|r| {
                let sha = r["sha"].as_str()?;
                if !valid_hash(sha) {
                    return None;
                }
                let commit = &r["commit"];
                let date = commit["committer"]["date"]
                    .as_str()
                    .or_else(|| commit["author"]["date"].as_str())
                    .and_then(|s| s.get(..10))
                    .filter(|date| date.bytes().all(|c| c.is_ascii_digit() || c == b'-'))
                    .unwrap_or_default();
                let title = commit["message"]
                    .as_str()?
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim();
                Some(Change {
                    date: date.into(),
                    sha: sha.into(),
                    title: if title.is_empty() {
                        "Untitled commit".into()
                    } else {
                        title.chars().take(300).collect()
                    },
                })
            })
            .collect(),
        more,
    ))
}
#[derive(Clone, Debug)]
pub struct Release {
    pub provider: &'static str,
    pub title: String,
    pub hash: String,
    pub seeds: u64,
    pub size: String,
    pub audio: sources::Audio,
    pub download_id: Option<u64>,
    pub target: Option<sources::Target>,
}
pub fn releases(q: &str) -> Result<Vec<Release>> {
    let data = fetch(
        "https://nyaa.si/",
        None,
        &[
            "--get",
            "--data",
            "page=rss&c=1_0&f=0&s=seeders&o=desc",
            "--data-urlencode",
            &format!("q={q}"),
        ],
    )?;
    use xml::reader::{EventReader, XmlEvent};
    let mut rows = vec![];
    let mut row = None;
    let mut field = String::new();
    let mut value = String::new();
    for event in EventReader::new(&data[..]) {
        match event.map_err(|e| e.to_string())? {
            XmlEvent::StartElement { name, .. } => {
                field = name.local_name;
                value.clear();
                if field == "item" {
                    row = Some(Release {
                        provider: "Nyaa",
                        title: String::new(),
                        hash: String::new(),
                        seeds: 0,
                        size: String::new(),
                        audio: Default::default(),
                        download_id: None,
                        target: None,
                    })
                }
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) => value.push_str(&s),
            XmlEvent::EndElement { name } => {
                if let Some(r) = row.as_mut() {
                    match name.local_name.as_str() {
                        "item" => {
                            if valid_hash(&r.hash) {
                                rows.push(row.take().unwrap())
                            } else {
                                row = None
                            }
                        }
                        "title" if field == "title" => {
                            r.title = value.chars().take(600).collect();
                            r.audio = sources::Audio::parse(&r.title);
                        }
                        "size" => r.size = value.chars().take(30).collect(),
                        "link" => {
                            r.download_id = value
                                .trim()
                                .strip_prefix("https://nyaa.si/download/")
                                .and_then(|s| s.strip_suffix(".torrent"))
                                .and_then(|s| s.parse().ok())
                        }
                        "infoHash" => r.hash = value.trim().to_string(),
                        "seeders" => r.seeds = value.parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.seeds));
    Ok(rows)
}
pub fn bangumi(query: &str) -> Result<Vec<Release>> {
    let data = fetch(
        "https://bangumi.moe/api/v2/torrent/search",
        Some(json!({"query":query})),
        &["--max-time", "8"],
    )?;
    let data: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    let items = data["torrents"]
        .as_array()
        .ok_or("No Bangumi Moe release list")?;
    Ok(items
        .iter()
        .filter_map(|row| {
            let hash = row["infoHash"].as_str()?.trim();
            if !valid_hash(hash) {
                return None;
            }
            let title: String = row["title"].as_str()?.chars().take(600).collect();
            Some(Release {
                provider: "Bangumi Moe",
                audio: sources::Audio::parse(&title),
                title,
                hash: hash.to_ascii_lowercase(),
                seeds: row["seeders"].as_u64().unwrap_or(0),
                size: row["size"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(30)
                    .collect(),
                download_id: None,
                target: None,
            })
        })
        .collect())
}
pub fn valid_hash(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

#[test]
fn catalog_ignores_future_airings_and_incomplete_history() {
    let mut schedule = json!({"nodes":[
        {"episode":1,"airingAt":10},
        {"episode":3,"airingAt":30},
        {"episode":2,"airingAt":20}
    ]});
    assert_eq!(latest_airing(&schedule, 9), None);
    assert_eq!(latest_airing(&schedule, 20), Some((2, 20)));
    assert_eq!(latest_airing(&schedule, 31), Some((3, 30)));
    schedule["pageInfo"] = json!({"hasNextPage":true});
    assert_eq!(latest_airing(&schedule, 21), Some((2, 20)));
    assert_eq!(latest_airing(&schedule, 31), None);
}

#[test]
#[ignore = "reads public AniList Browse and title data"]
fn trending_page_and_long_running_series_details() {
    let (items, last, more) = page_data(&Filters::default(), "", 1, BROWSE_SIZE)
        .unwrap()
        .into_parts(1);
    assert_eq!(items.len(), BROWSE_SIZE as usize);
    assert!(more && last > 1);
    assert!(items.iter().all(|a| !a.adult && a.format != "MUSIC"));
    let one_piece = by_id(21, false).unwrap();
    let (episode, at) = one_piece.last_airing.unwrap();
    assert!(episode >= 1100 && at <= unix_time());
}

#[test]
fn only_selected_browse_filters_reach_anilist() {
    let mut f = Filters::default();
    let vars = f.variables("", 1, 24);
    for key in ["genre", "tag", "year", "season", "format", "status", "q"] {
        assert!(vars.get(key).is_none(), "{key} must be omitted when unused");
    }
    f.genre = "Action".into();
    f.year = "2013".into();
    f.this_season = true;
    let vars = f.variables("attack on titan", 2, 6);
    assert_eq!(vars["genre"], json!(["Action"]));
    assert_eq!(vars["year"], 2013);
    assert_eq!(vars["season"], calendar().1);
    assert_eq!(vars["sort"], "SEARCH_MATCH");
}

#[test]
fn browse_pages_keep_old_cache_and_cap_deep_results() {
    let old: Page = serde_json::from_str("[]").unwrap();
    let (_, last, more) = old.into_parts(4);
    assert_eq!((last, more), (4, false));
    let page = Page::Catalog {
        items: vec![],
        last: 450,
        more: true,
    };
    let (_, last, more) = page.into_parts(100);
    assert_eq!((last, more), (100, false));
}
