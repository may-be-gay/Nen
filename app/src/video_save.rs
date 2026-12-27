//! Manual and opt-in smart downloads. A queued job owns a destination, not a running
//! torrent. Only the active writer holds a worker after playback stops.
use super::*;
use crate::playback::{Process, TorrentWorker};
use crate::{library::is_video, stream_cache};
use std::collections::VecDeque;
use std::io::{self, Seek, SeekFrom};
use std::path::Path;
use std::process::Stdio;
use std::sync::Weak;
use tempfile::NamedTempFile;

const MANUAL_DOWNLOAD: &str = "Choose a source in the player, then select Download video.";
const MISSING_FOLDER: &str = "Download folder unavailable. Restore the folder and retry.";
const DRIVE_FULL: &str = "Not enough free space on the destination drive.";
const EXISTS: &str = "A video with this name is already in the download folder.";

#[path = "batch_save.rs"]
mod batch;
#[path = "direct_save.rs"]
mod direct;
#[path = "edited_save.rs"]
mod edited;
#[path = "download_folder.rs"]
mod folder;
#[path = "storage_settings.rs"]
mod settings;
#[path = "smart_downloads.rs"]
mod smart;
use edited::EditFile;
#[path = "download_window.rs"]
mod window;
pub(super) use window::Closing;

#[derive(Default)]
pub(super) struct Downloads {
    queue: VecDeque<Transfer>,
    storage: settings::Storage,
    batch: Option<batch::Batch>,
    smart: smart::State,
}

impl Downloads {
    pub(super) fn busy(&self) -> bool {
        !self.queue.is_empty()
    }
}

// A weak reference lets a queued export reuse the player if it is still
// open. After Back or Pause, reopen only this exact hash and file index.
struct Selected {
    hash: String,
    download_id: Option<u64>,
    index: usize,
    endpoint: String,
    worker: Weak<TorrentWorker>,
}

impl Selected {
    fn new(t: &Torrent, index: usize) -> Self {
        Self {
            hash: t.hash.clone(),
            download_id: t.download_id,
            index,
            endpoint: t.endpoint(),
            worker: Arc::downgrade(&t.worker),
        }
    }
}

type Reply<T> = mpsc::Receiver<Result<T>>;

fn request<T: Send + 'static>(
    ctx: &Context,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Reply<T> {
    let ctx = ctx.clone();
    let (send, recv) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(work());
        ctx.request_repaint();
    });
    recv
}

fn reply<T>(rx: &Reply<T>) -> Result<Option<T>> {
    match rx.try_recv() {
        Ok(r) => r.map(Some),
        Err(mpsc::TryRecvError::Empty) => Ok(None),
        Err(mpsc::TryRecvError::Disconnected) => Err("Download interrupted.".into()),
    }
}

enum Match {
    Saved(usize),
    Release(Release),
    Edit(&'static Edit),
}

enum Phase {
    Queued,
    Paused,
    Failed(String),
    Searching(Reply<Release>),
    Resolving(Reply<String>),
    Direct(direct::Direct),
    Listing(Box<Torrent>, Box<Match>, Reply<Files>),
    Selecting(Box<Torrent>, usize, Reply<(String, u64)>),
    Writing(Process, Arc<TorrentWorker>),
    Saving(Reply<Option<smart::Stamp>>),
}

pub(super) struct Transfer {
    // Drop the writer before its temporary file.
    phase: Phase,
    output: Option<NamedTempFile>,
    destination: PathBuf,
    selected: Option<Selected>,
    resolved: Option<String>,
    episode: Option<(Arc<Anime>, u32)>,
    // A batch can explicitly opt into automatic matching for this series only.
    allow_search: Option<bool>,
    edit: Option<EditFile>,
    smart: Option<smart::Target>,
    expected: u64,
    private: bool,
}

fn file_info(endpoint: &str, index: usize) -> Result<(String, u64)> {
    let details = preparation::details(endpoint)?;
    let file = &details["files"][index];
    let length = file["length"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("Missing file size.")?;
    let name = file["name"]
        .as_str()
        .and_then(|v| Path::new(v).file_name())
        .and_then(|v| v.to_str())
        .filter(|name| is_video(Path::new(name)))
        .ok_or("No matching video file.")?;
    Ok((name.to_owned(), length))
}

fn safe_stem(title: &str) -> String {
    let stem: String = title
        .chars()
        .take(100)
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    stem.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_name(title: &str, ep: u32) -> String {
    format!("{} - {ep:02}", safe_stem(title))
}

fn safe_folder(dir: &Path, root: &Path) -> bool {
    // Also reject a junction or a path with '..' leading back to app data.
    if !dir.is_absolute() || !dir.is_dir() {
        return false;
    }
    match (dir.canonicalize(), root.canonicalize()) {
        (Ok(dir), Ok(root)) => !dir.starts_with(root),
        _ => false,
    }
}

fn writer(output: &NamedTempFile, url: &str, expected: u64) -> io::Result<Process> {
    // This writer is only for the local authenticated rqbit stream. External
    // files use direct_save, with the network policy applied to every range.
    if !crate::network::local(url) && !(cfg!(test) && url.starts_with("file:///")) {
        return Err(io::Error::other("Expected a local video stream."));
    }
    let mut file = output.as_file().try_clone()?;
    let offset = file.seek(SeekFrom::End(0))?;
    if offset >= expected {
        return Err(io::Error::other("Unexpected partial file length."));
    }
    let mut command = catalog::command("curl.exe");
    command.args([
        "--disable",
        "--silent",
        "--fail",
        "--noproxy",
        "*",
        "--speed-time",
        "120",
        "--speed-limit",
        "1",
        "--output",
        "-",
    ]);
    command.arg("--max-filesize").arg(expected.to_string());
    // curl rejects a server that cannot honor the resume offset. Never
    // append an entire file after a partial one.
    if offset > 0 {
        command.arg("--continue-at").arg(offset.to_string());
    }
    command
        .arg("--")
        .arg(url)
        .stdout(Stdio::from(file))
        .spawn()
        .map(Process)
}

fn publish(
    output: NamedTempFile,
    destination: &Path,
    expected: u64,
    managed: bool,
) -> io::Result<File> {
    if output.as_file().metadata()?.len() != expected {
        return Err(io::Error::other("Incomplete video file."));
    }
    output.as_file().sync_all()?;
    if managed {
        smart::Stamp::delete_on_close(output.as_file(), false)?;
    }
    // Another user action could have created the file while it was queued.
    Ok(output.persist_noclobber(destination)?)
}

impl Transfer {
    fn queued(destination: PathBuf, episode: Option<(Arc<Anime>, u32)>, private: bool) -> Self {
        Self {
            phase: Phase::Queued,
            output: None,
            destination,
            episode,
            allow_search: None,
            edit: None,
            smart: None,
            expected: 0,
            selected: None,
            resolved: None,
            private,
        }
    }

    fn copied(&self) -> u64 {
        self.output
            .as_ref()
            .and_then(|o| o.as_file().metadata().ok())
            .map_or(0, |m| m.len())
    }

    fn same_target(&self, other: &Transfer) -> bool {
        if self.destination == other.destination {
            return true;
        }
        // A pending TV job doesn't have an extension until it finds a source.
        if let (Some((a, n)), Some((b, m))) = (&self.episode, &other.episode) {
            return a.id == b.id && n == m;
        }
        matches!((self.edit, other.edit), (Some(a), Some(b))
            if a.series == b.series && a.edit.id == b.edit.id && a.source == b.source)
    }

    fn already_saved(&self) -> bool {
        if self.episode.is_some() && self.selected.is_none() {
            crate::library::VIDEO_EXTENSIONS
                .iter()
                .any(|ext| self.destination.with_added_extension(ext).exists())
        } else {
            self.destination.exists()
        }
    }

    fn list(
        &mut self,
        ctx: &Context,
        root: &Path,
        hash: &str,
        id: Option<u64>,
        target: Match,
    ) -> Result<()> {
        let t = if let Some(file) = self.edit {
            Torrent::edited(root, file.series, hash, id)?
        } else {
            Torrent::start(root, hash, id)?
        };
        let requests = [t.files_request(), t.files_request(), t.files_request()];
        let rx = request(ctx, move || {
            let mut result = Err("Source unavailable.".into());
            for list in requests {
                thread::sleep(Duration::from_millis(250));
                result = list();
                if result.is_ok() {
                    break;
                }
            }
            result
        });
        self.phase = Phase::Listing(Box::new(t), Box::new(target), rx);
        Ok(())
    }

    fn select(&mut self, ctx: &Context, t: Box<Torrent>, index: usize, limit: u32, fresh: bool) {
        let select = t.select_file(index, limit);
        let endpoint = t.endpoint();
        let rx = request(ctx, move || {
            if fresh {
                thread::sleep(Duration::from_millis(250));
            }
            select()?;
            file_info(&endpoint, index)
        });
        self.phase = Phase::Selecting(t, index, rx);
    }

    fn begin(&mut self, ctx: &Context, root: &Path, lib: &Library) -> Result<()> {
        if let Some(edit) = self.edit {
            return self.begin_edit(ctx, root, edit);
        }
        if let Some(file) = &self.selected {
            if let Some((anime, ep)) = &self.episode
                && !lib.source_policy(anime.id, *ep).allows(&file.hash)
            {
                return Err("This source is blocked. Cancel it and choose another source.".into());
            }
            if let Some(source) = file.worker.upgrade() {
                return self.copy(source).map_err(|e| e.to_string());
            }
            let t = Torrent::start(root, &file.hash, file.download_id)?;
            self.select(ctx, Box::new(t), file.index, lib.cache_limit_gb, true);
            return Ok(());
        }
        let (a, ep) = self.episode.as_ref().ok_or("Missing episode.")?;
        let ep = *ep;
        let policy = lib.source_policy(a.id, ep);
        let auto = self.allow_search.unwrap_or(!lib.manual_source);
        if let Some((hash, id, index)) = lib
            .entries
            .get(&a.id)
            .and_then(|e| e.sources.get(&ep))
            .filter(|r| policy.allows(&r.0) && (!auto || lib.saved_audio_matches(a.id, &r.0)))
        {
            return self.list(ctx, root, hash, *id, Match::Saved(*index));
        }
        if !auto {
            return Err(MANUAL_DOWNLOAD.into());
        }
        let audio = lib.audio_for(a.id).to_owned();
        let adult = lib.show_adult;
        let qualities = lib.qualities.clone();
        let a = a.as_ref().clone();
        self.phase = Phase::Searching(request(ctx, move || {
            let q = catalog::sources::query(&a, ep);
            let mut rows = catalog::sources::search(a, ep, &q, &audio, adult, &policy.provider)?;
            policy.filter(&mut rows);
            rows.into_iter()
                .find(|r| r.usable(&qualities))
                .ok_or_else(|| "No match. Select a source and download from the player.".into())
        }));
        Ok(())
    }

    fn prepare_output(&mut self) -> io::Result<()> {
        let dir = self.destination.parent().unwrap_or(Path::new("."));
        self.validate_smart(dir)?;
        if self.destination.try_exists()? {
            return Err(io::Error::other(EXISTS));
        }
        if stream_cache::free_bytes(dir)
            .is_some_and(|free| free < self.expected.saturating_sub(self.copied()))
        {
            return Err(io::Error::other(DRIVE_FULL));
        }
        if self.output.is_none() {
            self.output = Some(if self.smart.is_some() {
                smart::partial(dir)?
            } else {
                NamedTempFile::new_in(dir)?
            });
        }
        Ok(())
    }

    fn copy(&mut self, worker: Arc<TorrentWorker>) -> io::Result<()> {
        self.prepare_output()?;
        let file = self.selected.as_ref().unwrap();
        let url = format!("{}/stream/{}", file.endpoint, file.index);
        let process = writer(self.output.as_ref().unwrap(), &url, self.expected)?;
        self.phase = Phase::Writing(process, worker);
        Ok(())
    }

    fn advance(&mut self, ctx: &Context, root: &Path, lib: &Library) -> Result<bool> {
        // Move this state out while applying each transition. On failure,
        // dropping it stops the writer and releases the source immediately.
        let mut phase = std::mem::replace(&mut self.phase, Phase::Queued);
        match &mut phase {
            Phase::Queued => {
                self.validate_smart(self.destination.parent().unwrap_or(Path::new(".")))
                    .map_err(|e| e.to_string())?;
                // The user can move or replace a folder while a job is paused.
                if !self
                    .destination
                    .parent()
                    .is_some_and(|dir| safe_folder(dir, root))
                {
                    return Err(MISSING_FOLDER.into());
                }
                // Check again right before opening a source. Another instance
                // may have filled in this episode since the folder scan.
                if self.already_saved() {
                    return Err(EXISTS.into());
                }
                self.begin(ctx, root, lib)?;
            }
            Phase::Searching(rx) => {
                if let Some(r) = reply(rx)? {
                    let hash = r.hash.clone();
                    self.list(ctx, root, &hash, r.download_id, Match::Release(r))?;
                } else {
                    self.phase = phase;
                }
            }
            Phase::Resolving(rx) => {
                if let Some(url) = reply(rx)? {
                    self.start_direct(ctx, url)?;
                } else {
                    self.phase = phase;
                }
            }
            Phase::Direct(worker) => {
                let done = worker.poll();
                if self.expected == 0 && worker.expected() > 0 {
                    self.expected = worker.expected();
                    self.prepare_output().map_err(|e| e.to_string())?;
                }
                if done? {
                    drop(phase);
                    self.save(ctx);
                } else {
                    self.phase = phase;
                }
            }
            Phase::Listing(_, _, rx) => {
                if let Some(files) = reply(rx)? {
                    let Phase::Listing(t, target, _) = phase else {
                        unreachable!()
                    };
                    let index = match *target {
                        Match::Saved(i) => {
                            let (a, ep) = self.episode.as_ref().unwrap();
                            catalog::sources::saved_file(a, *ep, &files, i).0
                        }
                        Match::Release(r) => r.target.and_then(|target| target.file(&files)),
                        Match::Edit(edit) => Some(edition::release_file(edit, &files)?),
                    }
                    .ok_or("No unique file matches this episode. Download from the player.")?;
                    // Check the listed size before asking a torrent worker to fetch bytes.
                    if self.smart.is_some() {
                        let size = t
                            .file_length(index)
                            .filter(|n| *n > 0)
                            .ok_or("Missing file size.")?;
                        if size > self.download_limit() {
                            return Err(smart::LIMIT.into());
                        }
                    }
                    self.select(ctx, t, index, lib.cache_limit_gb, false);
                } else {
                    self.phase = phase;
                }
            }
            Phase::Selecting(t, i, rx) => {
                if let Some((name, length)) = reply(rx)? {
                    if self.expected != 0 && self.expected != length {
                        return Err("The file changed. Start a new download.".into());
                    }
                    if self.selected.is_none() && self.edit.is_none() {
                        let ext = Path::new(&name).extension().ok_or("Missing file type.")?;
                        self.destination = self.destination.with_added_extension(ext);
                    }
                    self.selected = Some(Selected::new(t, *i));
                    self.expected = length;
                    self.copy(t.worker.clone()).map_err(|e| e.to_string())?;
                } else {
                    self.phase = phase;
                }
            }
            Phase::Writing(child, _source) => {
                if let Some(status) = child.0.try_wait().map_err(|e| e.to_string())? {
                    if !status.success() || self.copied() != self.expected {
                        if self.copied() >= self.expected {
                            self.output = None;
                        }
                        return Err("The download stopped. Retry to continue.".into());
                    }
                    self.save(ctx);
                } else {
                    self.phase = phase;
                }
            }
            Phase::Saving(rx) => {
                if let Some(stamp) = reply(rx)? {
                    if let Some(target) = &mut self.smart {
                        target.stamp = stamp;
                    }
                    return Ok(true);
                }
                self.phase = phase;
            }
            _ => self.phase = phase,
        }
        Ok(false)
    }

    fn save(&mut self, ctx: &Context) {
        let output = self.output.take().unwrap();
        let destination = self.destination.clone();
        let expected = self.expected;
        let managed = self.smart.is_some();
        self.phase = Phase::Saving(request(ctx, move || {
            let file =
                publish(output, &destination, expected, managed).map_err(|e| e.to_string())?;
            Ok(if managed {
                smart::Stamp::published(file, &destination)
            } else {
                None
            })
        }));
    }

    fn pause(&mut self, ctx: &Context) {
        if matches!(self.phase, Phase::Saving(_)) {
            return;
        }
        if let Phase::Direct(worker) = &self.phase {
            self.expected = worker.expected().max(self.expected);
        }
        let writing = matches!(self.phase, Phase::Writing(..) | Phase::Direct(_));
        self.phase = Phase::Paused;
        // The last bytes can arrive between drawing Pause and the click.
        // Finish only once the writer exits successfully.
        if writing && self.copied() >= self.expected {
            self.output = None;
        }
        ctx.request_repaint();
    }

    #[cfg(test)]
    pub(super) fn start(
        t: &Torrent,
        index: usize,
        destination: &Path,
        length: u64,
    ) -> io::Result<Self> {
        let mut job = Self::queued(destination.into(), None, true);
        job.selected = Some(Selected::new(t, index));
        job.expected = length;
        job.copy(t.worker.clone())?;
        Ok(job)
    }

    #[cfg(test)]
    pub(super) fn finish(mut self) -> io::Result<()> {
        if let Phase::Writing(ref mut process, _) = self.phase
            && process.0.wait()?.success()
        {
            return publish(
                self.output.take().unwrap(),
                &self.destination,
                self.expected,
                false,
            )
            .map(drop);
        }
        Err(io::Error::other("Incomplete video file."))
    }
}

impl App {
    fn has_download_source(&self, series: u64, episode: u32) -> bool {
        self.lib
            .entries
            .get(&series)
            .and_then(|e| e.sources.get(&episode))
            .is_some_and(|r| self.lib.source_policy(series, episode).allows(&r.0))
    }

    pub(super) fn player_notice(&mut self, message: &str) {
        if let Some(p) = &self.playing {
            let _ = p
                .player
                .control(serde_json::json!(["script-message", "nen-notice", message]));
        } else if !self.dialog.is_some_and(Dialog::is_source) {
            self.notice = message.into();
        }
    }

    pub(super) fn can_download_episode(&self, a: &Anime, ep: u32) -> bool {
        ep > 0
            && !a.upcoming(ep, now())
            && !self.transfer.iter().chain(&self.downloads.queue).any(|t| {
                t.episode
                    .as_ref()
                    .is_some_and(|(series, n)| series.id == a.id && *n == ep)
            })
    }

    pub(super) fn download_episode(&mut self, a: &Anime, ep: u32) {
        if !self.can_download_episode(a, ep) {
            return;
        }
        if self.lib.manual_source && !self.has_download_source(a.id, ep) {
            self.player_notice(MANUAL_DOWNLOAD);
            return;
        }
        let Some(dir) = self
            .default_download_folder()
            .or_else(|| folder::choose(None))
        else {
            return;
        };
        if !safe_folder(&dir, &self.root) {
            self.player_notice("Select a folder outside the Nen data folder.");
            return;
        }
        // The video extension is known only after the manifest matches.
        let path = dir.join(clean_name(&a.title, ep));
        self.enqueue(Transfer::queued(
            path,
            Some((Arc::new(a.clone()), ep)),
            self.lib.private,
        ));
    }

    pub(super) fn download_request(&mut self, ctx: &Context) {
        if let Some(Item::Edit(a, edit, source)) = self.playing.as_ref().map(|p| &p.item) {
            self.download_edit(a.id, edit, *source);
            return;
        }
        let (Some(t), Some(index)) = (&self.torrent, self.file_choice) else {
            return;
        };
        let endpoint = t.endpoint();
        let generation = self.generation;
        self.work(ctx, move || {
            Msg::Download(generation, index, file_info(&endpoint, index))
        });
    }

    pub(super) fn save_episode(&mut self, index: usize, result: Result<(String, u64)>) {
        if self.playing.is_none() || self.file_choice != Some(index) {
            return;
        }
        let Ok((name, length)) = result else {
            self.player_notice("Could not read the video file details.");
            return;
        };
        let Some(t) = &self.torrent else { return };
        let Some(path) = self
            .default_download_folder()
            .map(|dir| {
                // Use the same name as a download from the episode list.
                if let Some(Item::Series(a, n)) = self.playing.as_ref().map(|p| &p.item)
                    && let Some(ext) = Path::new(&name).extension()
                {
                    return dir.join(clean_name(&a.title, *n)).with_added_extension(ext);
                }
                dir.join(&name)
            })
            .or_else(|| rfd::FileDialog::new().set_file_name(&name).save_file())
        else {
            return;
        };
        if !is_video(&path)
            || !path
                .parent()
                .is_some_and(|dir| safe_folder(dir, &self.root))
        {
            self.player_notice("Select a video filename outside the Nen data folder.");
            return;
        }
        let episode = self.playing.as_ref().and_then(|p| match &p.item {
            Item::Series(a, n) => Some((Arc::new(a.clone()), *n)),
            _ => None,
        });
        let mut job = Transfer::queued(path, episode, self.lib.private);
        job.selected = Some(Selected::new(t, index));
        job.expected = length;
        self.enqueue(job);
    }

    fn enqueue(&mut self, job: Transfer) {
        if self
            .transfer
            .iter()
            .chain(&self.downloads.queue)
            .any(|other| other.same_target(&job))
        {
            self.player_notice("This file is already in Downloads.");
            return;
        }
        if job.already_saved() {
            self.player_notice(EXISTS);
            return;
        }
        self.queue_downloads(std::iter::once(job));
    }

    fn queue_downloads(&mut self, jobs: impl IntoIterator<Item = Transfer>) {
        let before = self.downloads.queue.len();
        self.downloads.queue.extend(jobs);
        let count = self.downloads.queue.len() - before;
        if count == 0 {
            return;
        }
        self.closing.finished = false;
        self.closing.quit_pending = false;
        self.downloads.storage.confirm_cancel = false;
        if self
            .downloads
            .queue
            .back()
            .is_some_and(|t| t.smart.is_some())
        {
            self.repaint.request_repaint();
            return;
        }
        if count == 1 {
            self.player_notice("Episode queued. See Settings > Storage.");
        } else {
            self.player_notice(&format!("{count} episodes queued. See Settings > Storage."));
        }
        self.repaint.request_repaint();
    }

    pub(super) fn suspend_transfer(&mut self, ctx: &Context) {
        // Keep partial bytes and the exact source. Only the active job returns
        // to the queue. Jobs paused by the user must remain paused.
        if let Some(mut t) = self
            .transfer
            .take_if(|t| !matches!(t.phase, Phase::Saving(_)))
        {
            t.pause(ctx);
            t.phase = Phase::Queued;
            self.downloads.queue.push_front(t);
        }
    }

    fn wait_for_network(&mut self, ctx: &Context) -> bool {
        if crate::network::status().is_ok() {
            return false;
        }
        self.suspend_transfer(ctx);
        self.transfer.is_none()
    }

    pub(super) fn transfer_tick(&mut self, ctx: &Context) {
        self.smart_tick(ctx);
        if self.wait_for_network(ctx) {
            return;
        }
        if self.transfer.is_none()
            && let Some(next) = self.downloads.queue.iter().position(|t| {
                matches!(t.phase, Phase::Queued) && (t.smart.is_none() || !self.lib.private)
            })
        {
            self.transfer = self.downloads.queue.remove(next);
            self.set_smart_allowance();
        }
        let Some(t) = &mut self.transfer else { return };
        t.private |= self.lib.private;
        match t.advance(ctx, &self.root, &self.lib) {
            Ok(false) => {
                if !self.in_tray() {
                    ctx.request_repaint_after(Duration::from_millis(400));
                }
                return;
            }
            Ok(true) => {
                let done = self.transfer.take().unwrap();
                let automatic = done.smart.is_some();
                if automatic {
                    self.smart_saved(done);
                } else if !done.private {
                    self.lib
                        .saved_downloads
                        .insert(done.destination, done.expected);
                    self.dirty = true;
                }
                self.closing.finished = !self.downloads.busy();
                self.closing.quit_pending = self.closing.finished && self.lib.exit_after_downloads;
                if !automatic {
                    self.player_notice("Episode saved.");
                }
            }
            Err(e) => {
                crate::network::check_disconnect();
                if self.wait_for_network(ctx) {
                    return;
                }
                let mut t = self.transfer.take().unwrap();
                if matches!(e.as_str(), MISSING_FOLDER | DRIVE_FULL | smart::LIMIT) {
                    // Don't open hundreds of sources while the same destination
                    // is offline or full. Keep the original order for Retry failed.
                    let mut before = self.downloads.queue.len();
                    for (index, other) in self.downloads.queue.iter_mut().enumerate() {
                        if matches!(other.phase, Phase::Queued)
                            && (other.destination.parent() == t.destination.parent()
                                || (e == smart::LIMIT && other.smart.is_some()))
                        {
                            before = before.min(index);
                            other.phase = Phase::Failed(e.clone());
                        }
                    }
                    t.phase = Phase::Failed(e);
                    self.downloads.queue.insert(before, t);
                } else {
                    t.phase = Phase::Failed(e);
                    self.downloads.queue.push_back(t);
                }
                self.player_notice("Download stopped. See Settings > Storage.");
            }
        }
        if !self.in_tray() {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
