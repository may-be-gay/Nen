use crate::{
    catalog::{Result, fetch, parse},
    library::{Anime, Entry},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Friends {
    pub titles: Vec<Anime>,
    #[serde(default)]
    pub avatars: BTreeMap<String, (u64, String)>,
    pub users: BTreeMap<u64, Vec<String>>,
}
fn query(query: &str, vars: Value) -> Result<Value> {
    let b = fetch(
        "https://graphql.anilist.co",
        Some(json!({"query":query,"variables":vars})),
        &[],
    )?;
    let v: Value = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    if v["data"].is_null() {
        return Err(v["errors"][0]["message"]
            .as_str()
            .unwrap_or("AniList request failed")
            .into());
    }
    Ok(v["data"].clone())
}
pub fn list(user: &str) -> Result<Vec<Entry>> {
    let v = query(
        "query($user:String!){MediaListCollection(userName:$user,type:ANIME){lists{entries{status progress updatedAt media{id idMal title{romaji english} status coverImage{large} episodes format genres averageScore seasonYear description(asHtml:false)}}}}}",
        json!({"user":user}),
    )?;
    let mut entries = BTreeMap::new();
    for group in v["MediaListCollection"]["lists"]
        .as_array()
        .ok_or("No public list available")?
    {
        for row in group["entries"].as_array().into_iter().flatten() {
            if let Some(a) = parse(&row["media"]) {
                let count = row["progress"].as_u64().unwrap_or(0) as u32;
                entries.insert(
                    a.id,
                    Entry {
                        anime: a,
                        status: row["status"].as_str().unwrap_or("").into(),
                        progress: count,
                        episode: count.saturating_add(1),
                        updated: row["updatedAt"].as_u64().unwrap_or(0),
                        ..Default::default()
                    },
                );
            }
        }
    }
    Ok(entries.into_values().collect())
}
pub fn friends(user: &str) -> Result<Friends> {
    let id = query(
        "query($name:String!){User(name:$name){id}}",
        json!({"name":user}),
    )?["User"]["id"]
        .as_u64()
        .ok_or("Unknown AniList user")?;
    let mut ids = vec![];
    let mut page = 1;
    loop {
        let p = query(
            "query($id:Int!,$p:Int!){Page(page:$p,perPage:50){pageInfo{hasNextPage} following(userId:$id){id}}}",
            json!({"id":id,"p":page}),
        )?;
        ids.extend(
            p["Page"]["following"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["id"].as_u64()),
        );
        if p["Page"]["pageInfo"]["hasNextPage"] != true {
            break;
        }
        page += 1;
    }
    let mut out = Friends::default();
    for chunk in ids.chunks(50) {
        let mut page = 1;
        loop {
            let p = query(
                "query($ids:[Int],$p:Int!){Page(page:$p,perPage:50){pageInfo{hasNextPage} mediaList(userId_in:$ids,type:ANIME,status_in:[CURRENT,REPEATING],sort:UPDATED_TIME_DESC){user{id name avatar{medium}} media{id idMal title{english romaji} isAdult status coverImage{large} format seasonYear averageScore episodes genres}}}}",
                json!({"ids":chunk,"p":page}),
            )?;
            for row in p["Page"]["mediaList"].as_array().into_iter().flatten() {
                if row["media"]["isAdult"] == true {
                    continue;
                }
                if let (Some(a), Some(name)) = (parse(&row["media"]), row["user"]["name"].as_str())
                {
                    if let (Some(id), Some(url)) = (
                        row["user"]["id"].as_u64(),
                        row["user"]["avatar"]["medium"].as_str(),
                    ) {
                        out.avatars.insert(name.to_owned(), (id, url.into()));
                    }
                    let users = out.users.entry(a.id).or_default();
                    if users.is_empty() {
                        out.titles.push(a)
                    }
                    if !users.iter().any(|s| s == name) {
                        users.push(name.into())
                    }
                }
            }
            if p["Page"]["pageInfo"]["hasNextPage"] != true {
                break;
            }
            page += 1;
        }
    }
    Ok(out)
}
