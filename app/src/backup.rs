use crate::library::{Anime, Entry, EpisodeProgress, Library, WatchRun};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader},
    path::Path,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyEntry {
    media_id: u64,
    title: String,
    #[serde(default)]
    cover: String,
    total_episodes: Option<u32>,
    format: Option<String>,
    #[serde(default)]
    is_adult: bool,
    status: String,
    count: u32,
    #[serde(default)]
    count_updated: u64,
    #[serde(default)]
    repeat: u32,
    #[serde(default)]
    updated: u64,
    #[serde(default)]
    runs: Vec<WatchRun>,
}
#[derive(Deserialize)]
struct Backup {
    version: u32,
    entries: Vec<LegacyEntry>,
    #[serde(default)]
    favorites: Vec<LegacyEntry>,
    #[serde(default)]
    settings: Value,
    volume: Option<f64>,
    #[serde(default)]
    mappings: BTreeMap<u64, i32>,
    #[serde(default, rename = "seriesAudio")]
    series_audio: Value,
}

pub fn load_json(path: &Path) -> io::Result<Value> {
    let file = File::open(path)?;
    if file.metadata()?.len() > 96 * 1024 * 1024 {
        return Err(io::Error::other("Backup is too large."));
    }
    Ok(serde_json::from_reader(BufReader::new(file))?)
}

pub fn read(path: &Path) -> io::Result<Library> {
    let value = load_json(path)?;
    if value["entries"].is_object() {
        return Library::read(path);
    }
    let backup: Backup = serde_json::from_value(value)?;
    convert(backup, BTreeMap::new())
}

fn convert(backup: Backup, mut saved: BTreeMap<u64, BTreeMap<u32, Value>>) -> io::Result<Library> {
    if ![1, 2].contains(&backup.version) {
        return Err(io::Error::other("Unsupported backup version."));
    }
    let mut lib = Library::default();
    for (favorite, row) in backup
        .entries
        .into_iter()
        .map(|r| (false, r))
        .chain(backup.favorites.into_iter().map(|r| (true, r)))
    {
        if row.media_id == 0
            || row.title.trim().is_empty()
            || row.count > 100_000
            || row.repeat > 100_000
            || row.runs.len() > 1000
            || row.runs.iter().any(|run| {
                run.count > 100_000
                    || run.episodes.iter().any(|(&n, p)| {
                        !(1..=100_000).contains(&n)
                            || !(0.0..=1_000_000.).contains(&p.position)
                            || !(0.0..=1_000_000.).contains(&p.duration)
                    })
            })
            || row.total_episodes.is_some_and(|n| n > 100_000)
        {
            return Err(io::Error::other("Invalid anime entry."));
        }
        let entry = lib.entries.entry(row.media_id).or_insert_with(|| {
            let mut e = Entry {
                anime: Anime {
                    id: row.media_id,
                    title: row.title,
                    cover: row.cover,
                    episodes: row.total_episodes.unwrap_or(0),
                    total_known: row.total_episodes.is_some_and(|n| n > 0),
                    format: row.format.unwrap_or_default(),
                    adult: row.is_adult,
                    ..Default::default()
                },
                status: if favorite { String::new() } else { row.status },
                progress: row.count,
                count_updated: row.count_updated,
                repeat: row.repeat,
                history: row.runs,
                updated: row.updated / 1000,
                ..Default::default()
            };
            let mut run = e.history.pop().unwrap_or_default();
            e.started = run.started;
            e.completed = run.completed;
            if let Some(records) = saved.remove(&row.media_id) {
                for (n, p) in records {
                    if !e.history.is_empty() && p["updated"].as_u64().unwrap_or(0) < run.started {
                        continue;
                    }
                    if let Some(title) = p["episodeTitle"]
                        .as_str()
                        .filter(|t| !t.is_empty() && t.len() <= 1024)
                    {
                        e.episode_titles.insert(n, title.to_owned());
                    }
                    e.anime.mal = p["malId"].as_u64().unwrap_or(e.anime.mal);
                    if let Some(hash) = p["hash"].as_str().filter(|s| crate::catalog::valid_hash(s))
                        && let Some(i) = p["file"]["index"].as_u64()
                    {
                        e.sources
                            .insert(n, (hash.to_ascii_lowercase(), None, i as usize));
                    }
                    // A manual mark in the current run wins over the player's last position.
                    if let Ok(mut progress) = serde_json::from_value::<EpisodeProgress>(p) {
                        progress.watched |=
                            progress.duration > 0. && progress.position > progress.duration * 0.85;
                        run.episodes.entry(n).or_insert(progress);
                    }
                }
            }
            let mut latest = 0;
            for (n, p) in run.episodes {
                if n == 0 || n > 100_000 {
                    continue;
                }
                e.updated = e.updated.max(p.updated / 1000);
                e.episode_updated.insert(n, p.updated);
                if p.manual {
                    e.manual.insert(n);
                }
                if p.watched {
                    e.mark_watched(n);
                }
                if p.duration > 0. {
                    e.durations.insert(n, p.duration);
                }
                if p.position > 0. && (p.duration == 0. || p.position < p.duration) {
                    if !p.watched && p.updated >= latest {
                        latest = p.updated;
                        e.episode = n;
                    }
                    e.positions.insert(n, p.position);
                }
            }
            if e.episode == 0 {
                e.episode = e.progress.saturating_add(1);
            }
            if let Some(hidden) =
                backup.settings["hiddenContinue"][row.media_id.to_string()].as_u64()
            {
                e.hidden_continue = latest <= hidden;
            }
            e
        });
        entry.favorite |= favorite;
    }
    apply_settings(&mut lib, &backup.settings)?;
    for (key, lang) in backup.series_audio.as_object().into_iter().flatten() {
        if let Ok(id) = key.parse::<u64>()
            && id > 0
            && let Some(code) = lang.as_str().and_then(language_code)
            && code.len() == 3
        {
            lib.series_audio.insert(id, code);
        }
    }
    lib.episode_offsets = backup
        .mappings
        .into_iter()
        .filter(|(id, n)| *id > 0 && n.unsigned_abs() <= 10_000)
        .collect();
    if let Some(volume) = backup.volume {
        lib.volume = volume.round().clamp(0., 100.) as u8;
    }
    Ok(lib)
}

// Read the original desktop profile without copying credentials or network caches.
pub fn profile(doc: Value, volume: Option<f64>) -> io::Result<Library> {
    profile_with_markers(doc, volume, &Value::Null)
}

pub fn profile_with_markers(
    mut doc: Value,
    volume: Option<f64>,
    shared: &Value,
) -> io::Result<Library> {
    fn rows(value: Value) -> io::Result<BTreeMap<u64, LegacyEntry>> {
        if value.is_null() {
            return Ok(BTreeMap::new());
        }
        Ok(serde_json::from_value(value)?)
    }
    let mut skip_times = BTreeMap::<String, BTreeMap<String, (f64, f64)>>::new();
    let mut watch = rows(doc["watch"].take())?;
    let mut saved: BTreeMap<u64, BTreeMap<u32, Value>> = BTreeMap::new();
    let markers = doc["markers"].take();
    if let Some(records) = doc["progress"].as_object_mut() {
        for (key, value) in records.iter_mut() {
            if let Some(hash) = value["hash"]
                .as_str()
                .filter(|s| crate::catalog::valid_hash(s))
                && let Some(index) = value["file"]["index"].as_u64()
                && let Some(rows) = marker_rows(shared, &markers, key, hash, &value["file"])
            {
                for row in rows {
                    if let (
                        Some(kind @ ("op" | "ed" | "recap" | "mixed-op" | "mixed-ed")),
                        Some(a),
                        Some(b),
                    ) = (
                        row["type"].as_str(),
                        row["start"].as_f64(),
                        row["end"].as_f64(),
                    ) && a >= 0.
                        && a < b
                        && b <= 86400.
                    {
                        skip_times
                            .entry(format!("{}:{index}", hash.to_lowercase()))
                            .or_default()
                            .insert(kind.to_string(), (a, b));
                    }
                }
            }
            let (Some(id), Some(ep)) = (value["mediaId"].as_u64(), value["episode"].as_u64())
            else {
                continue;
            };
            if id == 0 || !(1..=100_000).contains(&ep) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = watch.entry(id)
                && let Some(title) = value["title"].as_str()
            {
                slot.insert(LegacyEntry {
                    media_id: id,
                    title: title.to_owned(),
                    cover: value["cover"].as_str().unwrap_or_default().into(),
                    total_episodes: value["totalEpisodes"]
                        .as_u64()
                        .and_then(|n| n.try_into().ok()),
                    format: None,
                    is_adult: value["isAdult"] == true,
                    status: "CURRENT".into(),
                    count: 0,
                    count_updated: 0,
                    repeat: 0,
                    updated: 0,
                    runs: vec![],
                });
            }
            saved.entry(id).or_default().insert(ep as u32, value.take());
        }
    }
    let mut lib = convert(
        Backup {
            version: 2,
            entries: watch.into_values().collect(),
            favorites: rows(doc["favorites"].take())?.into_values().collect(),
            settings: doc["settings"].take(),
            volume,
            mappings: BTreeMap::new(),
            series_audio: doc["seriesAudio"].take(),
        },
        saved,
    )?;
    lib.skip_times = skip_times;
    if doc["anilist"]["connected"] == true {
        lib.public_user = doc["anilist"]["user"].as_str().unwrap_or_default().into();
    }
    Ok(lib)
}

fn marker_rows<'a>(
    shared: &'a Value,
    profile: &'a Value,
    key: &str,
    hash: &str,
    file: &Value,
) -> Option<&'a Vec<Value>> {
    // Electron keys manual skip points by JSON.stringify([hash, path, size]).
    // Older profiles used the progress key. Match only the same file.
    let file_key = file["path"]
        .as_str()
        .zip(file["size"].as_u64())
        .and_then(|(path, size)| serde_json::to_string(&(hash, path, size)).ok());
    for table in [shared, profile] {
        if let Some(rows) = file_key
            .as_ref()
            .and_then(|k| table.get(k))
            .or_else(|| table.get(key))
            .and_then(Value::as_array)
        {
            return Some(rows);
        }
    }
    None
}

fn language_code(raw: &str) -> Option<String> {
    let first = raw
        .split([',', '-', '_'])
        .next()?
        .trim()
        .to_ascii_lowercase();
    let code = match first.as_str() {
        "ja" => "jpn",
        "en" => "eng",
        "es" => "spa",
        "fr" | "fre" => "fra",
        "de" | "ger" => "deu",
        "it" => "ita",
        "pt" => "por",
        "zh" | "chi" => "zho",
        "ko" => "kor",
        "ru" => "rus",
        "ar" => "ara",
        "hi" => "hin",
        s if s.len() <= 3 && s.bytes().all(|b| b.is_ascii_alphabetic()) => s,
        _ => return None,
    };
    Some(code.to_owned())
}

fn apply_settings(lib: &mut Library, s: &Value) -> io::Result<()> {
    for (name, flag) in [
        ("compactView", &mut lib.compact),
        ("showEpisodeName", &mut lib.episode_names),
        ("showAdult", &mut lib.show_adult),
        ("hideOpenAniList", &mut lib.hide_anilist),
        ("hideOpenMyAnimeList", &mut lib.hide_mal),
        ("subtitleShadow", &mut lib.subtitle_shadow),
        ("blurUnwatched", &mut lib.blur_unwatched),
        ("autoNext", &mut lib.auto_next),
        ("autoSkip", &mut lib.skip_themes),
        ("autoSkipRecaps", &mut lib.skip_recaps),
        ("prepareNext", &mut lib.prepare_next),
        ("hideZeroSeeds", &mut lib.hide_zero_seeds),
        ("privateSession", &mut lib.private),
    ] {
        if let Some(b) = s[name].as_bool() {
            *flag = b;
        }
    }
    lib.light = s["theme"] == "light";
    lib.system_theme = !matches!(s["theme"].as_str(), Some("light" | "dark"));
    lib.manual_source = s["sourceMode"] == "manual";
    if let Some(provider @ ("all" | "Nyaa" | "Bangumi Moe")) = s["source"].as_str() {
        lib.source_provider = provider.to_owned();
    }
    for (key, field) in [
        ("audio", &mut lib.audio),
        ("subtitles", &mut lib.subtitle_language),
    ] {
        if let Some(language) = s[key].as_str().and_then(language_code) {
            *field = if language == "no" {
                "off".into()
            } else {
                language
            };
        }
    }
    if let Some(v) = s["subtitleDelay"].as_f64() {
        lib.subtitle_delay = v.clamp(-3600., 3600.);
    }
    if let Some(v) = s["subtitleSize"].as_f64() {
        lib.subtitle_scale = Some(v.round().clamp(50., 250.) as u16);
    }
    if let Some(v) = s["subtitlePosition"].as_f64() {
        lib.subtitle_position = v.round().clamp(0., 100.) as u8;
    }
    for (key, field) in [
        ("subtitleColour", &mut lib.subtitle_colour),
        ("subtitleOutlineColour", &mut lib.subtitle_outline),
    ] {
        if let Some(hex) = s[key].as_str().and_then(|v| v.strip_prefix('#'))
            && hex.len() == 6
            && let Ok(n) = u32::from_str_radix(hex, 16)
        {
            field.copy_from_slice(&n.to_be_bytes()[1..]);
        }
    }
    if !s["qualities"].is_null() {
        let qualities: Vec<u16> = serde_json::from_value(s["qualities"].clone())?;
        if qualities.is_empty()
            || qualities
                .iter()
                .any(|v| ![2160, 1440, 1080, 720, 480, 360].contains(v))
        {
            return Err(io::Error::other("Invalid playback quality."));
        }
        lib.qualities = qualities;
    }
    let mut names = BTreeMap::from([
        ("Following", "Friends watching"),
        ("CURRENT", "Continue watching"),
        ("PLANNING", "Watch Later"),
        ("PAUSED", "Paused"),
        ("DROPPED", "Dropped"),
        ("COMPLETED", "Completed"),
        ("FAVORITES", "Favorites"),
        ("watch-later", "Watch Later"),
    ]);
    for list in s["customLists"].as_array().into_iter().flatten() {
        let (Some(id), Some(name)) = (list["id"].as_str(), list["name"].as_str()) else {
            return Err(io::Error::other("Invalid custom list."));
        };
        if id != "watch-later" {
            names.insert(id, name);
            lib.lists.push(name.to_owned());
        }
        for item in list["items"].as_array().into_iter().flatten() {
            let Some(media_id) = item["id"].as_u64().filter(|n| *n > 0) else {
                return Err(io::Error::other("Invalid list item."));
            };
            let e = lib.entries.entry(media_id).or_insert_with(|| Entry {
                anime: Anime {
                    id: media_id,
                    title: item["name"].as_str().unwrap_or_default().into(),
                    cover: item["cover"].as_str().unwrap_or_default().into(),
                    adult: item["isAdult"] == true,
                    ..Default::default()
                },
                episode: 1,
                ..Default::default()
            });
            if id == "watch-later" {
                if e.status.is_empty() {
                    e.status = "PLANNING".into();
                }
            } else {
                e.lists.push(name.to_owned());
            }
        }
    }
    for (page, order, hidden) in [
        ("home", &mut lib.shelves, &mut lib.hidden),
        ("watchlist", &mut lib.list_order, &mut lib.hidden_lists),
    ] {
        if s["shelfLayouts"][page].is_object() {
            hidden.clear();
        }
        for (key, field) in [("order", order), ("hidden", hidden)] {
            for id in s["shelfLayouts"][page][key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                field.push(names.get(id).copied().unwrap_or(id).to_owned());
            }
        }
    }
    Ok(())
}

#[test]
fn pre_profile_progress_older_than_first_run_is_preserved() {
    let data = serde_json::json!({
        "watch": {"21":{"mediaId":21,"title":"ONE PIECE","status":"CURRENT","count":0,
            "format":null, "runs":[{"started":2000}]}},
        "progress": {"21:1":{"mediaId":21,"episode":1,"duration":1400,"position":123,"updated":1000},
            "97:2":{"mediaId":97,"title":"Last Exile","episode":2,"duration":1400,"position":321,"updated":1500}}
    });
    let library = profile(data, None).unwrap();
    assert_eq!(library.entries[&21].positions[&1], 123.);
    assert_eq!(library.entries[&97].positions[&2], 321.);
}
#[test]
fn classic_backup_keeps_favorites_and_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("export.json");
    let entry = serde_json::json!({"mediaId":21,"title":"ONE PIECE","status":"CURRENT","count":947,"totalEpisodes":null,"runs":[{"episodes":{"948":{"position":72.5,"watched":false}}}]});
    std::fs::write(
        &p,
        serde_json::json!({"version":2,"entries":[entry.clone()],"favorites":[entry]}).to_string(),
    )
    .unwrap();
    let l = read(&p).unwrap();
    let e = &l.entries[&21];
    assert!(e.favorite);
    assert_eq!((e.episode, e.positions[&948]), (948, 72.5));
}

#[test]
fn imported_history_keeps_prior_runs_out_of_the_active_resume_position() {
    let data = serde_json::json!({
        "settings":{"hiddenContinue":{"21":6000}},
        "watch":{"21":{"mediaId":21,"title":"ONE PIECE","status":"REPEATING","count":0,"repeat":1,
            "runs":[
                {"started":1000,"count":1,"completed":1800,
                    "episodes":{"1":{"position":123.,"duration":130.,"watched":true,"manual":true,"updated":1750}}},
                {"started":2000,"count":1,"completed":2900},
                {"started":3000,"episodes":{"1":{"position":23.,"duration":130.,"watched":false,"updated":4100}}}
            ]}}
    });
    let lib = profile(data, None).unwrap();
    let entry = &lib.entries[&21];
    assert!(entry.hidden_continue);
    assert_eq!(entry.repeat, 1);
    assert_eq!(entry.history.len(), 2);
    assert!(entry.history[0].episodes[&1].manual);
    assert_eq!(entry.history[1].completed, Some(2900));
    assert_eq!(entry.started, 3000);
    assert_eq!(entry.positions[&1], 23.);
    assert!(!entry.is_watched(1));
}
