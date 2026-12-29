use super::*;
use serde_json::json;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Sleep {
    #[default]
    Off,
    At(Instant),
    End,
    Next,
    Through {
        id: u64,
        edit: bool,
        last: u32,
        until: Option<Instant>,
    },
}

impl Sleep {
    fn parse(code: &str, now: Instant) -> Option<Self> {
        Some(match code {
            "off" => Self::Off,
            "end" => Self::End,
            "next" => Self::Next,
            "15" | "30" | "60" => {
                Self::At(now + Duration::from_secs(code.parse::<u64>().ok()? * 60))
            }
            _ => return None,
        })
    }

    pub(super) fn advance(&mut self) {
        *self = match *self {
            Self::Next => Self::End,
            Self::End => Self::Off,
            other => other,
        };
    }

    pub(super) fn autoplay(self, enabled: bool, now: Instant) -> bool {
        match self {
            Self::Off => enabled,
            Self::At(deadline) => enabled && now < deadline,
            Self::End => false,
            Self::Next => true,
            Self::Through { .. } => true,
        }
    }
}

// A missing label is never proof that it is safe to skip a video.
fn series_target(item: &Item, skip: impl Fn(&Anime, u32) -> bool) -> Option<(&Anime, u32)> {
    let (a, mut n) = next_item(item)?;
    if item.series_id() == Some(a.id) {
        while skip(a, n) {
            n = n.checked_add(1)?;
            if n > a.episodes || a.upcoming(n, now()) {
                return None;
            }
        }
    }
    Some((a, n))
}

impl App {
    pub(super) fn has_next_video(&self, item: &Item) -> bool {
        if let Some(next) = self.rerun_next(item) {
            return next;
        }
        self.room_queue_available()
            || self.first_queued().is_some()
            || match item {
                Item::Series(..) => self.next_series(item).is_some(),
                Item::Edit(..) => item.has_next(),
                Item::Local(_) => self.local.next(item).is_some(),
            }
    }

    fn break_plan(&self, code: &str) -> Option<Sleep> {
        let p = self.playing.as_ref()?;
        let budget = code
            .strip_prefix("fit")
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|m| (1..=1440).contains(m))
            .map(|m| m * 60)
            .or_else(|| {
                code.strip_prefix("by")?
                    .parse::<u64>()
                    .ok()?
                    .checked_sub(now())
            })
            .filter(|s| (1..=86400).contains(s));
        if self.first_queued().is_some() {
            return None;
        }
        let (a, n, limit, edit) = match &p.item {
            Item::Series(a, n) => {
                let limit = match code {
                    "arc" => {
                        watch_order::tv_arcs::ranges(a.id, a.episodes)
                            .find(|(first, last, _)| (*first..=*last).contains(n))?
                            .1
                    }
                    "season" => a.episode_total()?,
                    _ if budget.is_some() => a.episodes,
                    _ => return None,
                };
                (a, *n, limit, false)
            }
            Item::Edit(a, e, _) => {
                let n = e.index(a.id)? as u32 + 1;
                if !matches!(code, "arc" | "season") && budget.is_none() {
                    return None;
                }
                // A compilation can stop before a gap or a block of specials.
                // Follow the same boundaries as autoplay, including the chosen cut.
                let mut last = n;
                let mut previous = *e;
                for row in &edits::catalog(a.id)[n as usize..] {
                    if previous.pause_after || (code == "arc" && row.arc != e.arc) {
                        break;
                    }
                    previous = self.pace_cuts().pick(row);
                    last += 1;
                }
                (a, n, last, true)
            }
            _ => return None,
        };
        let until = budget.map(|seconds| Instant::now() + Duration::from_secs(seconds));
        let mut last = limit;
        if let Some(seconds) = budget {
            if p.duration <= 0. {
                return None;
            }
            let mut remaining =
                seconds as f64 * p.speed.max(0.1) - (p.duration - p.position).max(0.);
            if remaining < 0.0 {
                return None;
            }
            last = n;
            for i in n + 1..=limit.min(n + 1440) {
                let length = if edit {
                    let row = &edits::catalog(a.id)[(i - 1) as usize];
                    self.pace_cuts().pick(row).seconds as f64
                } else {
                    if a.upcoming(i, now()) {
                        break;
                    }
                    if self.skip_as_filler(a, i) {
                        continue;
                    }
                    self.lib
                        .entries
                        .get(&a.id)
                        .and_then(|e| e.durations.get(&i))
                        .copied()
                        .filter(|d| *d > 0.)
                        .unwrap_or(if a.minutes > 0 {
                            a.minutes as f64 * 60.
                        } else {
                            p.duration
                        })
                };
                // Leave room for different episode lengths and loading time.
                if length <= 0. || remaining < length + 30. * p.speed {
                    break;
                }
                remaining -= length + 30. * p.speed;
                last = i;
            }
        }
        Some(Sleep::Through {
            id: a.id,
            edit,
            last,
            until,
        })
    }
    pub(super) fn before_break(&self, item: &Item) -> bool {
        let Sleep::Through {
            id,
            edit,
            last,
            until,
        } = self.sleep
        else {
            return self.sleep != Sleep::End;
        };
        if item.series_id() != Some(id) || self.first_queued().is_some() {
            return false;
        }
        let next = match item {
            Item::Series(a, _) if !edit => self
                .next_series(item)
                .filter(|(b, n)| b.id == id && *n <= last)
                .map(|(_, i)| {
                    self.lib
                        .entries
                        .get(&id)
                        .and_then(|e| e.durations.get(&i))
                        .copied()
                        .filter(|d| *d > 0.)
                        .unwrap_or_else(|| {
                            if a.minutes > 0 {
                                a.minutes as f64 * 60.
                            } else {
                                self.playing.as_ref().map_or(0., |p| p.duration)
                            }
                        })
                }),
            Item::Edit(_, e, _) if edit => e
                .next(id)
                .filter(|row| row.index(id).is_some_and(|i| i < last as usize))
                .map(|row| self.pace_cuts().pick(row).seconds as f64),
            _ => None,
        };
        next.is_some_and(|s| {
            until.is_none_or(|t| {
                s > 0.
                    && t.saturating_duration_since(Instant::now()).as_secs_f64()
                        >= s / self.playing.as_ref().map_or(1., |p| p.speed.max(0.1))
            })
        })
    }
    pub(super) fn forecast(&self, extra: &str) {
        let Some(p) = self.playing.as_ref() else {
            return;
        };
        let mut plans = serde_json::Map::new();
        if self.first_queued().is_none()
            && p.duration > 0.
            && matches!(p.item, Item::Series(..) | Item::Edit(..))
        {
            plans.insert("timed".into(), json!(true));
            if extra.starts_with("by") {
                plans.insert("checked".into(), json!(extra));
            }
        }
        for key in ["arc", "season", "fit30", "fit60", "fit90", "fit120", extra] {
            if let Some(Sleep::Through { last, .. }) = self.break_plan(key) {
                plans.insert(key.into(), json!(last));
            }
        }
        let active = match self.sleep {
            Sleep::Through { last, .. } => format!("Through ep. {last}"),
            _ => String::new(),
        };
        let _ = p.player.control(json!([
            "script-message",
            "nen-finish",
            active,
            json!(plans).to_string()
        ]));
    }

    pub(super) fn send_play_plan(&self) {
        if let Some(p) = self.playing.as_ref().filter(|p| p.video_ready) {
            let (code, left) = match self.sleep {
                Sleep::At(deadline) => (
                    "minutes",
                    deadline
                        .saturating_duration_since(Instant::now())
                        .as_secs_f64(),
                ),
                Sleep::Through { .. } if !self.before_break(&p.item) => ("end", 0.),
                Sleep::Through { .. } => ("break", 0.),
                Sleep::End => ("end", 0.),
                Sleep::Next => ("next", 0.),
                Sleep::Off => ("off", 0.),
            };
            let _ = p.player.control(json!([
                "script-message",
                "nen-session",
                code,
                left.to_string(),
                self.clock_mode.to_string(),
                self.has_next_video(&p.item).to_string()
            ]));
        }
    }

    pub(super) fn set_sleep(&mut self, code: &str) {
        let Some(p) = &self.playing else { return };
        if self.together.connected() {
            return;
        }
        let Some(sleep) = Sleep::parse(code, Instant::now()).or_else(|| self.break_plan(code))
        else {
            self.player_notice("No matching break for this video");
            return;
        };
        if sleep == Sleep::Next && !self.has_next_video(&p.item) {
            return;
        }
        self.sleep = sleep;
        if !self.before_break(&p.item) {
            self.preparation = Default::default();
        } else if p.download_complete {
            self.prepare_next(&self.repaint.clone());
        }
        self.send_play_plan();
        let label = match sleep {
            Sleep::Through { last, .. } => format!("Autoplay stops after episode {last}"),
            Sleep::Off => "Sleep timer off".into(),
            Sleep::End => "Autoplay stops after this video".into(),
            Sleep::Next => "Autoplay stops after the next video".into(),
            Sleep::At(_) => format!("Sleep timer set for {code} minutes"),
        };
        self.player_notice(&label);
    }

    pub(super) fn sleep_tick(&mut self, ctx: &Context) {
        if self.together.connected() {
            self.sleep = Sleep::Off;
            return;
        }
        let Sleep::At(deadline) = self.sleep else {
            return;
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        let Some(p) = &self.playing else { return };
        if !p.video_ready || p.end || self.source_switch.is_some() {
            return;
        }
        if p.player
            .control(json!(["set_property", "pause", true]))
            .is_ok()
        {
            self.sleep = Sleep::Off;
            self.preparation = Default::default();
            self.record();
            if self.dirty {
                self.save();
            }
            self.send_play_plan();
            self.player_notice("Sleep timer paused playback");
        }
    }

    pub(super) fn request_filler(&mut self, ctx: &Context) {
        let Some(a) = &self.selected else { return };
        if self.episode_data.labels_requested || a.original || a.id == 0 || a.format == "MOVIE" {
            return;
        }
        self.episode_data.labels_requested = true;
        let root = self.root.clone();
        let (id, mal) = (a.id, a.mal);
        self.work(ctx, move || {
            Msg::Labels(
                id,
                crate::episodes::labels(&root, id, mal).unwrap_or_default(),
            )
        });
    }

    pub(super) fn filler_toggle(&mut self, ui: &mut Ui, id: u64) {
        let mut skip = self.lib.skip_filler.contains(&id);
        if dialogs::switch_response(ui, "Skip filler automatically", &mut skip)
            .on_hover_text(
                "Next episode and autoplay skip confirmed filler in the original series. Mixed episodes still play.",
            )
            .changed()
        {
            if skip {
                self.lib.skip_filler.insert(id);
            } else {
                self.lib.skip_filler.remove(&id);
            }
            self.dirty = true;
        }
    }

    pub(super) fn skip_as_filler(&self, a: &Anime, n: u32) -> bool {
        self.lib.skip_filler.contains(&a.id)
            && self.selected.as_ref().is_some_and(|s| s.id == a.id)
            && self
                .episode_data
                .badge(n, self.lib.episode_offsets.get(&a.id).copied(), a.original)
                == "Filler"
    }

    // The list providers accept only a contiguous count. Wait until the
    // following TV episode is watched before advancing past a filler gap.
    // A manual change, an ambiguous mapping or a single mixed episode wins.
    pub(super) fn filler_gap(&self, a: &Anime, n: u32) -> Option<std::ops::Range<u32>> {
        if self.together.connected()
            || !self.lib.skip_filler.contains(&a.id)
            || self.skip_as_filler(a, n)
            || self.lib.private
        {
            return None;
        }
        let e = self.lib.entries.get(&a.id)?;
        let start = e.progress.checked_add(1)?;
        if start >= n || e.manual.range(start..=n).next().is_some() {
            return None;
        }
        (start..n)
            .all(|gap| self.skip_as_filler(a, gap))
            .then_some(start..n)
    }

    pub(super) fn next_series<'a>(&self, item: &'a Item) -> Option<(&'a Anime, u32)> {
        series_target(item, |a, n| {
            !self.together.connected() && self.skip_as_filler(a, n)
        })
    }
}
