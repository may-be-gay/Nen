//! Only load the full calendar when it is open. Background checks are limited
//! to titles the current profile explicitly enabled.
use super::*;
use serde_json::{Value, json};

const QUERY: &str = r#"
query NenWeek($ids: [Int], $from: Int, $until: Int, $page: Int) {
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

fn fetch(ids: &[u64], time: u64, canceled: &AtomicBool) -> Result<Vec<Airing>> {
    let mut rows = BTreeMap::new();
    // Include a day at either end for users close to the date line.
    let from = time.saturating_sub(8 * DAY);
    let until = time + 8 * DAY;
    for page in 1..=4 {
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

    fn start(&mut self, ctx: &Context, task: impl FnOnce(&AtomicBool) -> Reply + Send + 'static) {
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        let canceled = Arc::new(AtomicBool::new(false));
        self.worker = Some(Worker {
            receive,
            canceled: canceled.clone(),
        });
        thread::spawn(move || {
            if !canceled.load(Ordering::Relaxed) && send.send(task(&canceled)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn cache_rows(&mut self, ids: &[u64], rows: Result<Vec<Airing>>, time: u64) {
        for &id in ids {
            let state = self.cache.entry(id).or_default();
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
}

impl App {
    fn schedule_tasks(&mut self, ctx: &Context, time: u64, visible: bool) {
        let shows = self.followed(visible);
        let mut ids = Vec::new();
        let mut updates = Vec::new();
        for (&id, &anime) in &shows {
            let cached = self.schedule.cache.get(&id);
            let reminder = self.lib.reminders.get(&id);
            if reminder.is_some() {
                updates.push((id, airings(anime, cached, reminder)));
            }
            if (reminder.is_none()
                && anime.airing_status == "FINISHED"
                && anime
                    .last_airing
                    .is_none_or(|(_, at)| time.saturating_sub(at) > 8 * DAY))
                || cached.is_some_and(|cache| {
                    let ttl = match (visible, cache.failed) {
                        (true, true) => 5 * 60,
                        (false, false) => 6 * 3600,
                        _ => 30 * 60,
                    };
                    time.saturating_sub(cache.attempted) < ttl
                })
            {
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
        if !ids.is_empty() {
            ids.truncate(24);
            self.schedule.start(ctx, move |canceled| {
                let rows = fetch(&ids, time, canceled);
                Reply::Calendar(ids, rows)
            });
            return;
        }
        if time < self.schedule.next_check {
            return;
        }
        if let Some((_, airing_at, media_id, episode)) = next {
            let airing = Airing {
                media_id,
                episode,
                airing_at,
            };
            let a = self.lib.reminders[&media_id].anime.clone();
            let provider = self.lib.source_policy(media_id, episode).provider;
            let adult = self.lib.show_adult;
            self.schedule.next_check = time + 60;
            self.schedule.start(ctx, move |_| {
                // Use the normal season matcher and release listings only.
                // No torrent metadata, media, or playback engine is opened.
                let q = catalog::sources::query(&a, episode);
                let rows = catalog::sources::search(a, episode, &q, "", adult, &provider);
                Reply::Release(airing, rows)
            });
        }
    }

    pub(in crate::app) fn schedule_tick(&mut self, ctx: &Context) {
        if self.lib.private {
            if self.schedule.worker.is_some()
                || !self.schedule.alerts.is_empty()
                || !self.schedule.cache.is_empty()
            {
                self.schedule = State::default();
            }
            return;
        }
        let visible = std::mem::take(&mut self.schedule.visible)
            && self.page == "Lists"
            && self.selected.is_none()
            && !self.in_tray();
        if !visible && self.lib.reminders.is_empty() && self.schedule.worker.is_none() {
            return;
        }
        let time = now();
        if let Some(reply) = self.schedule.receive(time) {
            match reply {
                Reply::Calendar(ids, result) => self.schedule.cache_rows(&ids, result, time),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_only_complete_pages() {
        let data = br#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"airingSchedules":[{"episode":8,"mediaId":45,"airingAt":1741000400}]}}}"#;
        let (rows, more) = parse_page(data).unwrap();
        assert!(!more);
        assert_eq!(rows[0].media_id, 45);
        assert!(parse_page(br#"{"data":{"Page":null}}"#).is_err());
        assert!(parse_page(br#"{"data":"unavailable"}"#).is_err());
        assert!(parse_page(br#"{"errors":[{"message":"too many requests"}]}"#).is_err());
    }

    #[test]
    #[ignore = "Reads public AniList schedule metadata only"]
    fn public_calendar() {
        let query = "{Page(perPage:5){pageInfo{hasNextPage} airingSchedules(notYetAired:true, sort:[TIME]){mediaId episode airingAt}}}";
        let bytes = catalog::fetch(
            "https://graphql.anilist.co",
            Some(json!({"query":query})),
            &[],
        )
        .unwrap();
        let (public, _) = parse_page(&bytes).unwrap();
        let ids: Vec<_> = public.iter().map(|r| r.media_id).collect();
        assert!(!ids.is_empty());
        let rows = fetch(&ids, now(), &AtomicBool::new(false)).unwrap();
        assert!(rows.iter().any(|row| public.contains(row)));
        assert!(
            rows.iter()
                .all(|row| ids.contains(&row.media_id) && row.episode > 0)
        );
    }
}
