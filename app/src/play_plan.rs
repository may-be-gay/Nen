use super::*;
use serde_json::json;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Sleep {
    #[default]
    Off,
    At(Instant),
    End,
    Next,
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
        self.room_queue_available()
            || self.first_queued().is_some()
            || match item {
                Item::Series(..) => self.next_series(item).is_some(),
                Item::Edit(..) => item.has_next(),
                Item::Local(_) => self.local.next(item).is_some(),
            }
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
        let Some(sleep) = Sleep::parse(code, Instant::now()) else {
            return;
        };
        if self.together.connected() || sleep == Sleep::Next && !self.has_next_video(&p.item) {
            return;
        }
        self.sleep = sleep;
        if sleep == Sleep::End {
            self.preparation = Default::default();
        } else if p.download_complete {
            self.prepare_next(&self.repaint.clone());
        }
        self.send_play_plan();
        let label = match sleep {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_stops_at_the_correct_boundary_even_with_autoplay_off() {
        let t = Instant::now();
        let mut sleep = Sleep::parse("next", t).unwrap();
        assert!(sleep.autoplay(false, t));
        sleep.advance();
        assert!(!sleep.autoplay(true, t));
        sleep.advance();
        assert_eq!(sleep, Sleep::Off);
        let sleep = Sleep::parse("15", t).unwrap();
        assert!(sleep.autoplay(true, t + Duration::from_secs(899)));
        assert!(!sleep.autoplay(true, t + Duration::from_secs(900)));
        assert!(!sleep.autoplay(false, t));
        assert!(Sleep::parse("0", t).is_none());
    }

    #[test]
    fn filler_only_skips_confirmed_rows_and_never_crosses_into_an_unavailable_episode() {
        let item = Item::Series(
            Anime {
                id: 20,
                episodes: 7,
                ..Default::default()
            },
            2,
        );
        assert_eq!(
            series_target(&item, |_, n| matches!(n, 3 | 4 | 6))
                .unwrap()
                .1,
            5
        );
        assert_eq!(series_target(&item, |_, _| false).unwrap().1, 3);
        assert!(series_target(&item, |_, _| true).is_none());
        let Item::Series(mut show, _) = item else {
            unreachable!()
        };
        show.next_airing = now() + 600;
        show.next_episode = 5;
        assert!(series_target(&Item::Series(show, 2), |_, n| n < 5).is_none());
    }
}
