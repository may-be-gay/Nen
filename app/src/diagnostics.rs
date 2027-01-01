use crate::library::{Profiles, is_link};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    sync::{Arc, Mutex, mpsc},
    thread,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    },
    System::{SystemInformation::GetSystemTime, Time::SystemTimeToFileTime},
};

const FILE_LIMIT: usize = 128 * 1024;
const PREVIEW_LIMIT: usize = 10_000;

// The event list is also the allowlist for files from earlier sessions.
// No user input, server messages, or other free text enters this log.
macro_rules! events {
    ($($kind:ident => $label:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) enum Event { Start, $($kind),+ }

        impl Event {
            fn label(self) -> &'static str {
                match self {
                    Self::Start => "Nen started, build ",
                    $(Self::$kind => $label),+
                }
            }
            fn valid(text: &str) -> bool {
                matches!(text, $($label)|+) || text.strip_prefix(Self::Start.label()).is_some_and(|id| {
                    id == "dev" || (id.len() == 7 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                })
            }
        }
    };
}

events! {
    HomeReady => "Home loaded",
    HomeFailed => "Home failed to load",
    CatalogFailed => "Catalog request failed",
    DetailsFailed => "Title details failed to load",
    SourceReady => "Sources found",
    NoSources => "No sources found",
    SourceFailed => "Source request failed",
    FilesFailed => "Source file list failed to load",
    StreamReady => "Stream ready",
    StreamFailed => "Stream failed",
    EditSourceFailed => "Fan edit source failed",
    EditFileFailed => "Fan edit file failed to load",
    PlayerReady => "Player ready",
    Buffering => "Buffering",
    Resumed => "Playback resumed",
    PlayerFailed => "Player failed",
    PlayerEnd => "Playback ended",
    DownloadFinished => "Download completed",
    DownloadFailed => "Download failed",
    DiskFull => "Not enough disk space",
    FolderMissing => "Download folder missing",
    SyncFailed => "Account request failed",
    SyncFinished => "Account request completed",
    CommentsFailed => "Comments request failed",
    CacheCleared => "Cache cleared",
    CacheFailed => "Could not clear cache",
}

fn stamp(t: &SYSTEMTIME) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn valid_line(line: &str) -> bool {
    let Some((date, event)) = line.split_once("  ") else {
        return false;
    };
    if date.len() != 20 || !date.is_ascii() || !Event::valid(event) {
        return false;
    }
    let t = SYSTEMTIME {
        wYear: date[..4].parse().unwrap_or_default(),
        wMonth: date[5..7].parse().unwrap_or_default(),
        wDay: date[8..10].parse().unwrap_or_default(),
        wHour: date[11..13].parse().unwrap_or_default(),
        wMinute: date[14..16].parse().unwrap_or_default(),
        wSecond: date[17..19].parse().unwrap_or_default(),
        ..Default::default()
    };
    stamp(&t) == date && unsafe { SystemTimeToFileTime(&t, &mut FILETIME::default()) != 0 }
}

pub(crate) fn valid_preview(text: &str) -> bool {
    !text.is_empty() && text.len() <= PREVIEW_LIMIT && text.split('\n').all(valid_line)
}

// All entries are complete ASCII lines. Always trim from a line boundary.
fn trim(text: &mut String, limit: usize) {
    if text.len() > limit {
        let start = text.len() - limit - 1;
        if let Some(end) = text[start..].find('\n') {
            text.drain(..=start + end);
        }
    }
}

#[derive(Default)]
struct Buffer {
    tail: String,
    pending: String,
}

#[derive(Default)]
pub(crate) struct Log {
    wake: Option<mpsc::SyncSender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    buffer: Arc<Mutex<Buffer>>,
}

impl Log {
    pub(crate) fn open(root: &Path, profile: u32) -> Self {
        let root = root.to_owned();
        let (tx, rx) = mpsc::sync_channel(1);
        let buffer = Arc::new(Mutex::new(Buffer::default()));
        let history = buffer.clone();
        let worker = thread::Builder::new()
            .spawn(move || {
                let _ = write_log(&root, profile, rx, history);
            })
            .ok();
        let log = Self {
            wake: Some(tx),
            worker,
            buffer,
        };
        log.record(Event::Start);
        log
    }

    pub(crate) fn enabled(&self) -> bool {
        self.wake.is_some()
    }

    pub(crate) fn record(&self, event: Event) {
        let Some(tx) = &self.wake else { return };
        let mut utc = SYSTEMTIME::default();
        unsafe { GetSystemTime(&mut utc) };
        let build = if matches!(event, Event::Start) {
            env!("NEN_BUILD_COMMIT").get(..7).unwrap_or("dev")
        } else {
            ""
        };
        let line = format!("{}  {}{}\n", stamp(&utc), event.label(), build);
        if let Ok(mut buffer) = self.buffer.lock() {
            buffer.tail.push_str(&line);
            trim(&mut buffer.tail, PREVIEW_LIMIT);
            // Batch bursts without waiting for disk or losing newer events.
            if self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
                buffer.pending.push_str(&line);
                trim(&mut buffer.pending, FILE_LIMIT);
                let _ = tx.try_send(());
            }
        }
    }

    pub(crate) fn preview(&self) -> Option<String> {
        let text = self
            .buffer
            .lock()
            .ok()?
            .tail
            .trim_end_matches('\n')
            .to_string();
        valid_preview(&text).then_some(text)
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        // Drain pending writes before a profile can be reopened or deleted.
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn open_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if !meta.is_file()
        || is_link(&meta)
        || unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
    {
        return Err(io::Error::other("Invalid log file."));
    }
    Ok(file)
}

fn replace(file: &mut File, text: &str) -> io::Result<()> {
    file.rewind()?;
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)
}

fn read_log(file: &mut File) -> io::Result<String> {
    let len = file.metadata()?.len();
    let start = len.saturating_sub(FILE_LIMIT as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.take(FILE_LIMIT as u64).read_to_end(&mut data)?;
    let mut clean = String::new();
    for raw in data
        .split_inclusive(|b| *b == b'\n')
        .skip(usize::from(start != 0))
    {
        if let Ok(line) = std::str::from_utf8(raw)
            && let Some(entry) = line.strip_suffix('\n')
            && valid_line(entry)
        {
            clean.push_str(line);
        }
    }
    if len != clean.len() as u64 {
        replace(file, &clean)?;
    }
    Ok(clean)
}

fn write_log(
    root: &Path,
    profile: u32,
    rx: mpsc::Receiver<()>,
    buffer: Arc<Mutex<Buffer>>,
) -> io::Result<()> {
    // Pin the directory during open. Rotation writes through the checked
    // handles, so it never follows replacement paths or overwrites a link.
    let dir = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || is_link(&meta) {
        return Ok(());
    }
    // OPEN_REPARSE_POINT only protects the final path component.
    for parent in root.ancestors().skip(1) {
        if !parent.as_os_str().is_empty() && is_link(&parent.symlink_metadata()?) {
            return Ok(());
        }
    }
    let [path, prior] = Profiles::log_paths(root, profile);
    let mut current = open_file(&path)?;
    let mut previous = open_file(&prior)?;
    drop(dir);
    let mut history = read_log(&mut previous)?;
    let mut content = read_log(&mut current)?;
    history.push_str(&content);
    trim(&mut history, PREVIEW_LIMIT);
    if let Ok(mut recent) = buffer.lock() {
        history.push_str(&recent.tail);
        trim(&mut history, PREVIEW_LIMIT);
        recent.tail = history;
    }
    for () in rx {
        let batch = {
            let Ok(mut data) = buffer.lock() else { break };
            std::mem::take(&mut data.pending)
        };
        if content.len() + batch.len() > FILE_LIMIT {
            replace(&mut previous, &content)?;
            replace(&mut current, "")?;
            content.clear();
        }
        current.write_all(batch.as_bytes())?;
        content.push_str(&batch);
    }
    Ok(())
}
