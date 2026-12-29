//! Only load the full calendar when it is open. Background checks are limited
//! to titles the current profile explicitly enabled.
use super::*;
use serde_json::{Value, json};

const QUERY: &str = r#"
query NenReleases($ids: [Int], $from: Int, $until: Int, $page: Int) {
  Page(page: $page, perPage: 50) {
    pageInfo { hasNextPage }
    airingSchedules(mediaId_in: $ids, airingAt_greater: $from,
                    airingAt_lesser: $until, sort: [TIME]) {
      mediaId episode airingAt
    }
  }
}"#;

fn parse_page(data: &[u8]) -> Result<(Vec<Airing>, bool)> {
    let mut value: Value = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    if value["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err("AniList could not load the airing schedule.".into());
    }
    let page = value
        .pointer_mut("/data/Page")
        .ok_or("Missing calendar page")?;
    let more = page["pageInfo"]["hasNextPage"]
        .as_bool()
        .ok_or("Missing page info")?;
    let schedule = page
        .get_mut("airingSchedules")
        .ok_or("Missing airing schedule")?;
    let rows = serde_json::from_value(schedule.take()).map_err(|e| e.to_string())?;
    Ok((rows, more))
}

fn fetch(ids: &[u64], from: u64, until: u64, canceled: &AtomicBool) -> Result<Vec<Airing>> {
    let mut rows = BTreeMap::new();
    let until = until.min(i32::MAX as u64);
    for page in 1..=24 {
        if canceled.load(Ordering::Relaxed) {
            return Err("Calendar closed.".into());
        }
        let body = json!({
            "query": QUERY,
            "variables": { "ids": ids, "from": from, "until": until, "page": page },
        });
        let bytes = catalog::fetch(
            "https://graphql.anilist.co",
            Some(body),
            &["--max-time", "10", "--max-filesize", "131072"],
        )?;
        let (batch, more) = parse_page(&bytes)?;
        for row in batch {
            if row.episode > 0
                && ids.contains(&row.media_id)
                && (from..until).contains(&row.airing_at)
            {
                rows.insert((row.media_id, row.episode), row);
            }
        }
        if !more {
            return Ok(rows.into_values().collect());
        }
    }
    Err("The airing schedule was incomplete.".into())
}

impl State {
    fn receive(&mut self, time: u64) -> Option<Reply> {
        let result = self.worker.as_ref()?.receive.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.worker = None;
        self.next_poll = time + if result.is_ok() { 10 } else { 300 };
        result.ok()
    }

    fn start(
        &mut self,
        ctx: &Context,
        browse: Option<Span>,
        task: impl FnOnce(&AtomicBool) -> Reply + Send + 'static,
    ) {
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        let canceled = Arc::new(AtomicBool::new(false));
        self.worker = Some(Worker {
            browse,
            receive,
            canceled: canceled.clone(),
        });
        thread::spawn(move || {
            if !canceled.load(Ordering::Relaxed) && send.send(task(&canceled)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn store_rows(
        cache: &mut BTreeMap<u64, Cached>,
        ids: &[u64],
        rows: Result<Vec<Airing>>,
        time: u64,
    ) {
        for &id in ids {
            let state = cache.entry(id).or_default();
            state.attempted = time;
            state.failed = rows.is_err();
            if let Ok(rows) = &rows {
                state.rows = rows
                    .iter()
                    .copied()
                    .filter(|row| row.media_id == id)
                    .collect();
            }
        }
    }

    fn save_page(&mut self, span: Span, ids: &[u64], rows: Result<Vec<Airing>>, time: u64) {
        self.invalidate();
        // Keep a few visited months, evicting the least recently refreshed first.
        if self.pages.len() >= 6
            && !self.pages.contains_key(&span)
            && let Some(old) = self
                .pages
                .iter()
                .min_by_key(|(_, page)| page.values().map(|c| c.attempted).max())
                .map(|(span, _)| *span)
        {
            self.pages.remove(&old);
        }
        Self::store_rows(self.pages.entry(span).or_default(), ids, rows, time);
    }
}

// Date-only metadata has no time zone. Include one extra day on each side.
fn may_air(a: &Anime, span: Span) -> bool {
    let day = |[y, m, d]: [u16; 3]| view::civil_day(y, m, d);
    if a.premiere.and_then(day).is_some_and(|d| d > span.end) {
        return false;
    }
    if a.airing_status != "FINISHED" {
        return true;
    }
    a.end_date
        .and_then(day)
        .or_else(|| {
            a.last_airing
                .and_then(|(_, at)| view::local(at))
                .map(|(d, _)| d)
        })
        .is_none_or(|end| end + 1 >= span.first)
}

impl App {
    fn load_period(&mut self, ctx: &Context, time: u64, span: Span) {
        let year = span.end - span.first > 31;
        let mut shows = self
            .followed(true)
            .into_iter()
            .filter(|(_, a)| may_air(a, span))
            .filter(|(id, _)| {
                self.schedule
                    .covering(span, *id)
                    .all(|c| time.saturating_sub(c.attempted) >= if c.failed { 300 } else { 1800 })
            })
            .collect::<Vec<_>>();
        // Give active releases the first batch in large imported libraries.
        shows.sort_by_key(|(_, a)| match a.airing_status.as_str() {
            "RELEASING" => 0,
            "NOT_YET_RELEASED" => 1,
            _ => 2,
        });
        let ids = shows
            .into_iter()
            .map(|(id, _)| id)
            .take(if year { 12 } else { 24 })
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return;
        }
        // Allow for all local offsets. Use the local civil date of each individual
        // airing to place it, including days when clocks change.
        let from = ((span.first - 1) * DAY).saturating_sub(view::EPOCH);
        let until = ((span.end + 1) * DAY).saturating_sub(view::EPOCH);
        self.schedule.start(ctx, Some(span), move |canceled| {
            let rows = fetch(&ids, from, until, canceled);
            Reply::Browse(span, ids, rows)
        });
    }

    fn schedule_tasks(&mut self, ctx: &Context, time: u64, visible: bool) {
        let shows = self.followed(false);
        let mut ids = Vec::new();
        let mut updates = Vec::new();
        for (&id, &anime) in &shows {
            let cached = self.schedule.cache.get(&id);
            let reminder = self.lib.reminders.get(&id);
            if reminder.is_some() {
                updates.push((id, airings(anime, cached, reminder)));
            }
            if cached.is_some_and(|cache| {
                let ttl = match (visible, cache.failed) {
                    (true, true) => 5 * 60,
                    (false, false) => 6 * 3600,
                    _ => 30 * 60,
                };
                time.saturating_sub(cache.attempted) < ttl
            }) {
                continue;
            }
            ids.push(id);
        }
        let mut next = None;
        for (id, rows) in updates {
            if let Some(reminder) = self.lib.reminders.get_mut(&id) {
                self.dirty |= reminder.track(&rows, time);
                let reminder = &self.lib.reminders[&id];
                for (&ep, &item) in &reminder.recent {
                    if reminder.due(&self.lib, ep, item, time) {
                        let candidate = (item.checked, item.aired, id, ep);
                        next = Some(next.map_or(candidate, |n| candidate.min(n)));
                    }
                }
            }
        }
        self.schedule.next_poll = time + 30;
        if self.playing.is_some() || self.waiting.is_some() || crate::network::status().is_err() {
            return;
        }
        if let Some(check) = self.next_season_check(time) {
            self.schedule.start(ctx, None, move |_| {
                let result = check.fetch();
                Reply::Season(check, result)
            });
            return;
        }
        if let Some(check) = self.next_follow(time) {
            self.schedule.start(ctx, None, move |_| {
                Reply::Sequel(check, catalog::by_id(check.id, false))
            });
            return;
        }
        if !ids.is_empty() {
            ids.truncate(24);
            self.schedule.start(ctx, None, move |canceled| {
                let rows = fetch(&ids, time.saturating_sub(8 * DAY), time + 8 * DAY, canceled);
                Reply::Calendar(ids, rows)
            });
            return;
        }
        if let Some((_, airing_at, media_id, episode)) = next
            && time >= self.schedule.next_check
        {
            let airing = Airing {
                media_id,
                episode,
                airing_at,
            };
            let a = self.lib.reminders[&media_id].anime.clone();
            let provider = self.lib.source_policy(media_id, episode).provider;
            let adult = self.lib.show_adult;
            self.schedule.next_check = time + 60;
            self.schedule.start(ctx, None, move |_| {
                // Use the normal season matcher and release listings only.
                // No torrent metadata, media, or playback engine is opened.
                let q = catalog::sources::query(&a, episode);
                let rows = catalog::sources::search(a, episode, &q, "", adult, &provider);
                Reply::Release(airing, rows)
            });
        } else if visible && let Some(span) = self.schedule.visible_span {
            self.load_period(ctx, time, span);
        }
    }

    pub(in crate::app) fn schedule_tick(&mut self, ctx: &Context) {
        if self.lib.private {
            self.access.stop_checks();
            if self.schedule.worker.is_some()
                || !self.schedule.alerts.is_empty()
                || !self.schedule.cache.is_empty()
                || !self.schedule.pages.is_empty()
            {
                self.schedule = State::default();
            }
            return;
        }
        if !self.schedule.follows_loaded {
            self.restore_follows(now());
        }
        let visible = std::mem::take(&mut self.schedule.visible)
            && self.page == "Lists"
            && self.selected.is_none()
            && !self.in_tray();
        if !visible {
            self.schedule.invalidate();
        }
        // Stop paginating an obsolete calendar without affecting reminders.
        if let Some(span) = self.schedule.worker.as_ref().and_then(|w| w.browse)
            && (!visible || self.schedule.visible_span != Some(span))
        {
            self.schedule.worker = None;
            self.schedule.next_poll = 0;
        }
        if !visible
            && self.lib.reminders.is_empty()
            && self.lib.interests.sequels.is_empty()
            && !self.has_season_checks()
            && self.schedule.worker.is_none()
        {
            return;
        }
        let time = now();
        if let Some(reply) = self.schedule.receive(time) {
            if visible {
                self.schedule.next_poll = time;
            }
            match reply {
                Reply::Calendar(ids, result) => {
                    self.schedule.invalidate();
                    State::store_rows(&mut self.schedule.cache, &ids, result, time)
                }
                Reply::Browse(span, ids, result) => {
                    // Back off if the service is busy. Allow other app requests between batches.
                    self.schedule.next_poll = time + if result.is_err() { 60 } else { 3 };
                    self.schedule.save_page(span, &ids, result, time);
                }
                Reply::Season(check, result) => self.receive_season_check(check, result, time),
                Reply::Sequel(check, answer) => self.receive_sequel(check, answer),
                Reply::Release(airing, result) => self.accept_release(airing, result, time),
            }
        }
        self.deliver_alert();
        if self.schedule.worker.is_none() && time >= self.schedule.next_poll {
            self.schedule_tasks(ctx, time, visible);
        }
        let delay = self.schedule.next_poll.saturating_sub(time).clamp(1, 30);
        ctx.request_repaint_after(Duration::from_secs(delay));
    }
}
