//! An explicit download stays on the chosen release, even after a retry.
//! A different audio mix or container cannot resume the same partial file.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct EditFile {
    pub(super) series: u64,
    pub(super) edit: &'static Edit,
    pub(super) source: usize,
}

impl EditFile {
    pub(super) fn new(series: u64, edit: &'static Edit, source: usize) -> Option<Self> {
        let listed = if source == edition::RELEASE {
            edit.release.is_some()
        } else {
            source < edit.sources.len()
        };
        (listed && edit.index(series).is_some()).then_some(Self {
            series,
            edit,
            source,
        })
    }

    fn drive(self) -> bool {
        self.series == edits::BLEACH && self.source == edition::DRIVE
    }

    pub(super) fn release_link(self) -> Option<&'static str> {
        (self.series == edits::ONE_PIECE && self.source != edition::RELEASE)
            .then(|| self.edit.sources[self.source].as_str())
    }

    fn extension(self) -> &'static str {
        if self.source == edition::RELEASE
            || self.drive()
            || (self.series == edits::ONE_PIECE && self.source == 0)
        {
            "mkv"
        } else {
            "mp4"
        }
    }

    pub(super) fn name(self) -> String {
        let project = edits::name(self.series).unwrap();
        let label = safe_stem(&self.edit.label(false));
        let variant = if self.source == edition::RELEASE {
            "Torrent"
        } else if self.drive() {
            "Dual audio"
        } else {
            edition::source_name(self.series, self.source)
        };
        format!("{project} - {label} - {variant}.{}", self.extension())
    }

    fn resolve(self) -> Result<String> {
        let source = self
            .edit
            .sources
            .get(self.source)
            .ok_or("Missing edit source.")?;
        if self.drive() {
            edition::resolve_drive(source)
        } else {
            edition::resolve(source)
        }
    }
}

impl Transfer {
    pub(super) fn edited(
        file: EditFile,
        path: PathBuf,
        private: bool,
        playing: Option<&Playing>,
    ) -> Self {
        let mut job = Self::queued(path, None, private);
        job.edit = Some(file);
        // Share the checked torrent or direct link only for the exact same version.
        if let Some(p) = playing
            && matches!(&p.item, Item::Edit(a, row, i) if a.id == file.series && row.id == file.edit.id && *i == file.source)
        {
            if file.source != edition::RELEASE {
                job.resolved = p.edit_url.clone();
            } else if let Some(stream) = &p.edit_stream
                && let Some((index, length)) = stream.playing_edit()
            {
                job.selected = Some(Selected::new(stream, index));
                job.expected = length;
            }
        }
        job
    }

    pub(super) fn begin_edit(&mut self, ctx: &Context, root: &Path, file: EditFile) -> Result<()> {
        if file.source == edition::RELEASE {
            if let Some(source) = self.selected.as_ref().and_then(|s| s.worker.upgrade()) {
                return self.copy(source).map_err(|e| e.to_string());
            }
            let (hash, mirror) = file.edit.release.as_ref().ok_or("Missing torrent.")?;
            return self.list(ctx, root, hash, *mirror, Match::Edit(file.edit));
        }
        if let Some(url) = self.resolved.take() {
            return self.start_direct(ctx, url);
        }
        self.phase = Phase::Resolving(request(ctx, move || file.resolve()));
        Ok(())
    }

    pub(super) fn start_direct(&mut self, ctx: &Context, url: String) -> Result<()> {
        let ext = self.edit.ok_or("Missing edit.")?.extension();
        self.prepare_output().map_err(|e| e.to_string())?;
        let handle = self
            .output
            .as_ref()
            .unwrap()
            .as_file()
            .try_clone()
            .map_err(|e| e.to_string())?;
        self.phase = Phase::Direct(direct::Direct::start(
            ctx,
            url,
            handle,
            self.expected,
            ext,
            self.download_limit(),
        )?);
        Ok(())
    }
}

impl App {
    pub(in crate::app) fn download_edit(
        &mut self,
        series: u64,
        edit: &'static Edit,
        source: usize,
    ) {
        let Some(file) = EditFile::new(series, edit, source) else {
            self.player_notice("This version is unavailable.");
            return;
        };
        let ext = file.extension();
        let Some(path) = self
            .default_download_folder()
            .map(|dir| dir.join(file.name()))
            .or_else(|| {
                rfd::FileDialog::new()
                    .set_title("Save video")
                    .set_file_name(file.name())
                    .add_filter(ext.to_uppercase(), &[ext])
                    .save_file()
            })
        else {
            return;
        };
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            || !path
                .parent()
                .is_some_and(|dir| safe_folder(dir, &self.root))
        {
            self.player_notice(&format!(
                "Choose a .{ext} file outside the Nen data folder."
            ));
            return;
        }
        self.enqueue(Transfer::edited(
            file,
            path,
            self.lib.private,
            self.playing.as_ref(),
        ));
    }
}
