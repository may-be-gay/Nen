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
