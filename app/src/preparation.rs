//! Keep the active player and the speculative download independent. Only the
//! application owns rqbit processes. Cancelling drops the worker immediately,
//! even if a metadata request is still waiting on a peer.
use super::*;
use crate::catalog::{fetch, sources};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Preparation {
    pub(super) episode: Option<(u64, u32)>,
    pub(super) ticket: u64,
    background: Option<Torrent>,
    file: Option<usize>,
    release: Option<Release>,
}

pub(super) enum Step {
    Candidate(Release),
    Select(usize),
    Ready(usize),
}

pub(super) fn details(endpoint: &str) -> Result<Value> {
    let bytes = fetch(endpoint, None, &["--noproxy", "*", "--max-time", "3"])?;
    serde_json::from_slice(&bytes).map_err(|err| err.to_string())
}

fn only_files(endpoint: &str, files: &[usize]) -> Result<()> {
    let update = || {
        fetch(
            &format!("{endpoint}/update_only_files"),
            Some(json!({"only_files": files})),
            &["--noproxy", "*", "--max-time", "3"],
        )
        .map(|_| ())
    };
    // A new release cannot change selection while rqbit verifies existing data.
    // Limit retries to that phase. A stopped worker must not hold up promotion.
    let start = Instant::now();
    loop {
        let result = update();
        if result.is_ok() || !files.is_empty() || start.elapsed() > Duration::from_secs(10) {
            return result;
        }
        if details(&format!("{endpoint}/stats/v1"))?["state"] == "error" {
            return result;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

// Match the desktop player's 8 MiB head and 2 MiB tail without requesting
// overlapping bytes for short files. End positions are inclusive for HTTP.
fn ranges(length: u64) -> Vec<(u64, u64)> {
    const MIB: u64 = 1024 * 1024;
    match length {
        0 => vec![],
        n if n <= 10 * MIB => vec![(0, n - 1)],
        n => vec![(0, 8 * MIB - 1), (n - 2 * MIB, n - 1)],
    }
}

fn warm(endpoint: &str, file: usize) -> Result<()> {
    let length = details(endpoint)?["files"][file]["length"]
        .as_u64()
        .ok_or("Missing episode length.")?;
    for (start, end) in ranges(length) {
        fetch(
            &format!("{endpoint}/stream/{file}"),
            None,
            &[
                "--noproxy",
                "*",
                "--range",
                &format!("{start}-{end}"),
                "--max-filesize",
                "10485760",
                "--max-time",
                "60",
                "--output",
                "NUL",
            ],
        )?;
    }
    Ok(())
}

fn batch_file(a: &Anime, playing: u32, ep: u32, current: usize, files: &Files) -> Option<usize> {
    // Require a match for the playing episode too. This prevents guessing a
    // season or offset for a file the user picked manually from a different pack.
    if playing == 0 || ep <= playing || sources::room_file(a, playing, files) != Some(current) {
        return None;
    }
    sources::room_file(a, ep, files).filter(|&i| i != current)
}

impl App {
    pub(super) fn refresh_play_plan(&mut self) {
        let Some(p) = &self.playing else { return };
        if !matches!(p.item, Item::Series(..)) || self.source_switch.is_some() {
            return;
        }
        let target = self.next_series(&p.item).map(|(a, n)| (a.id, n));
        if self.preparation.episode != target {
            self.preparation = Default::default();
            if p.download_complete && target.is_some() {
                self.prepare_next(&self.repaint.clone());
            }
        }
        self.send_play_plan();
    }

    pub(super) fn prepare_next(&mut self, ctx: &Context) {
        let (Some(p), Some(t), Some(current)) = (&self.playing, &self.torrent, self.file_choice)
        else {
            return;
        };
        if !p.download_complete
            || !p.video_ready
            || !self.lib.prepare_next
            || self.lib.manual_source
            || self.source_switch.is_some()
            || self.sleep == play_plan::Sleep::End
            || crate::network::status().is_err()
            || self.together.connected()
            || self.preparation.episode.is_some()
        {
            return;
        }
        if self.first_queued().is_some() {
            return;
        }
        let Some((a, ep)) = self.next_series(&p.item) else {
            return;
        };
        self.preparation.episode = Some((a.id, ep));
        if self.smart_ready(a.id, ep) {
            return;
        }
        let playing = match &p.item {
            Item::Series(current, n) if current.id == a.id => *n,
            _ => 0,
        };
        let a = a.clone();
        let endpoint = t.endpoint();
        let hash = t.hash.clone();
        // Filler labels, queue edits and timer changes can invalidate a request
        // without changing the generation of the playing video.
        static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        self.preparation.ticket = ticket;
        let audio = self.lib.audio_for(a.id).to_owned();
        let policy = self.lib.source_policy(a.id, ep);
        let reuse_pack = policy.allows(&hash) && self.lib.saved_audio_matches(a.id, &hash);
        let provider = policy.provider.clone();
        let qualities = self.lib.qualities.clone();
        let adult = self.lib.show_adult;
        self.work(ctx, move || {
            let metadata = details(&endpoint).unwrap_or_default();
            let files = crate::playback::video_files(&metadata).unwrap_or_default();
            if reuse_pack && let Some(i) = batch_file(&a, playing, ep, current, &files) {
                return Msg::Prepared(ticket, Some(Step::Select(i)));
            }
            let q = sources::query(&a, ep);
            let step = sources::search(a, ep, &q, &audio, adult, &provider)
                .ok()
                .and_then(|mut items| {
                    policy.filter(&mut items);
                    items
                        .into_iter()
                        .filter(|r| r.usable(&qualities))
                        .find_map(|r| {
                            if r.hash.eq_ignore_ascii_case(&hash) {
                                // A multi-season release can also contain a sequel.
                                r.target
                                    .as_ref()?
                                    .file(&files)
                                    .filter(|i| *i != current)
                                    .map(Step::Select)
                            } else {
                                Some(Step::Candidate(r))
                            }
                        })
                });
            Msg::Prepared(ticket, step)
        });
    }

    pub(super) fn preparation_step(&mut self, ctx: &Context, step: Option<Step>) {
        if self.playing.is_none()
            || !self.lib.prepare_next
            || self.together.connected()
            || self.preparation.episode.is_none()
        {
            self.preparation = Preparation::default();
            return;
        }
        let ticket = self.preparation.ticket;
        match step {
            Some(Step::Candidate(r)) => {
                let Ok(worker) = Torrent::start(&self.root, &r.hash, r.download_id) else {
                    return;
                };
                let requests = [
                    worker.files_request(),
                    worker.files_request(),
                    worker.files_request(),
                ];
                self.preparation.background = Some(worker);
                self.preparation.release = Some(r.clone());
                self.work(ctx, move || {
                    let file = requests
                        .into_iter()
                        .find_map(|request| {
                            thread::sleep(Duration::from_millis(250));
                            request().ok()
                        })
                        .and_then(|files| r.target?.file(&files));
                    Msg::Prepared(ticket, file.map(Step::Select))
                });
            }
            Some(Step::Select(i)) => {
                // A selection change leaves every previously downloaded piece
                // on disk. Give the next episode its own lifetime even if the
                // two files share a release.
                let batch = self.preparation.background.is_none();
                if batch && let Some(t) = &self.torrent {
                    self.preparation.background =
                        Torrent::start(&self.root, &t.hash, t.download_id).ok();
                }
                let Some(worker) = &self.preparation.background else {
                    return;
                };
                let add = worker.select_file(i, self.lib.cache_limit_gb);
                let endpoint = worker.endpoint();
                self.work(ctx, move || {
                    if batch {
                        thread::sleep(Duration::from_millis(250));
                    }
                    // Keep the release in rqbit. Only range reads should fetch data
                    // until this episode takes over as the active stream.
                    let added = add().and_then(|_| only_files(&endpoint, &[]));
                    Msg::Prepared(ticket, added.ok().map(|_| Step::Ready(i)))
                });
            }
            Some(Step::Ready(i)) => {
                let Some(worker) = &self.preparation.background else {
                    return;
                };
                self.preparation.file = Some(i);
                let endpoint = worker.endpoint();
                thread::spawn(move || {
                    let _ = warm(&endpoint, i);
                });
            }
            None => {
                // Leave the key set after failure to avoid retrying every stats poll.
                self.preparation.background = None;
            }
        }
    }

    pub(super) fn take_prepared(&mut self) -> Preparation {
        let prepared = std::mem::take(&mut self.preparation);
        if prepared.file.is_some() {
            prepared
        } else {
            Preparation::default()
        }
    }

    pub(super) fn stop_for_next(&mut self) -> Preparation {
        let prepared = self.take_prepared();
        self.stop(); // Record progress while the old source is still available.
        self.torrent = None;
        prepared
    }

    pub(super) fn promote_prepared(&mut self, ctx: &Context) -> bool {
        let ready = std::mem::take(&mut self.preparation);
        if !self.lib.prepare_next
            || self.lib.manual_source
            || self.together.connected()
            || ready.episode != self.selected.as_ref().map(|a| (a.id, self.ep))
        {
            return false;
        }
        let (Some(t), Some(i)) = (ready.background, ready.file) else {
            return false;
        };
        if let Some(a) = &self.selected
            && !self.lib.source_policy(a.id, self.ep).allows(&t.hash)
        {
            return false;
        }
        // A saved choice may have a different timeline. Validate it before
        // using its resume time, even when another file is ready to play.
        if self
            .selected
            .as_ref()
            .and_then(|a| self.lib.entries.get(&a.id))
            .and_then(|entry| entry.sources.get(&self.ep))
            .is_some_and(|(hash, _, index)| !hash.eq_ignore_ascii_case(&t.hash) || *index != i)
        {
            return false;
        }
        self.cancel_source();
        if !self.lib.private
            && let Some(release) = ready.release
        {
            // A fresh search is still needed to list alternative sources.
            self.lib.player.save_release(&release);
        }
        self.dialog = Some(Dialog::Resuming);
        self.file_choice = Some(i);
        self.attempted.insert(t.hash.to_ascii_lowercase());
        self.auto_source = true;
        let endpoint = t.endpoint();
        self.torrent = Some(t);
        let generation = self.generation;
        self.work(ctx, move || {
            let result = only_files(&endpoint, &[i]).map(|_| format!("{endpoint}/stream/{i}"));
            Msg::Ready(generation, result)
        });
        true
    }
}
#[cfg(test)]
#[path = "preparation_tests.rs"]
mod tests;
