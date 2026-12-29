//! Follow AniList's anime timeline. A branch can add an optional film without
//! recursively importing a whole crossover franchise.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[path = "story_order.rs"]
mod story_order;
use story_order::{Part, Paths, Story, paths_for, story_for};
pub(super) use story_order::{TRAIN_FILM, TRAIN_TV};

// Prefer a direct timeline link if another title also has a weaker link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Role {
    Main,
    Recap,
    Alternate,
    Side,
    SpinOff,
    Other,
}

fn role(kind: &str, format: &str) -> Option<Role> {
    Some(match kind {
        "SEQUEL" | "PREQUEL" | "PARENT" => Role::Main,
        "SUMMARY" | "COMPILATION" => Role::Recap,
        "ALTERNATIVE" => Role::Alternate,
        "SIDE_STORY" => Role::Side,
        "SPIN_OFF" => Role::SpinOff,
        "OTHER" | "CONTAINS" if matches!(format, "MOVIE" | "OVA") => Role::Other,
        _ => return None,
    })
}

fn allowed(a: &Anime, adult: bool) -> bool {
    a.id != 0
        && a.format != "MUSIC"
        && !a.title.is_empty()
        && (adult || !a.adult && !a.genres.iter().any(|g| g == "Ecchi"))
}

pub(super) fn available(a: &Anime, adult: bool) -> bool {
    story_for(a.id).is_some()
        || a.related
            .iter()
            .any(|(kind, item)| role(kind, &item.format).is_some() && allowed(item, adult))
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Title {
    pub anime: Anime,
    pub role: Role,
    // Unknown dates sort last. An incomplete month or day stays in its year.
    date: [u32; 3],
}

impl Title {
    fn local(a: &Anime, role: Role) -> Self {
        let mut anime = a.clone();
        anime.related.clear();
        let year = if a.year == 0 { u32::MAX } else { a.year };
        Self {
            anime,
            role,
            date: [year, 13, 32],
        }
    }

    fn from_node(node: &Value, role: Role, adult: bool) -> Option<Self> {
        if node["type"] != "ANIME" || (!adult && node["isAdult"] != false) {
            return None;
        }
        let mut anime = catalog::parse(node)?;
        if !allowed(&anime, adult) {
            return None;
        }
        let start = &node["startDate"];
        let number = |field: &str, max: u32| {
            start[field]
                .as_u64()
                .filter(|&n| n > 0 && n <= max as u64)
                .map(|n| n as u32)
        };
        anime.year = number("year", 9999).unwrap_or(anime.year);
        let year = if anime.year == 0 {
            u32::MAX
        } else {
            anime.year
        };
        Some(Self {
            anime,
            role,
            date: [
                year,
                number("month", 12).unwrap_or(13),
                number("day", 31).unwrap_or(32),
            ],
        })
    }
}

const PAGE: usize = 12;
const QUERY: &str = r#"query($ids:[Int],$adult:Boolean,$excluded:[String]){
    Page(perPage:12){media(type:ANIME,id_in:$ids,isAdult:$adult,genre_not_in:$excluded){
        ...Title
        relations{edges{relationType(version:2) node{...Title}}}
    }}
}
fragment Title on Media {
    id idMal type title{english romaji} format startDate{year month day}
    seasonYear status episodes nextAiringEpisode { episode airingAt } source isAdult coverImage{large} genres
}"#;

fn parse_page(mut value: Value, adult: bool) -> Result<Vec<Title>> {
    if value["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err("Could not check related titles".into());
    }
    let media = value["data"]["Page"]["media"]
        .as_array_mut()
        .ok_or("No related titles available")?;
    // A full page of optional entries can be hidden by the catalog filters.
    // Still advance the queue so remaining steps can load.
    if media.is_empty() && !adult {
        return Ok(Vec::new());
    }
    let mut titles = Vec::new();
    for node in media {
        // Only keep flat records. A title click loads its normal details.
        let edges = node["relations"].take();
        let Some(title) = Title::from_node(node, Role::Main, adult) else {
            continue;
        };
        titles.push(title);
        for edge in edges["edges"].as_array().into_iter().flatten() {
            let child = &edge["node"];
            if let Some(role) = role(
                edge["relationType"].as_str().unwrap_or(""),
                child["format"].as_str().unwrap_or(""),
            ) && let Some(item) = Title::from_node(child, role, adult)
            {
                titles.push(item);
            }
        }
    }
    if titles.is_empty() {
        return Err("No related titles available".into());
    }
    Ok(titles)
}

fn variables(ids: &[u64], adult: bool) -> Value {
    // AniList treats explicit null filters differently from omitted ones.
    if adult {
        json!({"ids": ids})
    } else {
        json!({"ids": ids, "adult": false, "excluded": ["Ecchi"]})
    }
}

fn page(ids: &[u64], adult: bool, cache: Option<&Path>) -> Result<Vec<Title>> {
    let load = || {
        let body = json!({"query": QUERY, "variables": variables(ids, adult)});
        let bytes = catalog::fetch(
            "https://graphql.anilist.co",
            Some(body),
            &["--max-time", "10"],
        )?;
        parse_page(
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
            adult,
        )
    };
    if let Some(root) = cache {
        let ids = ids.iter().map(u64::to_string).collect::<Vec<_>>().join("-");
        catalog::cached(root, &format!("order-v2-{adult}-{ids}"), 86_400, load)
    } else {
        load()
    }
}

#[derive(Clone, Default)]
pub(super) struct Guide {
    pub titles: Vec<Title>,
    queue: Vec<u64>,
    visited: HashSet<u64>,
    story: Option<Story>,
}

impl Guide {
    pub fn new(a: &Anime, adult: bool) -> Self {
        let mut g = Self {
            story: story_for(a.id),
            ..Default::default()
        };
        // Start from data already on the page. This also gives an offline
        // fallback if the first request fails and the disk cache is empty.
        g.enqueue(a.id);
        g.add(Title::local(a, Role::Main));
        if let Some(series) = g.story {
            for part in series {
                g.enqueue(part.id);
            }
            for (_, path) in paths_for(series) {
                for part in *path {
                    g.enqueue(part.id);
                }
            }
        }
        for (kind, item) in &a.related {
            if let Some(role) = role(kind, &item.format)
                && allowed(item, adult)
            {
                g.add(Title::local(item, role));
            }
        }
        g.sort();
        g
    }

    fn enqueue(&mut self, id: u64) {
        if !self.visited.contains(&id) && !self.queue.contains(&id) {
            self.queue.push(id);
        }
    }

    fn add(&mut self, mut item: Title) {
        let id = item.anime.id;
        // AniList also links recap films to one another as sequels. Keep
        // those separate from the original TV sequence in the Next hint.
        match id {
            20691 | 20692 | 100465 | 119113 => item.role = Role::Recap,
            101343 | 101344 | 98873 | 98874 | 192809 | 204066 | 179998 => item.role = Role::Recap,
            _ => {
                if let Some(story) = self.story {
                    // A direct lookup returns every title as a root node. It can
                    // still be optional, or mix main episodes and bonus episodes.
                    if story.iter().any(|p| p.id == id) {
                        item.role = if story.iter().any(|p| p.id == id && !p.optional) {
                            Role::Main
                        } else {
                            Role::Side
                        };
                    } else if item.role == Role::Main && story_for(id).is_some() {
                        item.role = Role::Alternate;
                    }
                }
            }
        }
        if item.role == Role::Main {
            self.enqueue(id);
        }
        if let Some(previous) = self.titles.iter_mut().find(|s| s.anime.id == id) {
            item.role = item.role.min(previous.role);
            *previous = item;
        } else {
            self.titles.push(item);
        }
    }

    fn sort(&mut self) {
        self.titles.sort_unstable_by_key(|s| (s.date, s.anime.id));
    }

    pub fn has_more(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn advance(
        &mut self,
        adult: bool,
        cache: Option<&Path>,
        offline: &catalog::offline::Store,
    ) -> Result<()> {
        let mut ids = self.queue.iter().copied().take(PAGE).collect::<Vec<_>>();
        ids.sort_unstable();
        let result = match page(&ids, adult, cache) {
            Ok(result) => result,
            Err(error) => {
                // Only fill IDs from Nen's curated guide. Similar names do
                // not identify a sequel, a film or its place in story order.
                if self.story.is_none() {
                    return Err(error);
                }
                let mut titles = if self.visited.is_empty() {
                    self.titles.clone()
                } else {
                    Vec::new()
                };
                for &id in &ids {
                    if !self.titles.iter().any(|t| t.anime.id == id)
                        && let Some(a) = offline.title(id, adult)
                        && allowed(&a, adult)
                    {
                        titles.push(Title::local(&a, Role::Main));
                    }
                }
                if titles.is_empty()
                    && !ids
                        .iter()
                        .any(|id| self.titles.iter().any(|t| t.anime.id == *id))
                {
                    return Err(error);
                }
                titles
            }
        };
        self.apply(&ids, result);
        Ok(())
    }

    fn apply(&mut self, ids: &[u64], result: Vec<Title>) {
        if self.visited.is_empty() {
            self.titles.clear();
        }
        self.visited.extend(ids.iter().copied());
        self.queue.drain(..ids.len());
        for title in result {
            self.add(title);
        }
        self.sort();
    }

    pub fn has_story(&self) -> bool {
        self.story.is_some()
    }

    pub fn paths(&self) -> Paths {
        self.story.map(paths_for).unwrap_or_default()
    }

    pub fn default_path(&self) -> Option<usize> {
        self.paths()
            .iter()
            .position(|(_, path)| Some(*path) == self.story)
    }

    fn selected_story(&self, path: Option<usize>) -> Option<Story> {
        path.and_then(|i| self.paths().get(i).map(|(_, series)| *series))
            .or(self.story)
    }

    pub fn order(&self, story: bool, path: Option<usize>) -> Vec<Row<'_>> {
        let Some(series) = self.selected_story(path).filter(|_| story) else {
            return self
                .titles
                .iter()
                .enumerate()
                .map(|(i, item)| Row {
                    item,
                    part: None,
                    number: i + 1,
                    gap: false,
                })
                .collect();
        };
        let mut rows = Vec::with_capacity(series.len());
        let mut gap = false;
        for (i, step) in series.chunk_by(|_, part| part.alternate).enumerate() {
            let before = rows.len();
            for part in step {
                if let Some(item) = self.find(part.id) {
                    rows.push(Row {
                        item,
                        part: Some(part),
                        number: i + 1,
                        gap,
                    });
                    gap = false;
                }
            }
            // Missing one of two versions still leaves a complete path.
            if rows.len() == before && !step[0].optional {
                gap = true;
            }
        }
        rows
    }

    fn find(&self, id: u64) -> Option<&Title> {
        self.titles.iter().find(|t| t.anime.id == id)
    }

    pub fn missing_parts(&self, path: Option<usize>) -> bool {
        self.selected_story(path).is_some_and(|parts| {
            parts
                .chunk_by(|_, part| part.alternate)
                .any(|step| !step[0].optional && step.iter().all(|p| self.find(p.id).is_none()))
        })
    }
}

// A title can reappear in the same timeline. The episode span belongs to
// the row, never to the catalog title or its AniList progress.
#[derive(Clone, Copy)]
pub(super) struct Row<'a> {
    item: &'a Title,
    pub part: Option<&'static Part>,
    pub number: usize,
    pub gap: bool,
}

impl std::ops::Deref for Row<'_> {
    type Target = Title;
    fn deref(&self) -> &Title {
        self.item
    }
}

impl Row<'_> {
    pub fn is_main(&self) -> bool {
        self.part.map_or(self.role == Role::Main, |p| !p.optional)
    }

    pub fn contains(&self, episode: u32) -> bool {
        self.part
            .is_none_or(|p| p.first <= episode && (p.last == 0 || episode <= p.last))
    }

    pub fn start(&self) -> Option<u32> {
        self.part.map(|p| p.first).filter(|&n| n > 0)
    }

    pub fn range_label(&self) -> Option<String> {
        let part = self.part?;
        let start = self.start()?;
        Some(match part.last {
            0 => format!("Episode {start} onward"),
            end if end == start => format!("Episode {start}"),
            end => format!("Episodes {start}–{end}"),
        })
    }
}

pub(super) fn following(
    id: u64,
    covered: std::ops::RangeInclusive<u32>,
    final_ep: bool,
    path: Option<usize>,
) -> Vec<Part> {
    let Some(story) = story_for(id) else {
        return vec![];
    };
    let story = path
        .and_then(|p| paths_for(story).get(p))
        .map_or(story, |(_, s)| s);
    let Some(current) = story.iter().position(|p| {
        p.id == id
            && *covered.start() >= p.first
            && (covered.contains(&p.last) || p.last == 0 && final_ep)
    }) else {
        return vec![];
    };
    let mut steps = vec![];
    for group in story[current + 1..].chunk_by(|_, p| p.alternate) {
        if steps.is_empty() && group[0].alternate {
            continue;
        }
        let mut next = group[0];
        // A run of confirmed fillers can cross more than one film placement.
        // Keep the films optional and resume the main series after the gap.
        if next.id == id && next.first > 0 && next.first <= *covered.end() {
            if next.last != 0 && next.last <= *covered.end() || final_ep {
                continue;
            }
            next.first = covered.end().saturating_add(1);
        }
        steps.push(next);
        steps.extend_from_slice(&group[1..]);
        if !next.optional {
            break;
        }
    }
    steps
}
