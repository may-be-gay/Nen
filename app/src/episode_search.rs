//! Episode matches live alongside normal title results. A numeric suffix can
//! also be a season number, a film number or part of the title itself.
use super::*;
use crate::episodes::metadata;

#[derive(Clone)]
pub(super) struct Hit {
    anime: Anime,
    n: u32,
    name: String,
    thumbnail: String,
    edit: Option<&'static Edit>,
}

impl Hit {
    fn preview_number(&self) -> Option<u32> {
        match self.edit {
            Some(edit) => edit.preview_episode(),
            None => Some(self.n),
        }
    }

    fn fill_preview(&mut self, rows: &[crate::episodes::Episode]) {
        let Some(n) = self.preview_number() else {
            return;
        };
        if let Some(ep) = rows.iter().find(|ep| ep.number == n) {
            if !ep.thumbnail.is_empty() {
                self.thumbnail.clone_from(&ep.thumbnail);
            }
            if self.edit.is_none() && self.name.is_empty() {
                self.name.clone_from(&ep.title);
            }
        }
    }
}

fn target(text: &str) -> Option<(&str, Option<u32>, u32)> {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let res = RE.get_or_init(|| {
        regex_lite::Regex::new(
            r"(?i)^(.+?)\s+(?:(?:season|s)\s*0*(\d{1,2})\s*)?(?:episode|ep|e|#)?\s*0*(\d{1,5})$",
        )
        .unwrap()
    });
    let c = res.captures(text.trim())?;
    let number = c[3].parse().ok()?;
    (number > 0).then(|| {
        (
            c.get(1).unwrap().as_str().trim(),
            c.get(2).and_then(|m| m.as_str().parse().ok()),
            number,
        )
    })
}
fn fits(a: &Anime, season: Option<u32>, n: u32) -> bool {
    if a.id == 0
        || a.format == "MOVIE"
        || n == 0
        || n > a.episode_total().unwrap_or_else(|| a.row_count())
        || a.upcoming(n, now())
    {
        return false;
    }
    let Some(want) = season else { return true };
    let mut labels = std::iter::once(&a.title)
        .chain(&a.aliases)
        .filter_map(|s| catalog::sources::season_label(s));
    if let Some(actual) = labels.next() {
        return actual == want && labels.all(|n| n == want);
    }
    want == 1
        && !catalog::sources::sequel_title(&a.title)
        && !a.related.iter().any(|(kind, _)| kind == "PREQUEL")
}
fn edit_number(id: u64, season: Option<u32>, n: u32) -> Option<&'static Edit> {
    // The edit catalogs use one continuous list. TV seasons and edit arcs
    // are not interchangeable, so never silently drop a supplied season.
    if season.is_some() {
        return None;
    }
    edits::catalog(id).get(n.checked_sub(1)? as usize)
}
fn text(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}
fn push_hits(rows: &mut Vec<Hit>, a: &Anime, n: u32, name: &str) {
    if n == 0
        || rows
            .iter()
            .any(|r| r.anime.id == a.id && r.n == n && r.edit.is_none())
    {
        return;
    }
    rows.push(Hit {
        anime: a.clone(),
        n,
        name: name.to_owned(),
        thumbnail: String::new(),
        edit: None,
    });
    for e in edits::catalog(a.id)
        .iter()
        .filter(|e| e.episodes.contains(&n))
    {
        if rows
            .iter()
            .any(|r| r.anime.id == a.id && r.edit.is_some_and(|v| v.id == e.id))
        {
            continue;
        }
        rows.push(Hit {
            anime: a.clone(),
            n,
            name: String::new(),
            thumbnail: String::new(),
            edit: Some(e),
        });
    }
}
struct SearchTitle {
    anime: Anime,
    progress: u32,
    watched: HashSet<u32>,
    titles: Arc<std::collections::BTreeMap<u32, String>>,
}
impl SearchTitle {
    fn can_show(&self, n: u32, hidden: bool) -> bool {
        !hidden || n <= self.progress || self.watched.contains(&n)
    }
}
impl App {
    pub(super) fn find_episodes(&mut self, ctx: &Context, q: &str) {
        self.discover.episodes = Arc::default();
        self.discover.episodes_pending = false;
        if self.pageno != 1 || q.chars().count() < 3 {
            return;
        }
        let raw = text(q);
        if raw.is_empty() {
            return;
        }
        let mut titles = Vec::new();
        if !self.lib.private {
            titles.extend(self.lib.entries.values().filter(|e| {
                !e.anime.adult
                    && (self.lib.show_adult || !e.anime.genres.iter().any(|g| g == "Ecchi"))
            }));
        }
        titles.sort_by_key(|e| std::cmp::Reverse(e.updated));
        let mut cache = Vec::with_capacity(titles.len() + self.discover.visited.len());
        if !self.lib.private {
            for a in &self.discover.visited {
                if !self.lib.entries.contains_key(&a.id)
                    && (self.lib.show_adult || !a.genres.iter().any(|g| g == "Ecchi"))
                {
                    cache.push(SearchTitle {
                        anime: a.as_ref().clone(),
                        progress: 0,
                        watched: HashSet::new(),
                        titles: Arc::default(),
                    });
                }
            }
        }
        let hidden = self.lib.spoiler_protection;
        for e in titles {
            if e.anime.id != 0 {
                let a = &e.anime;
                let a = Anime {
                    id: a.id,
                    mal: a.mal,
                    title: a.title.clone(),
                    aliases: a.aliases.clone(),
                    cover: a.cover.clone(),
                    episodes: a.episodes,
                    format: a.format.clone(),
                    year: a.year,
                    genres: a.genres.clone(),
                    next_airing: a.next_airing,
                    next_episode: a.next_episode,
                    airing_status: a.airing_status.clone(),
                    total_known: a.total_known,
                    minutes: a.minutes,
                    catalog_only: a.catalog_only,
                    related: a
                        .related
                        .iter()
                        .filter(|(r, _)| r == "PREQUEL")
                        .take(1)
                        .cloned()
                        .collect(),
                    ..Default::default()
                };
                let played = if hidden {
                    e.watched.iter().copied().collect::<HashSet<_>>()
                } else {
                    HashSet::new()
                };
                cache.push(SearchTitle {
                    anime: a,
                    progress: e.progress,
                    watched: played,
                    titles: e.episode_titles.clone(),
                });
            }
        }
        self.discover.episodes_pending = true;
        let q = q.to_owned();
        let private = self.lib.private;
        let (root, offline, adult, id) = (
            self.root.clone(),
            self.offline.clone(),
            self.lib.show_adult,
            self.catalog_id,
        );
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.work(ctx, move || {
            let mut matches = Vec::new();
            if let Some((title, season, n)) = target(&q) {
                let (phrase, edited) = match text(title).as_str() {
                    "onepace" => ("One Piece", Some(edits::ONE_PIECE)),
                    "concentratedbleach" => ("Bleach", Some(edits::BLEACH)),
                    _ => (title, None),
                };
                let mut candidates = catalog::suggestions(phrase, adult)
                    .or_else(|_| {
                        offline
                            .page(
                                catalog::Filters {
                                    adult,
                                    ..Default::default()
                                },
                                phrase,
                                1,
                                12,
                                &[],
                            )
                            .map(|p| p.into_parts(1).0)
                    })
                    .unwrap_or_default();
                let normalized = text(phrase);
                for item in &cache {
                    let a = &item.anime;
                    if std::iter::once(&a.title)
                        .chain(&a.aliases)
                        .any(|t| text(t).contains(&normalized))
                        && !candidates.iter().any(|c| c.id == a.id)
                    {
                        candidates.push(a.clone())
                    }
                }
                for a in &candidates {
                    if let Some(id) = edited {
                        if id == a.id
                            && let Some(e) = edit_number(id, season, n)
                        {
                            matches.push(Hit {
                                anime: a.clone(),
                                n,
                                name: String::new(),
                                thumbnail: String::new(),
                                edit: Some(e),
                            });
                        }
                    } else if fits(a, season, n) {
                        push_hits(&mut matches, a, n, "")
                    }
                    if matches.len() >= 10 {
                        break;
                    }
                }
            }
            let numbered = !matches.is_empty();
            for item in &cache {
                if matches.len() >= 12 {
                    break;
                }
                for (&n, title) in item.titles.iter() {
                    if item.can_show(n, hidden) && text(title).contains(&raw) {
                        push_hits(&mut matches, &item.anime, n, title);
                        if matches.len() >= 12 {
                            break;
                        }
                    }
                }
            }
            if !numbered && matches.len() < 10 && !cache.is_empty() {
                let index = metadata::SearchCache::scan(&root);
                for item in &cache {
                    let a = &item.anime;
                    if matches.len() >= 10 {
                        break;
                    }
                    let rows = index.rows(&root, a.id, a.mal);
                    for ep in &rows {
                        if ep.number > 0
                            && !a.upcoming(ep.number, now())
                            && a.episode_total().is_none_or(|n| ep.number <= n)
                            && item.can_show(ep.number, hidden)
                            && text(&ep.title).contains(&raw)
                        {
                            let start = matches.len();
                            push_hits(&mut matches, a, ep.number, &ep.title);
                            for hit in &mut matches[start..] {
                                hit.fill_preview(&rows);
                            }
                        }
                        if matches.len() >= 10 {
                            break;
                        }
                    }
                }
            }
            // Keep the catalog ranking. Present each series as one group, even
            // when both a number and a title search returned matches for it.
            let mut order = std::collections::HashMap::new();
            for hit in &matches {
                let rank = order.len();
                order.entry(hit.anime.id).or_insert(rank);
            }
            matches.sort_by_key(|hit| order[&hit.anime.id]);
            matches.truncate(12);
            if !private {
                // A numbered search needs at most one cached page per episode,
                // not a scan of every title and page in the user's library.
                let mut pages = std::collections::HashMap::new();
                for hit in &mut matches {
                    if !hit.thumbnail.is_empty() || hit.edit.is_some_and(|e| e.still.is_some()) {
                        continue;
                    }
                    if let Some(n) = hit.preview_number() {
                        let a = &hit.anime;
                        let page = metadata::page(n);
                        let rows = pages
                            .entry((a.id, page))
                            .or_insert_with(|| metadata::cached_rows(&root, a.id, a.mal, page));
                        hit.fill_preview(rows);
                    }
                }
                // Return the matches immediately. Only fetch missing details
                // for the first direct episode match. Late replies carry the
                // same search ID, so they cannot replace a newer search.
                if numbered
                    && let Some(first) = matches.first()
                    && first.edit.is_none()
                    && (first.name.is_empty() || first.thumbnail.is_empty())
                {
                    let a = &first.anime;
                    let page = metadata::page(first.n);
                    if tx.send(Msg::EpisodeMatches(id, matches.clone())).is_ok() {
                        repaint.request_repaint();
                        let data = metadata::Lookup::default().load(&root, a, page, false, |_| {});
                        let series = a.id;
                        for hit in matches.iter_mut().take_while(|h| h.anime.id == series) {
                            hit.fill_preview(&data.rows);
                        }
                    }
                }
            }
            Msg::EpisodeMatches(id, matches)
        })
    }
    pub(super) fn episode_hits(&mut self, ui: &mut Ui) {
        let hits = self.discover.episodes.clone();
        if hits.is_empty() {
            return;
        }
        for group in hits.chunk_by(|a, b| a.anime.id == b.anime.id) {
            let anime = &group[0].anime;
            let id = anime.id;
            panels::heading(ui, &anime.title);
            for hit in group {
                let entry = self.lib.entries.get(&id).filter(|_| !self.lib.private);
                let (title, detail, watched) = if let Some(edit) = hit.edit {
                    let short = edit.label(false);
                    let full = edit.label(
                        self.edit_titles(id, edit)
                            && !(self.lib.private && self.lib.spoiler_protection),
                    );
                    let version = edits::name(id).unwrap_or("Edit");
                    let watched = entry.is_some_and(|e| e.edits.finished(edit));
                    if let Some((_, title)) = full.split_once(" · ") {
                        (title.to_owned(), format!("{version} · {short}"), watched)
                    } else {
                        (short, version.to_owned(), watched)
                    }
                } else {
                    let n = hit.n;
                    let title =
                        if self.lib.episode_names && !self.lib.private && !self.hide_episode(id, n)
                        {
                            self.episode_title(id, n)
                                .or_else(|| crate::episodes::valid_title(&hit.name))
                        } else {
                            None
                        };
                    let version = if edits::catalog(id).is_empty() {
                        ""
                    } else {
                        "Original"
                    };
                    let episode = format!("Episode {n}");
                    let watched = entry.is_some_and(|e| e.is_watched(n));
                    match title {
                        Some(title) if title != episode => {
                            let detail = if version.is_empty() {
                                episode
                            } else {
                                format!("{version} · {episode}")
                            };
                            (title.to_owned(), detail, watched)
                        }
                        _ => (episode, version.to_owned(), watched),
                    }
                };
                let time = if let Some(edit) = hit.edit {
                    (edit.seconds > 0).then(|| stamp(edit.seconds as f64))
                } else {
                    entry
                        .and_then(|e| e.durations.get(&hit.n))
                        .filter(|t| **t > 0.)
                        .map(|t| stamp(*t))
                };
                let end = time
                    .as_deref()
                    .map_or(panels::RowEnd::Icon("Next"), |text| panels::RowEnd::Time {
                        text,
                        estimate: false,
                    });
                let (response, rect) = panels::episode_row(ui, &title, &detail, end);
                if ui.is_rect_visible(rect) {
                    let still = hit.edit.and_then(|e| e.still.as_deref());
                    if !still.is_some_and(|url| {
                        self.episode_preview(ui, rect, Self::edit_key(url), url, watched)
                    }) && let Some(n) = hit.preview_number()
                    {
                        self.episode_preview(
                            ui,
                            rect,
                            Self::tv_key(id, n),
                            &hit.thumbnail,
                            watched,
                        );
                    }
                }
                if response.clicked() {
                    self.select(anime.clone());
                    self.from_shelf = false;
                    if let Some(edit) = hit.edit {
                        self.focus_edit(edit)
                    } else {
                        self.jump_to_story(hit.n)
                    }
                    return;
                }
            }
            ui.add_space(6.);
        }
        ui.separator();
        ui.add_space(10.);
    }
}
