//! Inspect and copy only the selected tracks. These tools open local files only.
use super::*;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Keep {
    #[default]
    All,
    Off,
    Language(&'static str),
    // The order within the file's embedded audio or subtitle tracks.
    Track(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    pub quality: Option<u16>,
    pub audio: Keep,
    pub subtitles: Keep,
}

pub(super) fn language(code: &str, name: &str) -> Option<(&'static str, &'static str)> {
    let code = code.split(['-', '_', ',']).next()?.to_ascii_lowercase();
    let code = match code.as_str() {
        "ja" | "jp" => "jpn",
        "en" => "eng",
        "es" => "spa",
        "fr" | "fre" => "fra",
        "de" | "ger" => "deu",
        "it" => "ita",
        "pt" => "por",
        "zh" | "chi" => "zho",
        "ko" => "kor",
        "ru" => "rus",
        "ar" => "ara",
        "hi" => "hin",
        s => s,
    };
    let languages = catalog::sources::LANGUAGES;
    languages
        .iter()
        .copied()
        .find(|(key, label)| *key == code || label.eq_ignore_ascii_case(code))
        .or_else(|| {
            if !matches!(code, "" | "und") {
                return None;
            }
            let mut tagged = languages.iter().copied().filter(|(key, label)| {
                name.split(|c: char| !c.is_alphabetic())
                    .any(|w| w.eq_ignore_ascii_case(key) || w.eq_ignore_ascii_case(label))
            });
            let first = tagged.next()?;
            tagged.next().is_none().then_some(first)
        })
}

pub(super) struct Probe {
    pub streams: Vec<Value>,
    pub duration: Option<f64>,
}

pub(super) fn inspect(path: &Path) -> Result<Probe> {
    probe(path, None)
}

// Smart downloads keep a Windows delete-pending handle until publication.
// Read the same handle through stdin so a crash cannot leave a partial file.
pub(super) fn verify_managed_edit(input: &NamedTempFile, cut: &Edit) -> Result<()> {
    let mut file = input.as_file().try_clone().map_err(|e| e.to_string())?;
    file.rewind().map_err(|e| e.to_string())?;
    probe(Path::new("pipe:0"), Some(file))?.verify_cut(cut)
}

impl Probe {
    fn verify_cut(&self, cut: &Edit) -> Result<()> {
        if self.duration.is_some_and(|time| cut.matches_duration(time)) {
            Ok(())
        } else {
            Err("The video length does not match the selected cut. Choose another source.".into())
        }
    }
}

fn probe(path: &Path, input: Option<fs::File>) -> Result<Probe> {
    let mut command = catalog::command(crate::playback::tool("ffprobe.exe")?);
    let protocol = if let Some(file) = input {
        command.stdin(Stdio::from(file));
        "pipe"
    } else {
        "file"
    };
    let probe = command
        .args(["-v", "error", "-protocol_whitelist", protocol, "-show_entries",
            "format=duration:stream=index,codec_type,width,height:stream_tags=language,title:stream_disposition=attached_pic,default,forced,visual_impaired,hearing_impaired,comment",
            "-of", "json", "-i"])
        .arg(path)
        .output()
        .map_err(|_| "Could not start the track reader.")?;
    let mut data: Value =
        serde_json::from_slice(&probe.stdout).map_err(|_| "Could not read this video's tracks.")?;
    if !probe.status.success() {
        return Err("Could not read this video's tracks.".into());
    }
    let duration = data["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.);
    let streams = data["streams"]
        .as_array_mut()
        .map(std::mem::take)
        .ok_or("This source has no video.")?;
    Ok(Probe { streams, duration })
}

// Use the same purpose labels for track selection and the offline report.
// A commentary or a signs-only stream cannot satisfy a dialogue request.
pub(super) fn purpose(stream: &Value) -> &'static str {
    let d = &stream["disposition"];
    let title = stream["tags"]["title"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    let sub = stream["codec_type"] == "subtitle";
    if d["comment"] == 1 || title.contains("commentary") {
        "commentary"
    } else if !sub
        && (d["visual_impaired"] == 1
            || title.contains("audio description")
            || title.contains("descriptive audio"))
    {
        "description"
    } else if sub && (d["forced"] == 1 || title.contains("signs") || title.contains("forced")) {
        "forced"
    } else if sub
        && (d["hearing_impaired"] == 1
            || title.contains("sdh")
            || title.contains("closed captions")
            || title == "cc")
    {
        "sdh"
    } else {
        "full"
    }
}

fn select(streams: &[Value], kind: &str, keep: Keep) -> Result<Vec<u64>> {
    let group: Vec<_> = streams.iter().filter(|s| s["codec_type"] == kind).collect();
    let chosen = match keep {
        Keep::Off => return Ok(Vec::new()),
        Keep::All => return Ok(group.iter().filter_map(|s| s["index"].as_u64()).collect()),
        Keep::Track(n) => group.get(n).copied(),
        Keep::Language(code) => group
            .into_iter()
            .filter(|s| {
                let tags = &s["tags"];
                language(
                    tags["language"].as_str().unwrap_or(""),
                    tags["title"].as_str().unwrap_or(""),
                )
                .is_some_and(|(lang, _)| lang == code)
            })
            .filter(|s| !matches!(purpose(s), "forced" | "commentary"))
            .min_by_key(|s| {
                (
                    purpose(s) == "description",
                    s["disposition"]["default"] != 1,
                )
            }),
    };
    chosen
        .and_then(|s| s["index"].as_u64())
        .map(|n| vec![n])
        .ok_or_else(|| {
            if kind == "subtitle" {
                "No matching subtitle track. Choose another version or change Subtitles.".into()
            } else {
                "No matching audio track. Choose another version or change Audio.".into()
            }
        })
}

impl Selection {
    pub(super) fn audio_language(self) -> Option<&'static str> {
        if let Keep::Language(code) = self.audio {
            Some(code)
        } else {
            None
        }
    }

    // A pack can contain separate dubbed and subtitled copies. Names only
    // decide which file to request. Verify the actual tracks before saving.
    pub(super) fn file_preference(self, path: &str) -> u8 {
        let quality = self.quality.is_some_and(|q| {
            let tag = format!("{q}p");
            path.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|s| s.eq_ignore_ascii_case(&tag))
        });
        let mut score = u8::from(quality);
        if let Some(code) = self.audio_language() {
            let tags = catalog::sources::Audio::parse(path);
            score += match tags.rank(code) {
                0 => 6,
                1 => 4,
                2 if path
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|word| {
                        code == "eng" && word.eq_ignore_ascii_case("dub")
                            || code == "jpn" && word.eq_ignore_ascii_case("sub")
                    }) =>
                {
                    2
                }
                _ => 0,
            };
        }
        score
    }

    pub(super) fn pick_release<'a>(
        self,
        rows: &'a [Release],
        defaults: &[u16],
    ) -> Option<&'a Release> {
        let qualities = self.quality.as_ref().map_or(defaults, std::slice::from_ref);
        let lang = self.audio_language().unwrap_or("");
        rows.iter()
            .filter(|r| r.usable(qualities) && r.audio.rank(lang) < 3)
            .min_by_key(|r| r.audio.rank(lang))
    }

    pub(super) fn prepare(
        self,
        input: NamedTempFile,
        path: &Path,
        length: u64,
        edit: Option<&Edit>,
    ) -> Result<(NamedTempFile, u64)> {
        if input.as_file().metadata().map_err(|e| e.to_string())?.len() != length || length == 0 {
            return Err("The download is incomplete.".into());
        }
        let probe = inspect(input.path())?;
        if let Some(cut) = edit {
            probe.verify_cut(cut)?;
        }
        let streams = probe.streams;
        let video = streams
            .iter()
            .find(|s| {
                s["codec_type"] == "video"
                    && s["disposition"]["attached_pic"] != 1
                    && s["width"].as_u64().is_some_and(|n| n > 0)
            })
            .ok_or("This source has no video.")?;
        if let Some(q) = self.quality {
            let height = video["height"].as_u64().unwrap_or_default();
            let width = video["width"].as_u64().unwrap_or_default();
            // A widescreen movie can have the black bars cropped off.
            let target = u64::from(q);
            if height != target
                && !(height < target && height * 2 > target && width == (target * 16 + 4) / 9)
            {
                return Err(format!("This source does not contain a {q}p video."));
            }
        }
        let audio = select(&streams, "audio", self.audio)?;
        if audio.is_empty() {
            return Err("This source has no audio track.".into());
        }
        let subtitles = select(&streams, "subtitle", self.subtitles)?;
        let tracks = streams
            .iter()
            .filter(|s| matches!(s["codec_type"].as_str(), Some("audio" | "subtitle")))
            .count();
        if tracks == audio.len() + subtitles.len() {
            return Ok((input, length));
        }

        let dir = path.parent().ok_or(MISSING_FOLDER)?;
        if stream_cache::free_bytes(dir).is_some_and(|n| n < length) {
            return Err(DRIVE_FULL.into());
        }
        let output = NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        let format = match path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "mkv" => "matroska",
            "m4v" | "mp4" | "mov" => "mp4",
            "webm" => "webm",
            "ts" | "m2ts" => "mpegts",
            "avi" => "avi",
            _ => return Err("This file cannot be saved with custom tracks.".into()),
        };
        let mut cmd = catalog::command(crate::playback::tool("ffmpeg.exe")?);
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(input.path())
        .args(["-map", "0:V:0"]);
        for index in audio.iter().chain(&subtitles) {
            cmd.arg("-map").arg(format!("0:{index}"));
        }
        if format == "matroska" {
            cmd.args(["-map", "0:t?"]); // Keep the fonts used by styled subtitles.
        }
        if self.audio != Keep::All {
            cmd.args(["-disposition:a:0", "+default"]);
        }
        if !subtitles.is_empty() && self.subtitles != Keep::All {
            cmd.args(["-disposition:s:0", "+default"]);
        }
        let mut child = Process(
            cmd.args(["-c", "copy", "-f", format, "-y"])
                .arg(output.path())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "Could not start the track writer.")?,
        );
        let started = Instant::now();
        loop {
            if let Some(status) = child.0.try_wait().map_err(|e| e.to_string())? {
                if !status.success() {
                    return Err(
                        "Could not save the selected tracks. Try keeping all tracks.".into(),
                    );
                }
                break;
            }
            if started.elapsed() > Duration::from_secs(900) {
                return Err("Saving the selected tracks timed out.".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        let bytes = output
            .as_file()
            .metadata()
            .map_err(|e| e.to_string())?
            .len();
        if bytes == 0 {
            return Err("The video could not be saved.".into());
        }
        Ok((output, bytes))
    }
}
