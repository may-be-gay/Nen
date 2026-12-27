//! Recover only from continuous, unpaused stalls. Keep the current player
//! available as a fallback while the replacement is being checked.
use super::*;

#[derive(Default)]
pub(super) struct Recovery {
    since: Option<Instant>,
    playhead: Option<f64>,
    pub(super) failed: HashSet<String>,
    pub(super) position: Option<f64>,
}

impl Recovery {
    fn stalled(&mut self, position: Option<f64>, at: Instant, limit: Duration) -> bool {
        let Some(position) = position else {
            self.reset_clock();
            return false;
        };
        // A stream can stall without a buffering event. Restart the timer
        // when the video advances or the viewer moves the playhead.
        if self
            .playhead
            .is_none_or(|previous| (position - previous).abs() > 0.05)
        {
            self.playhead = Some(position);
            self.since = Some(at);
        }
        let since = *self.since.get_or_insert(at);
        at.saturating_duration_since(since) >= limit
    }
    pub(super) fn reset_clock(&mut self) {
        self.since = None;
        self.playhead = None;
    }
}

impl App {
    pub(super) fn current_source_hash(&self) -> Option<&str> {
        #[cfg(all(debug_assertions, feature = "player-fixture"))]
        if self.fixture_active() && self.playing.is_some() {
            return Some(self.fixture_hash(self.file_choice));
        }
        self.torrent.as_ref().map(|t| t.hash.as_str())
    }

    pub(super) fn report_wrong_episode(&mut self, ctx: &Context) {
        if self.together.connected() || self.source_switch.is_some() || self.lib.private {
            return;
        }
        let Some(Playing {
            item: Item::Series(a, n),
            private: false,
            ..
        }) = &self.playing
        else {
            return;
        };
        let (id, ep) = (a.id, *n);
        self.change_source(ctx);
        let Some(hash) = self.switching_hash().map(str::to_ascii_lowercase) else {
            return;
        };
        if let Some(s) = &mut self.source_switch {
            s.wrong = true;
        }
        self.lib.report_wrong(id, ep, &hash);
        self.dirty = true;
        let policy = self.lib.source_policy(id, ep);
        policy.filter(&mut self.results_rel);
        self.matched_releases = self.results_rel.partition_point(|r| r.target.is_some());
        self.notice = "Source excluded for this episode.".into();
        if self.results_rel.is_empty() && matches!(self.source_view, dialogs::SourceView::Releases)
        {
            self.set_query();
            self.sources(ctx);
        }
    }

    pub(super) fn recovery_allowed(&self) -> bool {
        self.lib.player.recovery
            && crate::network::status().is_ok()
            && !self.lib.manual_source
            && self.source_switch.is_none()
            && !self.together.connected()
            && self.dialog.is_none()
            && self
                .current_source_hash()
                .is_some_and(|hash| !self.recovery.failed.contains(&hash.to_ascii_lowercase()))
            && self.recovery.failed.len() < 3
    }
    pub(super) fn check_recovery(&mut self, ctx: &Context) {
        if crate::network::status().is_err() {
            self.recovery.reset_clock();
            return;
        }
        // A fan edit can only recover to its own reviewed direct links.
        // Never send it through regular TV search or exclude its whole pack.
        let edited = self.playing.as_ref().and_then(|p| match p.item {
            Item::Edit(ref a, edit, index)
                if self.lib.player.recovery
                    && (index == edition::RELEASE || (a.id == edits::BLEACH && index < 2))
                    && self.dialog.is_none()
                    && self.next_edit_source(a.id, edit).is_some() =>
            {
                Some(edit)
            }
            _ => None,
        });
        let position = self
            .playing
            .as_ref()
            .filter(|p| {
                p.window_ready
                    && p.video_ready
                    && !p.paused
                    && !p.end
                    && (p.duration <= 0. || p.position + 1. < p.duration)
                    && (edited.is_some() || self.recovery_allowed())
            })
            .map(|p| p.position);
        if self.recovery.stalled(
            position,
            Instant::now(),
            Duration::from_secs(self.lib.player.stall_interval() as u64),
        ) {
            if let Some(edit) = edited {
                self.recovery.position = position;
                self.stop();
                self.edition.pending = Some(edit);
                self.try_edit_source(ctx, None);
                return;
            }
            self.change_source(ctx);
            if let Some(hash) = self.switching_hash().map(str::to_ascii_lowercase) {
                self.begin_recovery(hash);
            }
        }
    }
    pub(super) fn recover_exit(&mut self, ctx: &Context) {
        let Some(hash) = self.current_source_hash().map(str::to_ascii_lowercase) else {
            return;
        };
        self.recovery.position = self.playing.as_ref().map(|p| p.position);
        self.stop();
        self.torrent = None;
        self.set_query();
        self.search_sources(ctx, Dialog::Finding);
        self.begin_recovery(hash);
    }
    fn begin_recovery(&mut self, hash: String) {
        self.recovery.reset_clock();
        self.recovery.failed.insert(hash);
        self.attempted.clone_from(&self.recovery.failed);
        self.dialog = Some(Dialog::Finding);
        self.notice = "Stream interrupted. Looking for another source…".into();
        if !self.results_rel.is_empty() {
            self.next_source("No other matching source is available.".into());
        }
    }
}

#[test]
fn only_continuous_stalls_count_towards_recovery() {
    let mut r = Recovery::default();
    let start = Instant::now();
    let limit = Duration::from_secs(20);
    assert!(!r.stalled(Some(0.), start, limit));
    assert!(!r.stalled(Some(20.), start + limit, limit));
    assert!(!r.stalled(None, start + limit * 2, limit));
    assert!(!r.stalled(Some(20.), start + limit * 3, limit));
    assert!(!r.stalled(Some(5.), start + limit * 4, limit));
    assert!(r.stalled(Some(5.), start + limit * 5, limit));
}
