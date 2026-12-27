//! File identity and Windows delete-on-close support for smart downloads.
use super::*;
use std::fs::OpenOptions;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FileDispositionInfo, GetFileInformationByHandle,
    SetFileInformationByHandle,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::video_save) struct Stamp {
    volume: u32,
    index: u64,
    created: u64,
    modified: u64,
    pub(super) size: u64,
}

impl Stamp {
    fn read(file: &File) -> io::Result<Self> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file holds a live handle for the call and info is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let join = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
        let c = info.ftCreationTime;
        let m = info.ftLastWriteTime;
        let stamp = Self {
            volume: info.dwVolumeSerialNumber,
            index: join(info.nFileIndexHigh, info.nFileIndexLow),
            created: join(c.dwHighDateTime, c.dwLowDateTime),
            modified: join(m.dwHighDateTime, m.dwLowDateTime),
            size: join(info.nFileSizeHigh, info.nFileSizeLow),
        };
        let meta = file.metadata()?;
        if !meta.is_file()
            || is_link(&meta)
            || info.nNumberOfLinks != 1
            || stamp.index == 0
            || stamp.size == 0
        {
            return Err(io::Error::other(CHANGED));
        }
        Ok(stamp)
    }

    pub(in crate::app::video_save) fn published(file: File, path: &Path) -> Option<Self> {
        // Windows can update LastWriteTime when the last writer closes.
        // Compare identities on both sides of the close before taking ownership.
        let before = Self::read(&file).ok()?;
        drop(file);
        let after = Self::read(&Self::open(path, false).ok()?).ok()?;
        (before
            == Self {
                modified: before.modified,
                ..after
            })
        .then_some(after)
    }

    fn open(path: &Path, delete: bool) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | if delete { DELETE } else { 0 })
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    }

    pub(super) fn check(&self, path: &Path, delete: bool) -> io::Result<File> {
        let file = Self::open(path, delete)?;
        if *self != Self::read(&file)? {
            return Err(io::Error::other(CHANGED));
        }
        Ok(file)
    }

    pub(super) fn remove(&self, path: &Path) -> io::Result<()> {
        // Delete through the checked handle. A path-based remove after a
        // metadata check could delete a different file during a rename.
        let file = self.check(path, true)?;
        Self::delete_on_close(&file, true)
    }

    pub(in crate::app::video_save) fn delete_on_close(file: &File, delete: bool) -> io::Result<()> {
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: delete };
        // SAFETY: disposition matches FileDispositionInfo and lives through the call.
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

pub(in crate::app::video_save) fn partial(dir: &Path) -> io::Result<NamedTempFile> {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
    let out = tempfile::Builder::new()
        .prefix(".nen-")
        .suffix(".part")
        .make_in(dir, |path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                .open(path)
        })?;
    // Windows releases the partial when the last writer closes, even if Nen
    // terminates without running Rust destructors. Clear only for publication.
    Stamp::delete_on_close(out.as_file(), true)?;
    Ok(out)
}
