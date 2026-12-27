//! Resolve catalog episode numbers to release and file numbers before streaming.
use super::{Anime, Release, Result, by_id, releases};
use regex_lite::Regex;
use std::{
    cmp::Reverse,
    collections::HashSet,
    sync::{Arc, LazyLock},
};

macro_rules! re {
    ($pattern:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
        &*RE
    }};
}

fn clean(s: &str) -> String {
    s.to_lowercase()
        .replace(['\'', '’'], "")
        .replace(|c: char| !c.is_alphanumeric(), " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
// A recut has different numbering, even if its pack also names the TV series.
fn fan_edit(normalized: &str) -> bool {
    re!(r"\b(?:one[. -]*pace|concentrated[. -]*bleach)\b").is_match(normalized)
}
fn normalized(s: &str) -> String {
    let s = s.to_lowercase().replace('_', " ");
    let s = re!(r"\b(\d{1,2})x(\d{2,4})\b").replace_all(&s, "s$1 e$2");
    let s = re!(r"\bs(\d{1,2})e(\d{1,4})").replace_all(&s, "s$1 e$2");
    let s = re!(r"\b0*(\d{1,2})(?:st|nd|rd|th)[. -]+season\b").replace_all(&s, "s$1");
    let s = re!(r"\b(?:season[. -]*|s)0*(\d{1,2})\b").replace_all(&s, "s$1");
    re!(r"\b(?:part|cour|p)[.\s-]*0*(\d{1,2})\b")
        .replace_all(&s, "part $1")
        .into_owned()
}
fn number(pattern: &Regex, title: &str) -> Option<u32> {
    pattern.captures(title)?[1].parse().ok()
}
fn season(s: &str) -> Option<u32> {
    number(re!(r"\bs(\d{1,2})\b"), s)
}
// Lightweight catalog cards can lack prequel relationships. Use the same
// naming rules as the file matcher for their spoiler-protected artwork.
pub(crate) fn sequel_title(title: &str) -> bool {
    let s = title.to_ascii_lowercase();
    if s.contains("final season") || sequel_suffix(&s).is_some() {
        return true;
    }
    if !s.bytes().any(|b| b.is_ascii_digit()) {
        return false;
    }
    let s = normalized(&s);
    [season(&s), part(&s), stage(&s)]
        .into_iter()
        .flatten()
        .any(|n| n > 1)
}
// Catalog titles sometimes use "II" or "2" instead of "Season 2".
// Only apply this to titles, never to an unqualified episode number.
fn sequel_suffix(title: &str) -> Option<(&str, u32)> {
    let (stem, suffix) = title.rsplit_once(' ')?;
    let n = match suffix {
        "ii" => 2,
        "iii" => 3,
        "iv" => 4,
        "v" => 5,
        "vi" => 6,
        "vii" => 7,
        "viii" => 8,
        "ix" => 9,
        "x" => 10,
        _ if suffix.len() == 1 && ("2"..="9").contains(&suffix) => suffix.parse().ok()?,
        _ => return None,
    };
    Some((stem, n))
}

fn part(s: &str) -> Option<u32> {
    number(re!(r"\bpart (\d{1,2})\b"), s)
}
fn stage(s: &str) -> Option<u32> {
    number(
        re!(r"\b(\d{1,2})(?:st|nd|rd|th)(?:\s*(?:&|-)\s*\d+(?:st|nd|rd|th))?\s+stage$"),
        s,
    )
}
fn base(s: &str) -> String {
    clean(
        &re!(r"\b(?:(?:the )?final season|s\d{1,2}|part \d+|\d+(?:st|nd|rd|th).*stage)\b.*$")
            .replace(s, ""),
    )
}
fn fractional_episode(s: &str) -> bool {
    re!(r"(?:^|\s-\s+|\[|\bs\d{1,2}\s+|\b(?:ep?(?:isode)?)\s*)\d{1,4}[.,]\d\b").is_match(s)
}
fn season_range() -> &'static Regex {
    re!(r"\bs(\d{1,2})(?:\s*[-+]\s*s|-)(\d{1,2})\b")
}

fn ova(text: &str) -> bool {
    re!(r"\b(?:ova|oad|oav)s?\d*\b").is_match(text)
}
fn supplemental(text: &str) -> bool {
    re!(r"\b(?:movies?|films?|gekijouban|gekijoban|ovas?|oavs?|oads?|specials?|sps?|recaps?|spin[ -]?offs?|final chapters|finale)\d*\b")
        .is_match(text)
}

// A collection may list its extras in the root. The actual subdirectory
// still decides whether each file belongs to the main series.
fn includes_extras(text: &str) -> bool {
    re!(r"\b(?:s\d{1,2}|tv|series|\d{1,4}\s*[-~]\s*\d{1,4})\b.*(?:[+&]|\bincl(?:udes|uding)?\b).*\b(?:movies?|films?|ovas?|oavs?|oads?|specials?|extras?)\b").is_match(text)
}
fn episode(s: &str) -> Option<(u32, u32)> {
    let s = re!(r"\b(?:part \d{1,2}|s\d{1,2}(?:(?:\s*-\s*s|-)\d{1,2})?)\b").replace_all(s, " ");
    if let Some(c) = re!(r"\b(?:ep? ?)?(\d{1,4})\s*[-~–]\s*(?:ep? ?)?(\d{1,4})\b").captures(&s) {
        return Some((c[1].parse().ok()?, c[2].parse().ok()?));
    }
    // An explicit episode wins over a number in the title (e.g. 86).
    let n = number(
        re!(r"\b(?:ep(?:isode)?|e)[. -]*(\d{1,4})(?:v\d+|[ab])?\b"),
        &s,
    )
    .or_else(|| number(re!(r"\[(\d{1,3})(?:v\d+)?\]"), &s))
    .or_else(|| number(re!(r"(?:^|\s-\s+)(\d{1,4})(?:v\d+|[ab])?\b"), &s))
    .or_else(|| {
        number(
            re!(r"\s(\d{1,4})(?:v\d+|[ab])?(?:\s*[\[(]|\s+remaster\b|\.(?:mkv|mp4|avi)$|$)"),
            &s,
        )
    })?;
    (n > 0).then_some((n, n))
}
fn strip_group(title: &str) -> &str {
    re!(r"^(?:\s*\[[^]]+\]\s*)+")
        .find(title)
        .map_or(title, |m| &title[m.end()..])
}
struct Series {
    names: Vec<String>,
    bases: Vec<String>,
    season: Option<u32>,
    part: Option<u32>,
    split: u32,
    stage: u32,
    continuous: u32,
    episodes: u32,
    packed_count: u32,
    feature: bool,
    identity: Arc<Identity>,
}

#[derive(Debug)]
struct Identity {
    names: Vec<String>,
    related: Vec<String>,
    movie: bool,
    special: bool,
    ova_series: bool,
}

fn starts_with_title(text: &str, name: &str) -> bool {
    text.strip_prefix(name)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with(' '))
}

// A film's title can be a prefix of another film's title. Accept release
// metadata after the name, but not a sequel number or another subtitle.
fn movie_suffix(tail: &str) -> bool {
    tail.is_empty() || re!(
        r"^ (?:(?:19|20)\d\d|\d{3,4}p|4k|uhd|bd|bdrip|bdremux|blu ray|bluray|dvd|dvdrip|web|webrip|remux|dual|multi|hybrid|hevc|[xh]26[45]|av1|hdr|10bit|ma10p|mkv|mp4|avi)\b"
    ).is_match(tail)
}

impl Identity {
    fn file_season(&self, text: &str) -> Option<u32> {
        if let Some(n) = season(text) {
            return Some(n);
        }
        // "Example II/02" and "Example II - 02" are equivalent. Do
        // not interpret bare Arabic episode numbers as seasons.
        let title = text.split_once(" - ").map_or(text, |(name, _)| name).trim();
        if title.ends_with(char::is_numeric) {
            return None;
        }
        let (stem, n) = sequel_suffix(title)?;
        let stem = clean(stem);
        self.names.contains(&stem).then_some(n)
    }
    // Compare whole title prefixes. A spin-off may contain the full parent
    // title elsewhere in its name. The longest catalog name takes priority.
    fn title(&self, text: &str) -> Option<bool> {
        let text = clean(text);
        let own = self
            .names
            .iter()
            .filter(|n| starts_with_title(&text, n))
            .map(String::len)
            .max();
        if self.movie && own.is_some_and(|len| !movie_suffix(&text[len..])) {
            return None;
        }
        if self
            .related
            .iter()
            .any(|n| n.len() > own.unwrap_or(0) && starts_with_title(&text, n))
        {
            return None;
        }
        Some(own.is_some())
    }
}

impl Series {
    fn new(a: &Anime) -> Self {
        let titles = std::iter::once(&a.title)
            .chain(&a.aliases)
            .map(|s| normalized(s))
            .collect::<Vec<_>>();
        let primary = &titles[..titles.len().min(2)];
        let mut bases: Vec<_> = primary
            .iter()
            .map(|s| base(s))
            .filter(|s| !s.is_empty())
            .collect();
        let mut season = primary.iter().find_map(|s| season(s));
        if season.is_none() && primary.iter().any(|s| s.contains("final season")) {
            let mut nums = HashSet::new();
            for name in &titles {
                if let Some((short, n)) = name.rsplit_once(' ')
                    && let Ok(n) = n.parse::<u32>()
                    && n < 100
                    && bases.iter().any(|b| {
                        b.split_whitespace()
                            .filter_map(|w| w.chars().next())
                            .collect::<String>()
                            == short
                    })
                {
                    nums.insert(n);
                }
            }
            if nums.len() == 1 {
                season = nums.into_iter().next();
            }
        }
        let p = primary.iter().find_map(|s| part(s));
        if season.is_none()
            && p.is_none()
            && a.format == "TV"
            && let Some((_, n)) = sequel_suffix(&titles[0])
            && (a.related.iter().any(|(r, _)| r == "PREQUEL")
                || titles[1..]
                    .iter()
                    .any(|s| s != &titles[0] && sequel_suffix(s).is_some_and(|(_, v)| v == n)))
        {
            season = Some(n);
            for s in &titles {
                if let Some((stem, v)) = sequel_suffix(s)
                    && v == n
                    && !stem.trim().is_empty()
                {
                    bases.push(clean(stem));
                }
            }
        }
        // An end-to-end batch can join two AniList parts in one season.
        // Demand the full count of both parts before inferring an absolute offset.
        let packed_count = a
            .related
            .iter()
            .find(|(relation, b)| {
                relation == "SEQUEL"
                    && b.episodes > 0
                    && p.unwrap_or(1) == 1
                    && std::iter::once(&b.title)
                        .chain(b.aliases.iter().take(1))
                        .any(|name| {
                            let name = normalized(name);
                            part(&name) == Some(2)
                                && primary.iter().any(|s| {
                                    clean(&s.replace("part 1", ""))
                                        == clean(&name.replace("part 2", ""))
                                })
                        })
            })
            .map_or(a.episodes, |(_, b)| a.episodes.saturating_add(b.episodes));
        let current_stage = primary.iter().find_map(|s| stage(s));
        let mut split = 0;
        let mut offset = 0;
        let mut continuous = 0;
        let mut previous = a
            .related
            .iter()
            .filter(|(relation, b)| relation == "PREQUEL" && b.episodes > 0);
        if let Some((_, b)) = previous.next()
            && previous.next().is_none()
        {
            for prev in std::iter::once(&b.title)
                .chain(b.aliases.iter().take(1))
                .map(|s| normalized(s))
            {
                if !bases.contains(&base(&prev)) {
                    continue;
                }
                if p == Some(2)
                    && part(&prev).unwrap_or(1) == 1
                    && primary.iter().any(|s| {
                        clean(&s.replace("part 2", "")) == clean(&prev.replace("part 1", ""))
                    })
                {
                    split = b.episodes;
                }
                if current_stage == Some(2) && stage(&prev) == Some(1) {
                    offset = b.episodes;
                }
                if primary
                    .iter()
                    .any(|s| clean(s).starts_with(&(clean(&prev) + " ")))
                {
                    continuous = b.episodes;
                }
            }
        }
        let mut names: Vec<_> = titles
            .iter()
            .map(|s| clean(s))
            .filter(|s| !s.is_empty())
            .collect();
        if split > 0 || p == Some(1) {
            names.extend(
                primary
                    .iter()
                    .map(|s| clean(&re!(r"\bpart [12]$").replace(s, ""))),
            );
        }
        if offset > 0 || current_stage == Some(1) {
            names.extend(bases.iter().cloned());
        }
        // "Example OVA" and "Example - 01 ~ 05 (OAD)" can describe
        // the same show. Require the OVA label when using its parent title.
        let ova_series = a.format == "OVA" && primary.iter().any(|n| ova(n));
        if ova_series {
            for title in primary {
                let stem = clean(&re!(r"\b(?:ova|oad|oav)s?$").replace(title, ""));
                if !stem.is_empty() {
                    names.push(stem);
                }
            }
        }
        names.sort_by_key(|s| Reverse(s.len()));
        let movie = a.format == "MOVIE";
        let identity = Arc::new(Identity {
            names: names
                .iter()
                .chain(bases.iter().filter(|_| !movie))
                .cloned()
                .collect(),
            related: a
                .related
                .iter()
                .filter(|(kind, _)| {
                    matches!(
                        kind.as_str(),
                        "SPIN_OFF" | "SIDE_STORY" | "ALTERNATIVE" | "SUMMARY"
                    )
                })
                .flat_map(|(_, other)| {
                    std::iter::once(&other.title).chain(other.aliases.iter().take(2))
                })
                .map(|name| clean(&normalized(name)))
                .filter(|n| !n.is_empty())
                .collect(),
            movie,
            special: matches!(a.format.as_str(), "SPECIAL" | "OVA"),
            ova_series,
        });
        Self {
            names,
            bases,
            season,
            part: p,
            split,
            stage: offset,
            continuous,
            episodes: a.episodes,
            packed_count,
            feature: movie
                || a.episodes == 1
                    && current_stage.is_none()
                    && !matches!(a.format.as_str(), "TV" | "TV_SHORT" | ""),
            identity,
        }
    }

    fn target(&self, title: &str, ep: u32) -> Option<Target> {
        let s = normalized(title);
        if fan_edit(&s) {
            return None;
        }
        let s = strip_group(&s);
        if self.identity.ova_series && !ova(s) {
            return None;
        }
        let range = season_range().captures(s);
        let expected = self.season.unwrap_or(1);
        if let Some(c) = &range {
            if !(c[1].parse::<u32>().ok()?..=c[2].parse().ok()?).contains(&expected) {
                return None;
            }
        } else if season(s).is_some_and(|n| n != expected) {
            return None;
        }
        let p = part(s);
        if p.is_some_and(|n| n != self.part.unwrap_or(1)) {
            return None;
        }
        let collection = range.is_some() || re!(r"\b(?:complete|collection|batch)\b").is_match(s);
        let allow_base = self.season.is_some() && (season(s) == self.season || collection);
        let allowed_suffix = re!(
            r"^ (?:\d|e(?:p(?:isode)?)? ?\d|s\d|batch\b|complete\b|collection\b|remaster\b|hybrid\b|bd\b|bdrip\b|blu ray\b|bluray\b|dvd\b|dvdrip\b|web\b|dual\b|multi|hevc\b|x26[45]\b|mkv\b|mp4\b)"
        );
        let suffix = s.split(" / ").find_map(|part| {
            let name = clean(part);
            self.names
                .iter()
                .chain(self.bases.iter().filter(|_| allow_base))
                .filter_map(|n| name.strip_prefix(n))
                .find(|tail| {
                    if self.identity.movie {
                        movie_suffix(tail)
                    } else {
                        tail.is_empty() || allowed_suffix.is_match(tail)
                    }
                })
                .map(str::to_owned)
        })?;
        if re!(r"^ (?:s\d+ )?(?:preview|trailer|opening|ending)\b").is_match(&suffix)
            || !self.identity.movie
                && !self.identity.special
                && supplemental(&suffix)
                && range.is_none()
                && !includes_extras(s)
            || !self.feature && fractional_episode(s)
        {
            return None;
        }
        let numbers = if self.identity.movie {
            None
        } else {
            episode(s)
        };
        let mut offset = self.stage;
        if self.split > 0 && p.is_none() {
            offset = self.split;
        }
        if let Some((start, end)) = numbers {
            if start > self.episodes
                && self.episodes > 0
                && self.continuous > 0
                && start == ep.saturating_add(self.continuous)
            {
                offset = self.continuous;
            }
            if !(start..=end).contains(&ep.checked_add(offset)?)
                && !(self.feature && start == end && (1900..=2100).contains(&start))
            {
                return None;
            }
        }
        let single = numbers.is_some_and(|(start, end)| start == end) || self.feature;
        if !single
            && numbers.is_none()
            && !collection
            && season(s).is_none()
            && p.is_none()
            && !re!(r"\b(?:final season|series)\b").is_match(s)
            && !re!(r"^(?:$| (?:\d{3,4}p\b|hybrid\b|bd\b|blu ray\b|bdrip\b|dual audio\b|web\b))")
                .is_match(&suffix)
        {
            return None;
        }
        Some(Target {
            identity: self.identity.clone(),
            ep,
            offset,
            season: expected,
            part: self.part,
            count: self.packed_count,
            single,
            feature: self.feature,
            collection: range.is_some()
                || self.season.is_some() && season(s).is_none() && collection,
            split: self.split,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Target {
    identity: Arc<Identity>,
    ep: u32,
    offset: u32,
    season: u32,
    part: Option<u32>,
    count: u32,
    single: bool,
    feature: bool,
    collection: bool,
    split: u32,
}
impl Target {
    pub fn file(&self, files: &[(usize, String)]) -> Option<usize> {
        let mut candidates = vec![];
        let mut numbered = vec![];
        let mut mixed_seasons = self.collection;
        let mut implicit_first = vec![];
        let extra = re!(
            r"\b(?:samples?|previews?|trailers?|ncop\d*|nced\d*|extras?|creditless|bonus|pv|menu|featurettes?)\b"
        );
        let regular = !self.identity.movie && !self.identity.special;
        for (index, path) in files {
            let path = normalized(path);
            if fan_edit(&path) {
                continue;
            }
            let mut dirs = path.rsplit(['/', '\\']);
            let raw_file = dirs.next()?;
            let file = strip_group(raw_file);
            let file = if self.identity.movie {
                file.strip_prefix("gekijouban ")
                    .or_else(|| file.strip_prefix("gekijoban "))
                    .unwrap_or(file)
            } else {
                file
            };
            let mut selected = self.identity.file_season(file);
            let mut has_ova = self.identity.ova_series && ova(raw_file);
            mixed_seasons |= selected.is_some_and(|s| s != self.season);
            let mut file_part = part(file);
            let mut excluded = false;
            let Some(mut named) = self.identity.title(file) else {
                continue;
            };
            let file_named = named;
            // Bare numbers are fine inside a season folder. A file explicitly
            // naming another series before SxxEyy or "- 01" is not a bare number.
            if !named
                && let Some(marker) =
                    re!(r"\bs\d{1,2}\b|\b(?:ep(?:isode)?|e)[. -]*\d|\s-\s+\d").find(file)
                && !clean(&file[..marker.start()]).is_empty()
                && !re!(r"^\d{1,4}\b").is_match(file)
            {
                continue;
            }
            for dir in dirs {
                if season_range().is_match(dir) {
                    mixed_seasons = true;
                    continue;
                }
                let raw_dir = dir;
                let dir = strip_group(dir);
                let Some(title) = self.identity.title(dir) else {
                    excluded = true;
                    break;
                };
                named |= title;
                let dir_season = self.identity.file_season(dir);
                has_ova |= self.identity.ova_series && ova(raw_dir) && !includes_extras(raw_dir);
                mixed_seasons |= dir_season.is_some_and(|s| s != self.season);
                excluded |= dir_season.is_some_and(|n| n != self.season)
                    || part(dir).is_some_and(|n| n != self.part.unwrap_or(1));
                selected = selected.or(dir_season);
                file_part = file_part.or_else(|| part(dir));
                excluded |= (extra.is_match(raw_dir) || regular && supplemental(raw_dir))
                    && !includes_extras(raw_dir);
            }
            if excluded
                || self.identity.ova_series && (!has_ova || !named)
                || extra.is_match(file)
                || !self.feature && fractional_episode(file)
                || regular && supplemental(raw_file)
                || self.identity.movie
                    && (selected.is_some() || !named && (!self.single || files.len() > 1))
                || selected.is_some_and(|n| n != self.season)
                || file_part.is_some_and(|n| n != self.part.unwrap_or(1))
            {
                continue;
            }
            // Some discs also include a full episode without credits.
            // Prefer the regular cut when both files are in the same pack.
            let regular_cut = !re!(r"\bnc[. -]+ver(?:sion)?\b").is_match(file);
            let rank = (named, selected.is_some(), regular_cut);
            if self.identity.movie && named {
                candidates.push((rank, *index));
                continue;
            }
            let n = episode(file);
            if let Some((first, last)) = n {
                if first != last {
                    continue;
                }
                let shift = if file_part == Some(2) && self.split > 0 && first <= self.count {
                    0
                } else {
                    self.offset
                };
                if first == self.ep.checked_add(shift)?
                    || self.split > 0
                        && file_part == Some(2)
                        && first == self.ep.checked_add(self.split)?
                    || (self.feature && (1900..=2100).contains(&first))
                {
                    candidates.push((rank, *index));
                }
                if selected.is_some() {
                    numbered.push((first, *index));
                } else if file_named && self.season == 1 {
                    implicit_first.push(first);
                }
            } else if self.single && (files.len() == 1 || self.feature && named) {
                candidates.push((rank, *index));
            }
        }
        // Some complete seasons use absolute numbers. Only infer the offset from a full, gap-free set.
        // Check before a direct match, since both numbering schemes can contain the same number.
        if self.season > 1
            && self.count > 1
            && numbered.len() == self.count.checked_add(self.offset)? as usize
        {
            numbered.sort_unstable();
            if numbered[0].0 > 1 && numbered.windows(2).all(|w| w[0].0 + 1 == w[1].0) {
                return numbered
                    .get(self.ep.checked_add(self.offset)?.checked_sub(1)? as usize)
                    .map(|(_, i)| *i);
            }
        }
        // Saved sources and room invitations have no release title. The
        // file list itself can still prove that the pack spans seasons.
        if mixed_seasons && !self.feature {
            // In some packs only later seasons have a season label. Accept
            // the first season without one only if the full run is present.
            implicit_first.sort_unstable();
            let complete_first = numbered.is_empty()
                && self.count > 1
                && implicit_first.into_iter().eq(1..=self.count);
            candidates
                .retain(|((named, season_known, _), _)| *season_known || complete_first && *named);
        }
        let best = candidates.iter().map(|(rank, _)| *rank).max()?;
        let mut matching = candidates.into_iter().filter(|(rank, _)| *rank == best);
        let (_, index) = matching.next()?;
        matching.next().is_none().then_some(index)
    }
}

// Room invitations supply a hash, without a provider release title. The catalog
// still supplies the season and the verified offset for a split broadcast.
pub fn room_file(a: &Anime, ep: u32, files: &[(usize, String)]) -> Option<usize> {
    room_target(a, ep).file(files)
}

// A saved index is just a hint. Do not erase a valid playhead if two
// encodes tie or the filename alone is inconclusive. A tied result still
// needs a new source search, never a choice based on file order.
pub fn saved_file(
    a: &Anime,
    ep: u32,
    files: &[(usize, String)],
    saved: usize,
) -> (Option<usize>, bool) {
    let mut target = room_target(a, ep);
    let matched = target.file(files);
    if let Some(index) = matched {
        return (matched, index != saved);
    }
    target.single = true;
    let invalid = files
        .iter()
        .find(|f| f.0 == saved)
        .is_none_or(|file| target.file(std::slice::from_ref(file)).is_none());
    (None, invalid)
}

pub(crate) fn room_target(a: &Anime, ep: u32) -> Target {
    let series = Series::new(a);
    Target {
        identity: series.identity,
        ep,
        offset: series.split.max(series.stage),
        season: series.season.unwrap_or(1),
        part: series.part,
        count: series.packed_count,
        single: series.feature && a.format != "MOVIE",
        feature: series.feature,
        collection: false,
        split: series.split,
    }
}

// The manual chooser is for filenames that lack an episode number. Once a
// number or season rules out a video, a click must not play it as this episode.
pub fn manual_choices(
    anime: &Anime,
    ep: u32,
    mut files: Vec<(usize, String)>,
    session: bool,
) -> Result<Vec<(usize, String)>> {
    if files.is_empty() {
        return Err("No video files were found.".into());
    }
    if session {
        return Err(
            "This source has no clear file match for the session episode. Choose another source."
                .into(),
        );
    }
    let mut target = room_target(anime, ep);
    target.single = true;
    let mut has_unknown = false;
    files.retain(|file| {
        let name = normalized(file.1.rsplit(['/', '\\']).next().unwrap_or(""));
        if target.file(std::slice::from_ref(file)).is_none() {
            return false;
        }
        has_unknown |= episode(strip_group(&name)).is_none();
        true
    });
    if !has_unknown {
        return Err("This source does not contain a clear match for the selected episode. Choose another source.".into());
    }
    Ok(files)
}

pub const LANGUAGES: &[(&str, &str)] = &[
    ("jpn", "Japanese"),
    ("eng", "English"),
    ("spa", "Spanish"),
    ("fra", "French"),
    ("deu", "German"),
    ("ita", "Italian"),
    ("por", "Portuguese"),
    ("zho", "Chinese"),
    ("kor", "Korean"),
    ("rus", "Russian"),
    ("ara", "Arabic"),
    ("hin", "Hindi"),
];

#[derive(Default, Clone, Debug)]
pub struct Audio {
    pub names: Vec<&'static str>,
    inferred: bool,
}
impl Audio {
    pub fn parse(name: &str) -> Self {
        let s = clean(name);
        let mut audio = Self::default();
        // Keep language tags separate so [Japanese Audio] [English Subs] cannot
        // be read as an "Audio English" tag.
        let tags: Vec<_> = name.split(['[', ']', '(', ')']).map(clean).collect();
        let words: Vec<_> = tags
            .iter()
            .flat_map(|tag| tag.split_whitespace().chain([""]))
            .collect();
        for (code, name) in LANGUAGES {
            let language = |token: &str| token == *code || token.eq_ignore_ascii_case(name);
            let is_audio = |token: &str| matches!(token, "audio" | "dub" | "dubbed");
            if words.windows(3).any(|w| {
                language(w[0]) && is_audio(w[1])
                    || is_audio(w[0]) && language(w[1]) && !w[2].starts_with("sub")
            }) {
                audio.names.push(*name);
            }
        }
        if audio.names.is_empty() {
            audio.inferred = true;
            if s.contains("dual audio") || s.contains("dualaudio") {
                audio.names.extend(["Japanese", "English"]);
            } else if re!(r"\b(?:multi(?:ple)? ?sub|raws|subbed)").is_match(&s) {
                audio.names.push("Japanese");
            }
        }
        audio
    }
    pub fn rank(&self, lang: &str) -> u8 {
        let code = lang.split(',').next().unwrap_or("");
        if code.is_empty() {
            return 0;
        }
        if LANGUAGES
            .iter()
            .any(|(key, name)| *key == code && self.names.contains(name))
        {
            u8::from(self.inferred)
        } else if self.names.is_empty() {
            2
        } else {
            3
        }
    }
    pub fn label(&self) -> String {
        if self.names.is_empty() {
            "Audio not specified".into()
        } else {
            format!(
                "{} audio{}",
                self.names.join(", "),
                if self.inferred { "" } else { " (title)" }
            )
        }
    }
}

impl Release {
    // Reminders only have the provider listing. Unlike playback, they cannot
    // inspect a pack's files or assume that an A/B segment is a full episode.
    pub(crate) fn advertises_episode(&self, ep: u32) -> bool {
        self.target
            .as_ref()
            .is_some_and(|target| target.single && !target.collection && target.ep == ep)
            && !re!(
                r"(?i)(?:\b|e(?:p(?:isode)?)?)\d{1,4}[ab]\b|\b(?:batch|trailer|preview|sample)\b"
            )
            .is_match(&self.title)
    }

    pub fn quality(&self) -> Option<u16> {
        let s = self.title.to_ascii_lowercase().replace('_', " ");
        number(re!(r"(?:\b|bd)(2160|1440|1080|720|480|360)p\b"), &s)
            .or_else(|| number(re!(r"\b\d{3,4}x(2160|1440|1080|720|480|360)p?\b"), &s))
            .map(|q| q as u16)
    }
    pub fn usable(&self, qualities: &[u16]) -> bool {
        self.seeds > 0
            && self.target.is_some()
            && self.quality().is_some_and(|q| qualities.contains(&q))
    }
}

pub fn query(a: &Anime, ep: u32) -> String {
    if a.format == "MOVIE" || a.episodes == 1 {
        a.title.clone()
    } else {
        format!("{} {ep:02}", a.title)
    }
}

pub fn search(
    mut a: Anime,
    ep: u32,
    q: &str,
    lang: &str,
    adult: bool,
    provider: &str,
) -> Result<Vec<Release>> {
    let custom = q != query(&a, ep);
    // Imported watch entries can have only an ID and a display title.
    if a.id != 0
        && (a.aliases.is_empty()
            || a.format.is_empty()
            || (a.related.is_empty() && part(&normalized(&a.title)).is_some()))
        && let Ok(details) = by_id(a.id, adult)
    {
        a = details;
    }
    let series = Series::new(&a);
    let mut queries = vec![];
    if custom {
        queries.push(q.to_owned());
    } else {
        for name in std::iter::once(&a.title).chain(a.aliases.iter().take(1)) {
            let mut title = base(&normalized(name));
            if series.stage > 0 || stage(&normalized(name)).is_some() {
                title = base(&normalized(name.rsplit(':').next().unwrap_or(name)));
            }
            if title.is_empty() {
                title = clean(name);
            }
            if title.is_empty() || queries.contains(&title) {
                continue;
            }
            queries.push(title.clone());
            if !series.feature {
                queries.push(format!(
                    "{title} {:02}",
                    ep.saturating_add(series.stage.max(series.split))
                ));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut rows = vec![];
    let mut error = String::new();
    let mut succeeded = false;
    std::thread::scope(|scope| {
        let mut requests: Vec<_> = queries
            .iter()
            .filter(|_| provider != "Bangumi Moe")
            .map(|q| scope.spawn(move || releases(q)))
            .collect();
        // Prefer Nyaa's verified HTTP metadata for a duplicate hash. Bangumi
        // supplies a magnet, so it must wait for peers to supply the file list.
        if provider != "Nyaa"
            && let Some(title) = queries.first()
        {
            requests.push(scope.spawn(move || super::bangumi(title)));
        }
        for request in requests {
            match request
                .join()
                .unwrap_or_else(|_| Err("Release search interrupted.".into()))
            {
                Err(e) => error = e,
                Ok(list) => {
                    succeeded = true;
                    for mut r in list {
                        if seen.insert(r.hash.to_ascii_lowercase()) {
                            r.target = series.target(&r.title, ep);
                            rows.push(r);
                        }
                    }
                }
            }
        }
    });
    if !succeeded {
        return Err(error);
    }
    rows.sort_by_cached_key(|r| {
        (
            r.target.is_none(),
            // A or B can be only part of the episode. Prefer the complete episode.
            re!(r"(?:\s-\s+|[Ee])\d{1,4}[AaBb]\b").is_match(&r.title),
            r.audio.rank(lang),
            Reverse(r.quality()),
            Reverse(r.seeds),
        )
    });
    Ok(rows)
}

#[cfg(test)]
pub(crate) fn listing_target(anime: &Anime, n: u32, title: &str) -> Option<Target> {
    Series::new(anime).target(title, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn series(name: &str, n: u32) -> Anime {
        Anime {
            title: name.into(),
            episodes: n,
            format: "TV".into(),
            ..Default::default()
        }
    }

    #[test]
    fn recuts_do_not_match_regular_tv_sources() {
        for (name, file) in [
            ("ONE PIECE", "[One Pace] One Piece 01.mkv"),
            ("BLEACH", "Concentrated_Bleach/Bleach S01E01.mp4"),
        ] {
            let a = series(name, 100);
            let files = vec![(0, file.into())];
            assert_eq!(room_file(&a, 1, &files), None);
            assert_eq!(saved_file(&a, 1, &files, 0), (None, true));
            assert!(manual_choices(&a, 1, files, false).is_err());
        }
    }
    #[test]
    fn numbered_releases_and_shuffled_packs() {
        let show = Series::new(&series("ONE PIECE", 1180));
        for title in [
            "[Team] One Piece - 01 [1080p]",
            "[Team] ãƒ¯ãƒ³ãƒ”ãƒ¼ã‚¹ / One Piece - 01v2 [1080p]",
            "[Anime Time] One Piece (Season 01) East Blue (Fixed) [1080p][HEVC 10bit x265][AAC] [Dual Audio][Eng Sub]",
            "[A&C] One Piece - [0001-0130] [R2 DVD] [Multi-Audio-Subs] [VFR] [v2] [Batch 01]",
        ] {
            let plan = show.target(title, 1).unwrap_or_else(|| panic!("{title}"));
            assert_eq!(plan.file(&[
                (0,"One Piece - 053 - The Legend Has Started.mkv".into()),
                (23,"One Piece - 001 - Sample.mkv".into()),
                (52,"One Piece - 001 - I'm Luffy! The Man Who's Gonna Be King Of The Pirates.mkv".into()),
            ]),Some(52),"{title}");
        }
        for title in [
            "[Team] One Piece - 1103 [1080p]",
            "[Team] One Piece - 01.5 [1080p]",
            "[Team] One Piece - 02-61 [1080p]",
            "[Team] One Piece Log - Fish-Man Island Saga - 01 [1080p]",
            "One Piece Heroines 01 [1080p]",
            "One Piece - TV Special 01 [DVD]",
            "One Piece - Movie 01 - Pirate [1080p]",
            "One Piece - OVA 01 - Pirate [1080p]",
            "One Piece S02E01 [1080p]",
        ] {
            assert!(show.target(title, 1).is_none(), "{title}");
        }
    }
    #[test]
    fn hidden_release_markers_cannot_override_regular_episodes() {
        let show = series("Example", 24);
        for label in [
            "OAD", "OVA", "OAV", "Specials", "SP", "Movie", "Recap", "S02",
        ] {
            let title = format!("[Team] Example - 01 ~ 05 ({label}) [1080p]");
            let details = serde_json::json!({"name":title, "files":[
                {"name":"Readme.txt"},{"name":"[Team] Example - 02 [1080p].mkv"}
            ]});
            let files = crate::playback::video_files(&details).unwrap();
            assert_eq!(files[0].0, 1);
            assert!(Series::new(&show).target(&title, 2).is_none(), "{label}");
            assert_eq!(saved_file(&show, 2, &files, 1), (None, true), "{label}");
            assert!(manual_choices(&show, 2, files, false).is_err(), "{label}");
        }
        let pack = serde_json::json!({"name":"Example S01 + OVAs","files":[
            {"name":"OVA/Example - 02.mkv"},{"name":"Example - 02.mkv"}
        ]});
        assert_eq!(
            room_file(&show, 2, &crate::playback::video_files(&pack).unwrap()),
            Some(1)
        );
    }

    #[test]
    fn full_episodes_take_priority_over_nc_versions() {
        let anime = series("Example", 24);
        let files = [
            (8, "Example Season 1 24 (NC Ver.) [1080p].mkv".into()),
            (4, "Example Season 1 24 [1080p].mkv".into()),
            (1, "Example Season 1 24.5 [1080p].mkv".into()),
            (2, "Example Season 1 OAD 24 [1080p].mkv".into()),
        ];
        assert_eq!(room_file(&anime, 24, &files), Some(4));
        assert_eq!(room_file(&anime, 24, &files[..1]), Some(8));
        assert_eq!(room_file(&anime, 24, &files[2..]), None);
    }

    #[test]
    fn bracket_numbers_and_fractional_specials_do_not_cross_seasons() {
        let first = series("Example", 2);
        let mut second = series("Example II", 2);
        second.related.push(("PREQUEL".into(), first.clone()));
        let roman = [(3, "Example II - 02.mkv".into())];
        assert_eq!(room_file(&first, 2, &roman), None);
        assert_eq!(room_file(&second, 2, &roman), Some(3));
        let mut files = vec![
            (0, "Example/Example [01][HEVC].mkv".into()),
            (1, "Example/Example [02][HEVC].mkv".into()),
            (2, "Example/Example S01E2,5.mkv".into()),
            (3, "Example/SPs/Example [02].mkv".into()),
            (4, "Example II/Example [03].mkv".into()),
            (5, "Example II/Example [04].mkv".into()),
        ];
        assert_eq!(room_file(&first, 2, &files), Some(1));
        assert_eq!(room_file(&second, 1, &files), Some(4));
        assert_eq!(room_file(&second, 2, &files), Some(5));
        files.remove(1);
        assert_eq!(room_file(&first, 2, &files), None);
    }

    #[test]
    fn mixed_franchise_matches_the_main_series_even_with_a_saved_movie() {
        let title = "That Time I Got Reincarnated as a Slime";
        let mut anime = series(title, 24);
        anime
            .related
            .push(("SPIN_OFF".into(), series("The Slime Diaries", 12)));
        let files = vec![
            (0, format!("Movies\\{title} the Movie - Scarlet Bond.mkv")),
            (
                1,
                format!("Movies\\{title} the Movie - Tears of the Azure Sea.mkv"),
            ),
            (
                106,
                format!("The Slime Diaries\\The Slime Diaries {title} - S01E01.mkv"),
            ),
            (26, format!("S02\\{title} - S02E01.mkv")),
            (
                2,
                format!(
                    "S01\\{title} - S01E01 - (BD 1080p NVENC AV1 10-bit Dual Audio TrueHD 5.1)-Anon.mkv"
                ),
            ),
            (3, format!("S01\\{title} - S01E02.mkv")),
            (81, "Specials/Episode 01.mkv".into()),
        ];
        let release = format!("{title} - (Hybrid 1080p NVENC AV1 10-bit Dual Audio MIXED)-Anon");
        assert_eq!(
            Series::new(&anime)
                .target(&release, 1)
                .unwrap()
                .file(&files),
            Some(2)
        );
        assert_eq!(room_file(&anime, 1, &files), Some(2));
        assert_eq!(saved_file(&anime, 1, &files, 0), (Some(2), true));
        assert_eq!(saved_file(&anime, 1, &files, 2), (Some(2), false));
        assert_eq!(saved_file(&anime, 1, &files, 106), (Some(2), true));
        assert_eq!(saved_file(&anime, 1, &files[..4], 0), (None, true));
        assert_eq!(room_file(&anime, 2, &files), Some(3));
        assert_eq!(room_file(&anime, 1, &files[..4]), None);
        anime.related.clear();
        assert_eq!(room_file(&anime, 1, &files), Some(2));
        let sequel = series(&format!("{title} Season 2"), 12);
        assert_eq!(room_file(&sequel, 1, &files), Some(26));
        let mut movie = series(&format!("{title} the Movie: Scarlet Bond"), 1);
        movie.format = "MOVIE".into();
        assert_eq!(room_file(&movie, 1, &files), Some(0));
        assert_eq!(room_file(&movie, 1, &files[1..]), None);
    }

    #[test]
    fn missing_episode_cannot_be_replaced_by_a_loose_file_or_a_different_series() {
        let show = series("Example", 2);
        let files = vec![
            (9, "Example - 01.mkv".into()),
            (5, "Season 1/Other Show - 01.mkv".into()),
            (4, "Season 1/02.mkv".into()),
            (7, "Season 1/03.mkv".into()),
            (1, "Season 2/01.mkv".into()),
        ];
        assert_eq!(saved_file(&show, 1, &files, 1), (None, true));
        assert_eq!(room_file(&show, 2, &files), Some(4));
        assert_eq!(room_file(&show, 1, &files[..1]), Some(9));
        let sequel = series("Example Season 2", 12);
        assert_eq!(room_file(&sequel, 1, &files), Some(1));
    }

    #[test]
    fn similar_movie_titles_use_the_full_name_including_a_sequel_number() {
        let mut movie = series("Example", 1);
        movie.format = "MOVIE".into();
        let files = vec![
            (0, "Movies/Example 2 (2020).mkv".into()),
            (1, "Movies/Example: Another Story (2021).mkv".into()),
            (2, "S01/Example S01E01.mkv".into()),
            (3, "Movies/Example (2018).mkv".into()),
        ];
        assert_eq!(saved_file(&movie, 1, &files, 0), (Some(3), true));
        assert_eq!(room_file(&movie, 1, &files[..1]), None);
        assert_eq!(room_file(&movie, 1, &files[..3]), None);
        assert!(Series::new(&movie).target("Example 2 (2020)", 1).is_none());
        movie.title = "Example 2".into();
        let target = Series::new(&movie).target("Example 2 (2020)", 1).unwrap();
        assert_eq!(target.file(&files), Some(0));
        assert_eq!(room_file(&movie, 1, &files), Some(0));
    }

    #[test]
    fn mismatched_and_ambiguous_seasons_never_default_to_the_first_file() {
        let show = series("Example Season 2", 12);
        let mut files = vec![
            (0, "Films [1080p]/01.mkv".into()),
            (7, "Season 1/Example.S02E01.mkv".into()),
            (8, "Season 2/Example.S01E01.mkv".into()),
            (10, "Season 2/OVA 01.mkv".into()),
            (12, "Season 2/Samples/01.mkv".into()),
            (13, "Complete/Other Show.S02E01.mkv".into()),
        ];
        assert_eq!(room_file(&show, 1, &files), None);
        files.push((6, "Season.02/Example.2x01.1080p.mkv".into()));
        assert_eq!(room_file(&show, 1, &files), Some(6));
        files.push((51, "Season 02/Example S02E01.mkv".into()));
        assert_eq!(room_file(&show, 1, &files), None);
        assert_eq!(saved_file(&show, 1, &files, 51), (None, false));
        let current = series("Example", 1);
        assert_eq!(
            room_file(&current, 1, &[(4, "Example S01E02.mkv".into())]),
            None
        );
        assert_eq!(
            room_file(&current, 1, &[(4, "Movies/Example Movie.mkv".into())]),
            None
        );
        assert_eq!(
            room_file(&series("86", 11), 1, &[(5, "86 S01E01.mkv".into())]),
            Some(5)
        );
    }

    #[test]
    fn audio_labels_do_not_confuse_subtitles_with_dubs() {
        let japanese = Audio::parse("Title [Japanese Audio] [English Subs]");
        assert_eq!(japanese.names, ["Japanese"]);
        assert_eq!(japanese.rank("jpn"), 0);
        assert_eq!(japanese.rank("eng"), 3);
        assert_eq!(Audio::parse("Title [Dual Audio]").rank("eng"), 1);
        assert_eq!(Audio::parse("Title [1080p]").rank("jpn"), 2);
    }
    #[test]
    fn manual_files_exclude_wrong_episodes_and_require_a_choice() {
        let a = series("Example 2nd Season", 12);
        for bad in [
            "S02E03.mkv",
            "S01E02.mkv",
            "Trailer.mkv",
            "Season 1/Unknown.mkv",
        ] {
            assert!(
                manual_choices(&a, 2, vec![(5, bad.into())], false).is_err(),
                "{bad}"
            );
        }
        let names = vec![(5, "S02E03.mkv".into()), (8, "Season 2/Unknown.mkv".into())];
        assert!(manual_choices(&a, 2, names.clone(), true).is_err());
        assert_eq!(
            manual_choices(&a, 2, names, false).unwrap(),
            vec![(8, "Season 2/Unknown.mkv".into())]
        );
        assert!(manual_choices(&a, 2, vec![], false).is_err());
        assert!(
            manual_choices(
                &a,
                2,
                vec![(1, "S02E02.mkv".into()), (3, "S02E02.mp4".into())],
                false
            )
            .is_err()
        );
    }
    #[test]
    fn seasons_and_ambiguous_files() {
        let show = Series::new(&series("Blue Lock 2nd Season", 14));
        for title in [
            "Blue.Lock.S02E03.1080p",
            "Blue Lock Season 2 - 03 (720p)",
            "Blue Lock S2 [01-14] (1080p)",
            "Blue Lock S1-S2 (1080p)",
            "Blue Lock [S1 + S2 Fin] (1080p)",
        ] {
            let plan = show.target(title, 3).unwrap_or_else(|| panic!("{title}"));
            let mut files = vec![
                (3, "S01/03.mkv".into()),
                (18, "Season 2/Episode 03.mp4".into()),
                (27, "Season 2/Extras/Episode 03.mp4".into()),
            ];
            assert_eq!(plan.file(&files), Some(18), "{title}");
            files.push((66, "Season 2/03.mkv".into()));
            assert_eq!(plan.file(&files), None, "{title}");
        }
        assert!(show.target("Blue Lock - 03", 3).is_none());
        assert!(show.target("Blue Lock Season 1 - 03", 3).is_none());
        let show = Series::new(&series("Example 2nd Season", 24));
        let plan = show.target("Example S02 [1080p]", 15).unwrap();
        let files: Vec<_> = (13..=36)
            .map(|n| (n, format!("Season 2/{n}.mkv")))
            .collect();
        assert_eq!(plan.file(&files), Some(27));
    }
    #[test]
    fn final_season_part_two_offsets() {
        let mut anime = series("Attack on Titan Final Season Part 2", 12);
        anime.aliases = vec![
            "Shingeki no Kyojin: The Final Season Part 2".into(),
            "AoT 4".into(),
        ];
        anime
            .related
            .push(("PREQUEL".into(), series("Attack on Titan Final Season", 16)));
        let show = Series::new(&anime);
        for (title, file) in [
            (
                "Attack on Titan S04 [Dual Audio 1080p]",
                "Attack.on.Titan.S04E17.1080p.mkv",
            ),
            (
                "Attack on Titan S04E17 [1080p]",
                "Attack_on_Titan_S04E17.mkv",
            ),
            (
                "Shingeki no Kyojin: The Final Season Part 2 - 01 (1080p)",
                "[Cleo]Shingeki_no_Kyojin_The_Final_Season_Part_2_-_01_(Dual Audio_10bit_1080p_x265).mkv",
            ),
        ] {
            assert_eq!(
                show.target(title, 1)
                    .unwrap_or_else(|| panic!("{title}"))
                    .file(&[(7, file.into())]),
                Some(7),
                "{title}"
            );
        }
        let plan = show
            .target(
                "Attack On Titan (Complete Collection) (S01-S04+OVA+Movies+Junior High) [1080p]",
                1,
            )
            .unwrap();
        let mut files: Vec<_> = (60..=87)
            .map(|n| {
                (
                    n,
                    format!("Attack on Titan Season 4/Attack on Titan - {n}.mkv"),
                )
            })
            .collect();
        assert_eq!(plan.file(&files), Some(76));
        files.pop();
        assert_eq!(plan.file(&files), None);
        assert!(show.target("Attack on Titan S04E01", 1).is_none());
    }
    #[test]
    fn stage_movie_and_short() {
        let mut anime = series("Steel Ball Run 2nd - 3rd STAGE", 10);
        anime
            .related
            .push(("PREQUEL".into(), series("Steel Ball Run 1st STAGE", 1)));
        let show = Series::new(&anime);
        assert!(show.target("Steel Ball Run - 01", 1).is_none());
        assert!(show.target("Steel Ball Run - 02", 1).is_some());
        let mut anime = series("Your Name.", 1);
        anime.format = "MOVIE".into();
        anime.aliases.push("Kimi no Na wa.".into());
        let movie = Series::new(&anime)
            .target("[Group] Kimi no Na wa. (2016) [BD 1080p]", 1)
            .unwrap();
        assert_eq!(
            movie.file(&[
                (4, "Your Name.mkv".into()),
                (7, "Your Name Trailer.mkv".into())
            ]),
            Some(4)
        );
        let mut short = series("Pui Pui Molcar", 12);
        short.format = "TV_SHORT".into();
        let pack = Series::new(&short)
            .target("[Group] PUI PUI MOLCAR [01-12] [1080p]", 3)
            .unwrap();
        assert_eq!(
            pack.file(&[(0, "01.mkv".into()), (3, "03.mkv".into())]),
            Some(3)
        );
    }
}
