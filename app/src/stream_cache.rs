//! Only Nen's private streaming directories belong here. A saved video is
//! a separate export. Never enumerate Downloads, media libraries or profiles.
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const STREAMS: &str = "stream-cache";
const PREFIX: &str = "stream-";
const RANDOM_LEN: usize = 24;

// Reject all Windows reparse points, including directory junctions.
fn directory(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() && !crate::library::is_link(&m) => Ok(true),
        Ok(_) => Err(io::Error::other("Unexpected stream cache path.")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn data_root(path: &Path) -> io::Result<bool> {
    // Installed data is under %LOCALAPPDATA%\Nen\Desktop. Check Nen too.
    if let Some(parent) = path.parent().filter(|p| p.ends_with("Nen")) {
        directory(parent)?;
    }
    directory(path)
}

pub fn session(root: &Path) -> io::Result<TempDir> {
    let base = root.join(STREAMS);
    data_root(root)?;
    fs::create_dir_all(&base)?;
    directory(&base)?;
    tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(RANDOM_LEN)
        .tempdir_in(base)
}

pub fn clear_previous_downloads(root: &Path) -> io::Result<()> {
    let mut jobs = Cleanup::default();
    jobs.legacy(root, "downloads");
    if jobs.retry {
        return Err(io::Error::other("Could not remove all temporary files."));
    }
    Ok(())
}

fn session_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|s| s.len() == RANDOM_LEN && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[derive(Default)]
pub struct Cleanup {
    paths: Vec<PathBuf>,
    retry: bool,
}

impl Cleanup {
    fn collect(&mut self, root: &Path, part: &str, matches: fn(&str) -> bool) -> io::Result<()> {
        let base = root.join(part);
        if !data_root(root)? || !directory(&base)? {
            return Ok(());
        }
        for item in fs::read_dir(base)? {
            let item = item?;
            if item.file_name().to_str().is_some_and(matches) && item.file_type()?.is_dir() {
                self.paths.push(item.path());
            }
        }
        Ok(())
    }

    // Snapshot before the first player can start, under the library lock.
    // New streams always have fresh names, even for the same torrent.
    pub fn startup(root: &Path) -> Self {
        let mut jobs = Self::default();
        jobs.retry = jobs.collect(root, STREAMS, session_name).is_err();
        jobs
    }

    fn sweep(&mut self) -> usize {
        let mut removed = 0;
        for path in self.paths.drain(..) {
            // Recheck the path after the handoff. remove_dir_all itself
            // does not follow links inside the directory.
            let result = (|| {
                let parent = path.parent().unwrap();
                if data_root(parent.parent().unwrap())? && directory(parent)? && directory(&path)? {
                    fs::remove_dir_all(&path)?;
                    removed += 1;
                }
                Ok::<_, io::Error>(())
            })();
            self.retry |= result.is_err();
        }
        removed
    }

    pub fn clear_unused(mut self) -> io::Result<()> {
        self.sweep();
        if self.retry {
            return Err(io::Error::other("Some stream files are still in use."));
        }
        Ok(())
    }

    fn legacy(&mut self, root: &Path, part: &str) -> usize {
        if self
            .collect(root, part, crate::catalog::valid_hash)
            .is_err()
        {
            self.retry = true;
        }
        self.sweep()
    }

    fn test_build(&mut self, root: &Path) -> io::Result<usize> {
        if !directory(root)?
            || !(directory(&root.join("downloads"))? || directory(&root.join(STREAMS))?)
        {
            return Ok(0);
        }
        // A test build can still be running alongside the installed app.
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("library.lock"))?;
        lock.try_lock()?;
        self.collect(root, STREAMS, session_name)?;
        self.sweep();
        Ok(self.legacy(root, "downloads"))
    }

    // Run on every launch. An interrupted upgrade or a locked file must
    // never permanently disable cleanup. No migration marker is needed.
    pub fn run(
        mut self,
        root: &Path,
        previous: Option<(PathBuf, PathBuf)>,
    ) -> Option<&'static str> {
        self.sweep();
        let mut removed = 0;
        // Custom test directories can be arbitrary. Only a recognized Nen
        // profile or the standard app folders can own a legacy cache.
        if previous.is_some()
            || root.ends_with("Nen Rust Test")
            || root.join("profiles.json").is_file()
            || root.join("library.json").is_file()
        {
            removed += self.legacy(root, "downloads");
        }
        if let Some((electron, test)) = previous {
            removed += self.legacy(&electron, "torrents");
            match self.test_build(&test) {
                Ok(count) => removed += count,
                Err(_) => self.retry = true,
            }
        }
        if self.retry {
            Some("Some temporary files could not be removed. Nen will retry at the next start.")
        } else if removed > 0 {
            Some(
                "A bug kept temporary streaming files. Nen removed them. Your saved videos are unchanged.",
            )
        } else {
            None
        }
    }
}

// Reserve a full selected video before its worker starts. Include
// prefetch, a pending source switch and explicit downloads in the same
// allowance. Two consumers of the same worker use one reservation.
static RESERVED: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
const GB: u64 = 1_000_000_000;

#[derive(Default)]
pub(crate) struct Reservation(u64);

impl Reservation {
    pub fn reserve(&mut self, length: u64, limit_gb: u32) -> Result<(), String> {
        if length == 0 {
            return Err("Cannot check the file size for the stream limit.".into());
        }
        let mut used = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
        let other = *used - self.0;
        if length > (GB * u64::from(limit_gb)).saturating_sub(other) {
            return Err(
                "Stream limit reached. Choose a smaller video or change Settings > Storage.".into(),
            );
        }
        *used = other + length;
        self.0 = length;
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        *RESERVED.lock().unwrap_or_else(|e| e.into_inner()) -= self.0;
    }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub(crate) fn free_bytes(folder: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut free = 0;
    // The first output is the free space available to this user.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide(folder).as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

// Sparse episode files have the final length before they hold any data.
// Count the allocated ranges instead of the declared video length.
fn on_disk(path: &Path, file: &fs::Metadata) -> u64 {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_SPARSE_FILE, GetCompressedFileSizeW,
    };
    if file.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
        let mut high = 0;
        let low = unsafe { GetCompressedFileSizeW(wide(path).as_ptr(), &mut high) };
        if low != u32::MAX {
            return (u64::from(high) << 32) | u64::from(low);
        }
    }
    file.len()
}

fn size(dir: &Path, json_only: bool) -> io::Result<u64> {
    let mut bytes = 0_u64;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        if !directory(&path)? {
            continue;
        }
        for item in fs::read_dir(path)? {
            let item = item?;
            let meta = match item.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if crate::library::is_link(&meta) {
                continue;
            }
            if meta.is_dir() && !json_only {
                pending.push(item.path());
            } else if meta.is_file()
                && (!json_only
                    || item.path().extension().is_some_and(|s| s == "json")
                    || item.file_name() == crate::catalog::offline::FILE)
            {
                bytes = bytes.saturating_add(on_disk(&item.path(), &meta));
            }
        }
    }
    Ok(bytes)
}

pub(crate) struct Usage {
    pub streaming: u64,
    pub catalog: u64,
    pub free: Option<u64>,
}

impl Usage {
    pub fn read(root: &Path) -> io::Result<Self> {
        data_root(root)?;
        let mut cache = Cleanup::default();
        cache.collect(root, STREAMS, session_name)?;
        cache.collect(root, "downloads", crate::catalog::valid_hash)?;
        let mut streaming = 0_u64;
        for path in cache.paths {
            streaming = streaming.saturating_add(size(&path, false)?);
        }
        Ok(Self {
            streaming,
            catalog: size(&root.join("catalog"), true)?,
            free: free_bytes(root),
        })
    }
}
