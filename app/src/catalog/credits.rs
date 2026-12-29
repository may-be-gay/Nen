//! Public credits only. Filter personal history on the client after lookup.
use super::*;
use serde_json::{Value, json};
use std::path::Path;

const CREDIT_QUERY: &str = r#"query($id:Int!, $lang:StaffLanguage, $page:Int!){Media(id:$id,type:ANIME){id isAdult characters(sort:[ROLE,RELEVANCE],perPage:50,page:$page){pageInfo{hasNextPage} edges{node{id name{full first} image{medium}} voiceActorRoles(language:$lang){voiceActor{id name{full} image{medium}} dubGroup roleNotes}}} staff(sort:RELEVANCE,perPage:35){edges{node{id name{full} image{medium}} role}} studios{edges{isMain node{id name}}} tags{name rank} externalLinks{site type url}}}"#;
const VOICE_QUERY: &str = r#"query($id:Int!,$page:Int!){Staff(id:$id){characterMedia(sort:POPULARITY_DESC,perPage:50,page:$page){pageInfo{hasNextPage} edges{node{id idMal isAdult title{english romaji} format status episodes seasonYear genres coverImage{large}} characters{id name{full}}}}}}"#;

fn graph(query: &str, vars: Value) -> Result<Value> {
    let bytes = fetch(GRAPH, Some(json!({"query":query,"variables":vars})), &[])?;
    let mut v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if v["errors"].is_array() || !v["data"].is_object() {
        return Err("Credits unavailable".into());
    }
    Ok(v["data"].take())
}
pub fn voice_language(language: &str) -> Option<&'static str> {
    Some(match language.to_ascii_lowercase().as_str() {
        "japanese" | "ja" | "jpn" => "JAPANESE",
        "english" | "en" | "eng" => "ENGLISH",
        "french" | "fr" | "fra" => "FRENCH",
        "german" | "de" | "deu" => "GERMAN",
        "italian" | "it" | "ita" => "ITALIAN",
        "spanish" | "es" | "spa" => "SPANISH",
        "portuguese" | "pt" | "por" => "PORTUGUESE",
        "korean" | "ko" | "kor" => "KOREAN",
        "chinese" | "zh" | "zho" => "CHINESE",
        "hebrew" | "he" | "heb" => "HEBREW",
        "hungarian" | "hu" | "hun" => "HUNGARIAN",
        _ => return None,
    })
}

// Startup only needs the tags for this title. Do not wait for cast or music.
pub fn content_notes(root: &Path, id: u64) -> Result<Value> {
    cached(root, &format!("content-tags-{id}"), 86400, || {
        let mut data = graph(
            "query($id:Int!){Media(id:$id,type:ANIME){id tags{name rank}}}",
            json!({"id":id}),
        )?;
        let media = data["Media"].take();
        if media["id"] != id || !media["tags"].is_array() {
            return Err("Content notes unavailable".into());
        }
        Ok(media)
    })
}

pub fn credits(root: &Path, id: u64, language: &str, page: u32) -> Result<Value> {
    let lang = voice_language(language).ok_or("Track language unavailable")?;
    cached(
        root,
        &format!("credits-v5-{id}-{lang}-{page}"),
        86400,
        || {
            let mut data = graph(CREDIT_QUERY, json!({"id":id,"lang":lang,"page":page}))?;
            let media = data["Media"].take();
            if media["id"] != id || media["isAdult"] != false {
                return Err("No public credits".into());
            }
            Ok(media)
        },
    )
}
pub fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], |v| v.as_slice())
}
pub fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn in_range(ranges: &str, n: u32) -> Option<bool> {
    let mut found = false;
    for part in ranges.split(',') {
        let part = part.trim().replace(['–', '—'], "-");
        let (from, to) = part.split_once('-').unwrap_or((&part, &part));
        let a = from.trim().parse::<u32>().ok()?;
        let b = if to.trim().is_empty() {
            u32::MAX
        } else {
            to.trim().parse().ok()?
        };
        if a == 0 || a > b {
            return None;
        }
        found |= (a..=b).contains(&n);
    }
    Some(found)
}
fn covers(note: &str, ep: u32) -> Option<bool> {
    let note = note.trim().to_ascii_lowercase();
    let range = ["episodes", "episode", "eps", "ep"]
        .iter()
        .find_map(|p| note.strip_prefix(p))?;
    in_range(range.trim_start_matches(['.', ' ', ':']), ep)
}

pub fn cast(media: &Value, ep: Option<u32>) -> Vec<Value> {
    cast_rows(media, ep.as_slice(), false)
}

pub fn cast_for_edit(media: &Value, episodes: &[u32]) -> Vec<Value> {
    cast_rows(media, episodes, true)
}

fn cast_rows(media: &Value, episodes: &[u32], edited: bool) -> Vec<Value> {
    let mut rows = vec![];
    for edge in array(&media["characters"]["edges"]) {
        let name = s(&edge["node"]["name"]["full"]);
        let Some(id) = edge["node"]["id"].as_u64().filter(|id| *id > 0) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let first = s(&edge["node"]["name"]["first"]);
        let given = if first.trim().is_empty() {
            name.split_whitespace().next().unwrap_or(name)
        } else {
            first
        };
        let roles = array(&edge["voiceActorRoles"]);
        let start = rows.len();
        let valid = |actor: &Value| {
            actor["id"].as_u64().is_some_and(|id| id > 0) && !s(&actor["name"]["full"]).is_empty()
        };
        let mut credits: Vec<(&Value, &str, &str, Vec<u32>)> = Vec::new();
        for role in roles {
            let actor = &role["voiceActor"];
            let note = s(&role["roleNotes"]).trim();
            let group = s(&role["dubGroup"]).trim();
            if !valid(actor) {
                continue;
            }
            // A childhood role can have its own episode range. It never replaces
            // the regular actor or a credit for a different dubbing studio.
            let (part, range) = note
                .split_once(';')
                .map_or(("", note), |(part, rest)| (part.trim(), rest.trim()));
            let ranged = covers(range, 1).is_some();
            let label = if ranged { part } else { note };
            if label.chars().any(|c| c.is_ascii_digit()) || ranged && episodes.is_empty() {
                continue;
            }
            // Fan edits can cross a recast or omit episodes between two scenes.
            // Resolve only the listed TV numbers, including temporary replacements.
            let matches: Vec<_> = episodes
                .iter()
                .copied()
                .filter(|&n| {
                    if ranged {
                        return covers(range, n) == Some(true);
                    }
                    !note.is_empty()
                        || !roles.iter().any(|r| {
                            s(&r["dubGroup"]).trim() == group
                                && valid(&r["voiceActor"])
                                && covers(s(&r["roleNotes"]), n) == Some(true)
                        })
                })
                .collect();
            if !episodes.is_empty() && matches.is_empty() {
                continue;
            }
            if let Some((_, _, _, numbers)) = credits
                .iter_mut()
                .find(|(a, g, l, _)| a["id"] == actor["id"] && *g == group && *l == label)
            {
                numbers.extend(matches);
                numbers.sort_unstable();
                numbers.dedup();
            } else {
                credits.push((actor, group, label, matches));
            }
        }
        for (actor, group, label, numbers) in credits {
            let mut explain = Vec::new();
            if !group.is_empty() {
                explain.push(group);
            }
            if !label.is_empty() {
                explain.push(label);
            }
            let tv;
            if edited && !numbers.is_empty() && numbers.len() < episodes.len() {
                tv = format!(
                    "TV {}",
                    numbers
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                explain.push(&tv);
            } else if label.is_empty()
                && !edited
                && episodes.first().is_some_and(|&n| {
                    roles.iter().any(|r| {
                        r["voiceActor"]["id"] == actor["id"]
                            && s(&r["dubGroup"]).trim() == group
                            && covers(s(&r["roleNotes"]), n) == Some(true)
                    })
                })
            {
                explain.push("This episode");
            } else if explain.is_empty() && (edited || roles.len() > 1) {
                explain.push("Series credit")
            }
            rows.push(json!({"name":name,"given":given,"id":id,"picture":edge["node"]["image"]["medium"],"actor":actor["name"]["full"],"actor_id":actor["id"],"actor_picture":actor["image"]["medium"],"note":explain.join(" · ")}));
        }
        rows[start..].sort_by_key(|r| match s(&r["note"]) {
            "This episode" => 0,
            "" | "Series credit" => 1,
            n if n.starts_with("TV ") => 0,
            _ => 2,
        });
    }
    rows
}

pub fn roles(root: &Path, id: u64, page: u32) -> Result<Value> {
    voice_credits(root, id, page, false)
}
pub fn new_roles(root: &Path, id: u64) -> Result<Value> {
    voice_credits(root, id, 1, true)
}
fn voice_credits(root: &Path, id: u64, page: u32, latest: bool) -> Result<Value> {
    cached(
        root,
        &format!("voice-roles-v2-{id}-{page}-{latest}"),
        if latest { 86400 } else { 3 * 86400 },
        || {
            let query = if latest {
                VOICE_QUERY.replace("POPULARITY_DESC", "START_DATE_DESC")
            } else {
                VOICE_QUERY.into()
            };
            let mut data = graph(&query, json!({"id":id,"page":page}))?;
            let roles = data["Staff"]["characterMedia"].take();
            if !roles["edges"].is_array() {
                return Err("No voice credits".into());
            }
            Ok(roles)
        },
    )
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Works {
    pub titles: Vec<(Anime, String)>,
    pub more: bool,
}

pub fn works(root: &Path, studio: bool, id: u64, page: u32) -> Result<Works> {
    let key = if studio { "studio" } else { "staff" };
    cached(
        root,
        &format!("credits-v2-{key}-{id}-{page}"),
        86400,
        || {
            let fields = "id idMal isAdult title{english romaji} format status episodes duration seasonYear genres coverImage{large}";
            let query=if studio{
            "query($id:Int!,$page:Int!){Studio(id:$id){media(sort:START_DATE_DESC,perPage:50,page:$page){pageInfo{hasNextPage} edges{isMainStudio node{FIELDS}}}}}"
        }else{
            "query($id:Int!,$page:Int!){Staff(id:$id){staffMedia(type:ANIME,sort:START_DATE_DESC,perPage:50,page:$page){pageInfo{hasNextPage} edges{staffRole node{FIELDS}}}}}"
        }.replace("FIELDS",fields);
            let data = graph(&query, json!({"id":id,"page":page}))?;
            let rows = if studio {
                &data["Studio"]["media"]
            } else {
                &data["Staff"]["staffMedia"]
            };
            if !rows["edges"].is_array() {
                return Err("Credits unavailable".into());
            }
            let titles = array(&rows["edges"])
                .iter()
                .filter_map(|edge| {
                    if edge["node"]["isAdult"] != false {
                        return None;
                    }
                    let a = parse(&edge["node"])?;
                    let role = if !studio {
                        s(&edge["staffRole"])
                    } else if edge["isMainStudio"] == true {
                        "Main studio"
                    } else {
                        "Supporting studio"
                    };
                    Some((a, role.to_string()))
                })
                .collect();
            Ok(Works {
                titles,
                more: rows["pageInfo"]["hasNextPage"] == true,
            })
        },
    )
}

// MyAnimeList lists song credits and TV episode ranges. Never request audio.
pub fn themes(root: &Path, mal: u64) -> Result<Value> {
    if mal == 0 {
        return Err("No title mapping".into());
    }
    cached(root, &format!("themes-{mal}"), 86400, || {
        let bytes = fetch(
            &format!(
                "https://api.myanimelist.net/v2/anime/{mal}?fields=opening_themes,ending_themes"
            ),
            None,
            &[
                "--max-time",
                "5",
                "-H",
                &format!("X-MAL-CLIENT-ID: {}", crate::app::mal_client_id()),
            ],
        )?;
        let data: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if data["id"] != mal {
            return Err("Title mismatch".into());
        }
        Ok(data)
    })
}
// Keep the player action on known official sites. Never open a URL supplied by a track.
pub fn artist_site(name: &str) -> Option<&'static str> {
    Some(match name {
        "Hiroshi Kitadani" => "https://kitadani-hiroshi.com/",
        "Maki Otsuki" => "https://makiotsuki.com/",
        "GRe4N BOYZ" => "https://gre4n-boyz.com/",
        "muque" => "https://muque.jp/",
        "Linked Horizon" => "https://linked-horizon.com/",
        "SEKAI NO OWARI" => "https://sekainoowari.jp/",
        "LiSA" => "https://www.lxixsxa.com/",
        "YOASOBI" => "https://www.yoasobi-music.jp/",
        "Da-iCE" => "https://da-ice.jp/",
        "MAN WITH A MISSION" => "https://www.mwamjapan.info/",
        _ => return None,
    })
}
pub fn music_search(song: &Value) -> Option<String> {
    let (title, artist) = (s(&song["title"]).trim(), s(&song["artist"]).trim());
    if title.is_empty() || artist.is_empty() || title.len() + artist.len() > 512 {
        return None;
    }
    let mut url = url::Url::parse("https://music.apple.com/search").ok()?;
    url.query_pairs_mut()
        .append_pair("term", &format!("{title} {artist}"));
    Some(url.into())
}

// Keep series-only tracks in the music browser. Playback labels require
// an explicit, unambiguous TV episode match.
pub fn theme_list(data: &Value) -> Vec<Value> {
    let mut rows = vec![];
    let Some(id) = data["id"].as_u64().filter(|id| *id > 0) else {
        return rows;
    };
    for (key, kind) in [("opening_themes", "Opening"), ("ending_themes", "Ending")] {
        for item in array(&data[key]) {
            if item["anime_id"] != id {
                continue;
            }
            let text = s(&item["text"]).trim();
            let (label, range) = text
                .strip_suffix(')')
                .and_then(|t| t.rsplit_once('('))
                .filter(|(_, range)| covers(range, 1).is_some())
                .unwrap_or((text, ""));
            let label = label
                .strip_prefix('#')
                .and_then(|t| t.split_once(':'))
                .map_or(label, |(_, r)| r)
                .trim();
            let Some((song, artist)) = label.rsplit_once(" by ") else {
                continue;
            };
            let short = |name: &str| {
                name.split(" (")
                    .next()
                    .unwrap_or("")
                    .trim_matches([' ', '"'])
                    .to_string()
            };
            let (title, artist) = (short(song), short(artist));
            if title.is_empty() || artist.is_empty() {
                continue;
            }
            let site = artist_site(&artist).is_some();
            rows.push(
                json!({"kind":kind,"title":title,"artist":artist,"site":site,"episodes":range}),
            );
        }
    }
    rows
}

pub fn episode_themes(tracks: &[Value], ep: u32) -> Vec<&Value> {
    ["Opening", "Ending"]
        .into_iter()
        .filter_map(|kind| {
            let mut exact = tracks.iter().filter(|song| {
                song["kind"] == kind && covers(s(&song["episodes"]), ep) == Some(true)
            });
            let first = exact.next()?;
            exact.next().is_none().then_some(first)
        })
        .collect()
}

pub fn songs(data: &Value, ep: u32) -> Vec<Value> {
    episode_themes(&theme_list(data), ep)
        .into_iter()
        .cloned()
        .collect()
}

/// Only link an exact episode discussion. Never render untrusted forum text.
pub fn discussion(root: &Path, id: u64, episode: u32) -> Result<Option<u64>> {
    const QUERY: &str = r#"query($id:Int!,$search:String!){Page(perPage:12){threads(mediaCategoryId:$id,search:$search){id title mediaCategories{id}}}}"#;
    cached(root, &format!("talk-{id}-{episode}"), 21600, || {
        let search = format!("Episode {episode} Discussion");
        let data = graph(QUERY, json!({"id":id,"search":search}))?;
        Ok(thread_id(&data, id, episode))
    })
}
pub(super) fn thread_id(data: &Value, id: u64, episode: u32) -> Option<u64> {
    let suffix = format!("episode {episode} discussion");
    array(&data["Page"]["threads"]).iter().find_map(|row| {
        let title = s(&row["title"]).trim().to_ascii_lowercase();
        let categories = array(&row["mediaCategories"]);
        let lead = title.strip_suffix(&suffix)?;
        if !lead.is_empty() && !lead.ends_with(' ')
            || categories.len() != 1
            || categories[0]["id"] != id
        {
            return None;
        }
        row["id"].as_u64().filter(|n| *n > 0)
    })
}
