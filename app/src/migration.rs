use crate::{
    backup,
    library::{Library, Profiles},
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Deserialize)]
struct Index {
    #[serde(default)]
    active: String,
    list: Vec<Profile>,
}
#[derive(Deserialize)]
struct Profile {
    id: String,
    name: String,
    #[serde(rename = "anilistUser")]
    anilist_user: Option<String>,
    #[serde(rename = "malUser")]
    mal_user: Option<String>,
}

fn provider_names(data: &Value, profile: Option<&Profile>) -> BTreeMap<String, String> {
    // A display name may identify a session or offer reconnection. Profile
    // JSON and backups cannot supply credentials.
    let mut names = BTreeMap::new();
    for (provider, key, fallback) in [
        (
            "AniList",
            "anilist",
            profile.and_then(|p| p.anilist_user.as_deref()),
        ),
        (
            "MyAnimeList",
            "mal",
            profile.and_then(|p| p.mal_user.as_deref()),
        ),
    ] {
        if data[key]["connected"] == false {
            continue;
        }
        let user = data[key]["user"]
            .as_str()
            .filter(|_| data[key]["connected"] == true)
            .or(fallback);
        if let Some(user) = user
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 100 && !s.chars().any(char::is_control))
        {
            names.insert(provider.to_owned(), user.to_owned());
        }
    }
    names
}

fn document(path: &Path) -> io::Result<Value> {
    let data = backup::load_json(path)?;
    if !data.is_object() || data.get("schemaVersion").is_some_and(|v| v != 1) {
        return Err(io::Error::other("Unsupported Nen profile format."));
    }
    Ok(data)
}

// The old desktop shares local folders across profiles. Do not enable disabled
// folders, scan the disk, or follow paths outside a source during migration.
fn import_local(lib: &mut Library, local: &Value) {
    // Disabled libraries still own their source list and saved positions.
    lib.local_enabled = local["enabled"] == true;
    for source in local["sources"].as_array().into_iter().flatten() {
        let (Some(id), Some(folder)) = (source["id"].as_str(), source["path"].as_str()) else {
            continue;
        };
        let folder = PathBuf::from(folder);
        if !folder.is_absolute() {
            continue;
        }
        let prefix = format!("{id}:");
        for (key, p) in local["progress"].as_object().into_iter().flatten() {
            let Some(rel) = key.strip_prefix(&prefix).map(Path::new) else {
                continue;
            };
            if !rel.components().all(|v| matches!(v, Component::Normal(_)))
                || !crate::library::is_video(rel)
            {
                continue;
            }
            if let (Some(pos), Some(duration)) = (p["position"].as_f64(), p["duration"].as_f64())
                && pos > 0.
                && pos < duration - 5.
            {
                let stamp =
                    p["size"]
                        .as_u64()
                        .zip(p["modified"].as_f64())
                        .map(|(size, modified)| crate::library::FileStamp {
                            size,
                            modified: modified as u64,
                        });
                lib.record_local(&folder.join(rel), stamp, pos, duration);
            }
        }
        lib.folders.push(folder);
    }
}

#[derive(Default)]
pub struct Window {
    pub size: Option<[f32; 2]>,
    pub maximized: bool,
}

fn desktop_zoom(legacy: &Path) -> i8 {
    let Ok(prefs) = backup::load_json(&legacy.join("Preferences")) else {
        return 0;
    };
    let Some(partitions) = prefs["partition"]["per_host_zoom_levels"].as_object() else {
        return 0;
    };
    for hosts in partitions.values() {
        let index = hosts.as_object().and_then(|map| {
            map.keys().find(|key| {
                key.starts_with("file:///") && key.to_ascii_lowercase().ends_with("/index.html")
            })
        });
        for key in index.map(String::as_str).into_iter().chain([
            "file://",
            "file",
            "localhost",
            "127.0.0.1",
        ]) {
            if let Some(level) = hosts[key]["zoom_level"]
                .as_f64()
                .or_else(|| hosts[key].as_f64())
            {
                return (2. * level).round().clamp(-6., 6.) as i8;
            }
        }
    }
    0
}

// Only the installed app calls this. Build the whole library in a sibling
// directory, then rename once. A failed import leaves both versions untouched.
pub fn first_launch(legacy: &Path, root: &Path) -> io::Result<Window> {
    let path = legacy.join("state.json");
    if root.try_exists()? || !path.try_exists()? {
        return Ok(Window::default());
    }
    let state = document(&path)?;
    let local_path = legacy.join("local-files.json");
    let local = if local_path.try_exists()? {
        backup::load_json(&local_path)?
    } else {
        Value::Null
    };
    let volume = state["volume"].as_f64();
    let mut offsets: BTreeMap<u64, i32> = match state.get("mappings") {
        Some(value) => serde_json::from_value(value.clone())?,
        None => Default::default(),
    };
    offsets.retain(|id, n| *id > 0 && n.unsigned_abs() <= 10_000);
    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("Missing data directory."))?;
    fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let signins = crate::app::AccountUpgrade::load(parent);
    let mut profiles = Profiles {
        network: None,
        active: 0,
        names: BTreeMap::new(),
        reconnect: BTreeMap::new(),
        zoom_steps: desktop_zoom(legacy),
        auto_updates: state["autoUpdates"]
            .as_bool()
            .or_else(|| state["settings"]["autoUpdates"].as_bool())
            .unwrap_or(true),
    };
    let mut save = |i, data: Value, summary: Option<&Profile>| -> io::Result<()> {
        let mut providers = provider_names(&data, summary);
        signins.restore(
            legacy,
            summary.map_or("", |profile| profile.id.as_str()),
            staging.path(),
            i,
            &mut providers,
        );
        if !providers.is_empty() {
            profiles.reconnect.insert(i, providers);
        }
        // Only a direct upgrade can preserve the installed user's opt-in.
        let presence = data["settings"]["discordPresence"] == true;
        let mut lib = if state["markers"].is_object() {
            backup::profile_with_markers(data, volume, &state["markers"])?
        } else {
            backup::profile(data, volume)?
        };
        lib.discord_presence = presence;
        lib.episode_offsets.clone_from(&offsets);
        import_local(&mut lib, &local);
        lib.save(&Profiles::path(staging.path(), i))
    };
    if let Some(value) = state.get("profiles") {
        let index: Index = serde_json::from_value(value.clone())?;
        let mut seen = HashSet::new();
        for (i, summary) in index.list.into_iter().enumerate() {
            let id = summary.id.as_str();
            if id.len() != 16
                || !id.bytes().all(|c| c.is_ascii_hexdigit())
                || !seen.insert(id.to_lowercase())
            {
                return Err(io::Error::other("Invalid Nen profile ID."));
            }
            if id == index.active {
                profiles.active = i as u32;
            }
            let path = legacy.join("profiles").join(id).join("profile.json");
            save(i as u32, document(&path)?, Some(&summary))?;
            profiles.names.insert(i as u32, summary.name);
        }
        if profiles.names.is_empty() {
            return Err(io::Error::other("Missing Nen profiles."));
        }
    } else {
        let name = provider_names(&state, None)
            .get("AniList")
            .map(|name| name.chars().take(36).collect())
            .unwrap_or_else(|| "Default".into());
        save(0, state.clone(), None)?;
        profiles.names.insert(0, name);
    }
    profiles.save(staging.path())?;
    fs::rename(staging.path(), root)?;
    signins.finish();
    let window = &state["window"];
    let size = window["width"]
        .as_u64()
        .zip(window["height"].as_u64())
        .map(|(w, h)| [w.clamp(850, 16384) as f32, h.clamp(620, 16384) as f32]);
    Ok(Window {
        size,
        maximized: window["maximized"] == true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn import_all_profiles_once_and_preserve_original_files() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path();
        let root = old.join("native");
        let a = "0000000000000000";
        let b = "0123456789abcdef";
        let state = json!({"schemaVersion":1,"volume":64.6,"autoUpdates":false,"mappings":{"21":51},"window":{"width":1170,"height":840,"maximized":true},
            "profiles":{"active":b,"list":[{"id":a,"name":"First"},{"id":b,"name":"Second"}]}
        }).to_string();
        fs::write(old.join("state.json"), &state).unwrap();
        let paths = [a, b].map(|id| {
            let folder = old.join("profiles").join(id);
            fs::create_dir_all(&folder).unwrap();
            folder.join("profile.json")
        });
        fs::write(&paths[0], "{}").unwrap();
        fs::write(&paths[1], r#"{"schemaVersion":2}"#).unwrap();
        assert!(first_launch(old, &root).is_err());
        assert!(!root.exists());

        let hash = "abcd".repeat(10);
        let doc = json!({
            "schemaVersion":1,
            "settings":{"theme":"light","audio":"jpn,ja","subtitles":"no","privateSession":true,
                "subtitleSize":125,"subtitleColour":"#012AFF","autoNext":false,"qualities":[720,480],
                "customLists":[{"id":"custom-1","name":"Weekend","items":[{"id":21,"name":"ONE PIECE","cover":""}]}],
                "shelfLayouts":{"watchlist":{"order":["custom-1","CURRENT"],"hidden":["Following"]}}},
            "watch":{"21":{"mediaId":21,"title":"ONE PIECE","status":"CURRENT","count":1,
                "runs":[{"episodes":{"1":{"watched":true}}},{"started":100,"episodes":{
                    "2":{"position":35.5,"duration":1800,"updated":550},
                    "4":{"watched":true},"5":{"position":10,"updated":150}}}]}},
            "progress":{"21:2":{"mediaId":21,"episode":2,"malId":21,"updated":450,"hash":hash,"file":{"index":52}},
                "21:6":{"mediaId":21,"episode":6,"updated":2,"position":5}},
            "anilist":{"connected":true,"user":"PublicName","token":"do not copy"}
        }).to_string();
        fs::write(&paths[1], &doc).unwrap();
        let folder = old.join("video");
        fs::write(old.join("local-files.json"), json!({"enabled":true,"sources":[{"id":"a","path":folder}],
            "progress":{"a:clip.mp4":{"position":5,"duration":40},"a:../other.mp4":{"position":7,"duration":40}}
        }).to_string()).unwrap();

        let window = first_launch(old, &root).unwrap();
        assert!(window.maximized);
        assert_eq!(window.size, Some([1170., 840.]));
        let profiles = Profiles::read(&root).unwrap();
        assert!(!profiles.auto_updates);
        assert_eq!(profiles.active, 1);
        assert_eq!(profiles.names[&0], "First");
        assert_eq!(profiles.names[&1], "Second");
        assert!(
            Library::read(&Profiles::path(&root, 0))
                .unwrap()
                .entries
                .is_empty()
        );
        let path = Profiles::path(&root, 1);
        let mut lib = Library::read(&path).unwrap();
        assert_eq!(lib.episode_offsets[&21], 51);
        assert!(lib.light && !lib.system_theme && lib.private && !lib.auto_next);
        assert_eq!(lib.subtitle_colour, [1, 42, 255]);
        assert_eq!(lib.subtitle_percent(), 125);
        assert_eq!(lib.subtitle_language, "off");
        assert_eq!(lib.volume, 65);
        assert_eq!(lib.public_user, "PublicName");
        assert!(!fs::read_to_string(&path).unwrap().contains("do not copy"));
        assert_eq!(lib.list_order, ["Weekend", "Continue watching"]);
        assert_eq!(lib.hidden_lists, ["Friends watching"]);
        assert_eq!(lib.local_positions.len(), 1);
        assert!(lib.local_enabled);
        assert_eq!(lib.local_positions[&folder.join("clip.mp4")], 5.);
        let e = &lib.entries[&21];
        assert_eq!(e.lists, ["Weekend"]);
        assert_eq!(e.sources[&2], (hash, None, 52));
        assert_eq!(e.episode, 2);
        assert_eq!(e.positions[&2], 35.5);
        assert!(!e.positions.contains_key(&6));
        assert!(e.is_watched(4) && !e.is_watched(3));
        lib.volume = 36;
        lib.save(&path).unwrap();
        first_launch(old, &root).unwrap();
        assert_eq!(Library::read(&path).unwrap().volume, 36);
        assert_eq!(fs::read_to_string(old.join("state.json")).unwrap(), state);
        assert_eq!(fs::read_to_string(&paths[1]).unwrap(), doc);
    }

    #[test]
    fn upgrade_preserves_preferences_and_requests_reconnection_without_tokens() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path();
        let root = old.join("native");
        let id = "0123456789abcdef";
        let folder = old.join("profiles").join(id);
        fs::create_dir_all(&folder).unwrap();
        let hash = "ab".repeat(20);
        let key = serde_json::to_string(&(&hash, "Season 1/01.mkv", 500)).unwrap();
        fs::write(
            old.join("state.json"),
            json!({
                "profiles":{"list":[{"id":id,"name":"Movie","malUser":"ExampleMal"}]},
                "markers":{(key):[{"type":"op","start":3.2,"end":94.}]}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(folder.join("profile.json"),json!({
            "settings":{"source":"Nyaa","audio":"ja","subtitles":"","discordPresence":true,"subtitleDelay":90},
            "seriesAudio":{"21":"en-US","0":"eng","44":"invalid"},
            "anilist":{"connected":true,"user":"Example","token":"secret"},
            "progress":{"21:1":{"hash":hash,"file":{"index":5,"path":"Season 1/01.mkv","size":500},"mediaId":21,"title":"Example","episode":1}}
        }).to_string()).unwrap();
        fs::write(folder.join("anilist-token.bin"), b"encrypted").unwrap();
        fs::write(
            old.join("local-files.json"),
            json!({
                "enabled":false,"sources":[{"id":"a","path":old.join("clips")}],
                "progress":{"a:movie.mp4":{"position":5,"duration":30}}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(old.join("Preferences"), json!({"partition":{"per_host_zoom_levels":{"x":{"file:///C:/Nen/index.html":{"zoom_level":-0.5}}}}}).to_string()).unwrap();
        first_launch(old, &root).unwrap();
        let index = Profiles::read(&root).unwrap();
        assert_eq!(index.reconnect[&0]["AniList"], "Example");
        assert_eq!(index.reconnect[&0]["MyAnimeList"], "ExampleMal");
        assert_eq!(index.zoom_steps, -1);
        let files = Profiles::files(&root, 0);
        let lib = Library::read(&files[0]).unwrap();
        assert!(lib.discord_presence);
        assert_eq!(lib.series_audio.len(), 1);
        assert_eq!(lib.audio_for(21), "eng");
        assert_eq!(lib.audio_for(44), "jpn");
        assert_eq!(lib.source_provider, "Nyaa");
        assert_eq!(lib.subtitle_language, "");
        assert_eq!(lib.subtitle_delay, 90.);
        assert_eq!(lib.skip_times[&format!("{hash}:5")]["op"], (3.2, 94.));
        assert!(!lib.local_enabled);
        assert_eq!(lib.folders, [old.join("clips")]);
        assert_eq!(lib.local_positions[&old.join("clips/movie.mp4")], 5.);
        assert_eq!(
            fs::read(folder.join("anilist-token.bin")).unwrap(),
            b"encrypted"
        );
        assert!(!files[1].exists() && !files[2].exists());
        for file in fs::read_dir(&root).unwrap() {
            assert!(
                !fs::read_to_string(file.unwrap().path())
                    .unwrap()
                    .contains("secret")
            );
        }
    }

    #[test]
    fn old_single_profile_keeps_file_audio_and_disabled_subtitles() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path();
        let root = old.join("native");
        fs::write(
            old.join("state.json"),
            json!({
                "settings":{"audio":"","subtitles":"no"},
                "anilist":{"connected":true,"user":"Example"},
                "mal":{"connected":false,"user":"Stale"}
            })
            .to_string(),
        )
        .unwrap();
        first_launch(old, &root).unwrap();
        let index = Profiles::read(&root).unwrap();
        assert_eq!(index.names[&0], "Example");
        assert_eq!(index.reconnect[&0].len(), 1);
        let lib = Library::read(&Profiles::path(&root, 0)).unwrap();
        assert!(lib.audio.is_empty() && !lib.discord_presence);
        assert_eq!(lib.subtitle_language, "off");
    }

    #[test]
    fn profile_id_cannot_escape_legacy_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("native");
        fs::write(
            temp.path().join("state.json"),
            r#"{"profiles":{"active":"..","list":[{"id":"..","name":"Unsafe"}]}}"#,
        )
        .unwrap();
        assert!(first_launch(temp.path(), &root).is_err());
        assert!(!root.exists());
    }
}
