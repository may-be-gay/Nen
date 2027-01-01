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
        sync_ids: BTreeMap::new(),
        avatars: BTreeMap::new(),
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
