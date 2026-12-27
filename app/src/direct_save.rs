//! Explicit downloads of the editor's direct video files.
use super::{Context, Process, Reply, Result, catalog, reply, request};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const DRIVE_RANGE: u64 = 4 * 1024 * 1024;
const CHANGED: &str = "The video changed. Cancel this download and start again.";
const BAD_RANGE: &str = "The source did not send the requested video range.";
const BAD_VIDEO: &str = "The source did not send the selected video.";
const INTERRUPTED: &str = "Download interrupted. Retry to continue.";

pub(super) struct Direct {
    state: Arc<State>,
    done: Reply<()>,
}

struct Writer {
    child: Option<Process>,
    file: File,
}

struct State {
    expected: AtomicU64,
    writer: Mutex<Option<Writer>>,
}

impl Direct {
    pub(super) fn start(
        ctx: &Context,
        url: String,
        output: File,
        expected: u64,
        ext: &str,
        limit: u64,
    ) -> Result<Self> {
        let mkv = match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "mkv" => true,
            "mp4" => false,
            _ => return Err(BAD_VIDEO.into()),
        };
        let state = Arc::new(State::new(output, expected));
        let worker = state.clone();
        let done = request(ctx, move || {
            let drive = url.starts_with("https://drive.usercontent.google.com/");
            let result = worker.download(&url, mkv, drive, limit);
            worker.stop();
            result.map_err(|e| match e.kind() {
                io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => INTERRUPTED.into(),
                _ => e.to_string(),
            })
        });
        Ok(Self { state, done })
    }

    pub(super) fn expected(&self) -> u64 {
        self.state.expected.load(Ordering::Relaxed)
    }

    pub(super) fn poll(&mut self) -> Result<bool> {
        Ok(reply(&self.done)?.is_some())
    }
}

impl Drop for Direct {
    fn drop(&mut self) {
        self.state.stop();
    }
}

impl State {
    fn new(file: File, expected: u64) -> Self {
        Self {
            expected: AtomicU64::new(expected),
            writer: Mutex::new(Some(Writer { file, child: None })),
        }
    }

    // Never hold this lock during network reads. Taking the writer kills curl
    // and closes the file before Pause returns, even during a network stall.
    fn stop(&self) {
        let writer = self.writer.lock().unwrap().take();
        drop(writer);
    }

    fn with_writer<T>(&self, f: impl FnOnce(&mut Writer) -> io::Result<T>) -> io::Result<T> {
        let mut writer = self.writer.lock().unwrap();
        f(writer
            .as_mut()
            .ok_or_else(|| io::Error::other("Download canceled."))?)
    }

    fn download(&self, url: &str, mkv: bool, drive: bool, limit: u64) -> io::Result<()> {
        let mut total = self.expected.load(Ordering::Relaxed);
        // Resume with a small overlap. Never append data from another video
        // when a link has changed or a provider ignores the requested offset.
        let (mut offset, mut overlap) = self.with_writer(|w| {
            let size = w.file.seek(SeekFrom::End(0))?;
            if size > 0 && size >= total {
                return Err(io::Error::other(CHANGED));
            }
            let offset = size.saturating_sub(4096);
            let mut tail = vec![0; (size - offset) as usize];
            w.file.seek(SeekFrom::Start(offset))?;
            w.file.read_exact(&mut tail)?;
            Ok((offset, tail))
        })?;
        let mut revision = None;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let range = if drive {
                format!("{offset}-{}", offset.saturating_add(DRIVE_RANGE - 1))
            } else {
                format!("{offset}-")
            };
            let mut child = catalog::command("curl.exe");
            let _access = crate::network::curl(&mut child, url).map_err(io::Error::other)?;
            child.args([
                "--silent",
                "--globoff",
                "--proto",
                if cfg!(test) { "=http,https" } else { "=https" },
                "--include",
                "--suppress-connect-headers",
                "--connect-timeout",
                "8",
                "--speed-time",
                "60",
                "--speed-limit",
                "1",
                "--range",
                &range,
            ]);
            child.arg("--").arg(url).stdout(Stdio::piped());
            let mut stream = self.with_writer(|w| {
                let mut process = Process(child.spawn()?);
                let stream = process.0.stdout.take().unwrap();
                w.child = Some(process);
                Ok(BufReader::new(stream))
            })?;
            let header = response(&mut stream)?;
            if header.total > limit {
                return Err(io::Error::other(super::smart::LIMIT));
            }
            if total > 0 && header.total != total
                || revision
                    .as_ref()
                    .is_some_and(|r| Some(r) != header.revision.as_ref())
            {
                return Err(io::Error::other(CHANGED));
            }
            revision = header.revision;
            total = header.total;
            let end = if drive {
                total.min(offset.saturating_add(DRIVE_RANGE))
            } else {
                total
            };
            if header.start != offset || header.end != end || total < 8 {
                return Err(io::Error::other(BAD_RANGE));
            }
            self.expected.store(total, Ordering::Relaxed);
            if !overlap.is_empty() {
                stream.read_exact(&mut buf[..overlap.len()])?;
                if buf[..overlap.len()] != overlap {
                    return Err(io::Error::other(CHANGED));
                }
                offset += overlap.len() as u64;
                overlap.clear();
            }
            while offset < end {
                let n = (end - offset).min(buf.len() as u64) as usize;
                stream.read_exact(&mut buf[..n])?;
                if offset == 0 && !video_header(&buf, mkv) {
                    return Err(io::Error::other(BAD_VIDEO));
                }
                // Hold back the last block until curl confirms a clean end.
                if offset + n as u64 == end {
                    if stream.read(&mut [0])? != 0 {
                        return Err(io::Error::other(BAD_RANGE));
                    }
                    let mut child = self.with_writer(|w| Ok(w.child.take().unwrap()))?;
                    if !child.0.wait()?.success() {
                        return Err(io::Error::other(INTERRUPTED));
                    }
                }
                self.with_writer(|w| w.file.write_all(&buf[..n]))?;
                offset += n as u64;
            }
            if offset == total {
                return Ok(());
            }
        }
    }
}

fn video_header(buf: &[u8], mkv: bool) -> bool {
    if mkv {
        buf.starts_with(b"\x1aE\xdf\xa3")
    } else {
        &buf[4..8] == b"ftyp"
    }
}

struct Response {
    start: u64,
    end: u64, // exclusive
    total: u64,
    revision: Option<String>,
}

fn response(reader: &mut impl BufRead) -> io::Result<Response> {
    let mut headers = Vec::new();
    let mut limited = reader.take(64 * 1024);
    while !headers.ends_with(b"\r\n\r\n") {
        if limited.read_until(b'\n', &mut headers)? == 0 {
            return Err(io::Error::other("Could not reach the video source."));
        }
    }
    let text = String::from_utf8_lossy(&headers);
    match text
        .lines()
        .next()
        .and_then(|s| s.split_whitespace().nth(1))
    {
        Some("206") => {}
        Some("429" | "403") => {
            return Err(io::Error::other("Source limit reached or access denied."));
        }
        _ => return Err(io::Error::other(BAD_RANGE)),
    }
    let get = |key: &str| {
        text.lines()
            .filter_map(|s| s.split_once(':'))
            .find_map(|(name, value)| name.eq_ignore_ascii_case(key).then(|| value.trim()))
    };
    if get("Content-Encoding").is_some_and(|encoding| !encoding.eq_ignore_ascii_case("identity"))
        || get("Content-Type").is_some_and(|t| {
            let mime = t.split(';').next().unwrap_or_default().trim();
            !mime.starts_with("video/") && mime != "application/octet-stream"
        })
    {
        return Err(io::Error::other(BAD_VIDEO));
    }
    let invalid = || io::Error::other(BAD_RANGE);
    let (span, size) = get("Content-Range")
        .and_then(|s| s.strip_prefix("bytes "))
        .and_then(|s| s.split_once('/'))
        .ok_or_else(invalid)?;
    let (first, last) = span.split_once('-').ok_or_else(invalid)?;
    let number = |s: &str| s.parse::<u64>().map_err(|_| invalid());
    let start = number(first)?;
    let end = number(last)?.checked_add(1).ok_or_else(invalid)?;
    let total = number(size)?;
    if start >= end
        || end > total
        || number(get("Content-Length").ok_or_else(invalid)?)? != end - start
    {
        return Err(invalid());
    }
    let revision = get("ETag")
        .or_else(|| get("Last-Modified"))
        .map(str::to_owned);
    Ok(Response {
        start,
        end,
        total,
        revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::{Duration, Instant};
    use tempfile::NamedTempFile;

    fn server(f: impl FnOnce(TcpListener) + Send + 'static) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/video", listener.local_addr().unwrap());
        (url, thread::spawn(move || f(listener)))
    }

    fn connect(listener: &TcpListener, range: &str) -> TcpStream {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let headers = BufReader::new(&socket)
            .lines()
            .map(|line| line.unwrap().to_ascii_lowercase())
            .take_while(|s| !s.is_empty())
            .collect::<Vec<_>>();
        assert!(headers.contains(&format!("range: bytes={range}")));
        socket
    }

    fn send(socket: &mut TcpStream, offset: usize, total: usize, length: usize, data: &[u8]) {
        let end = offset + length - 1;
        write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: {length}\r\nContent-Range: bytes {offset}-{end}/{total}\r\nConnection: close\r\n\r\n").unwrap();
        socket.write_all(data).unwrap();
    }

    fn wait(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn smart_limit_rejects_oversized_direct_sources_before_any_write() {
        let (url, worker) = server(|listener| {
            let mut socket = connect(&listener, "0-");
            send(&mut socket, 0, 12, 12, b"1234ftypABCD");
        });
        let out = NamedTempFile::new().unwrap();
        let state = State::new(out.reopen().unwrap(), 0);
        let err = state.download(&url, false, false, 11).unwrap_err();
        state.stop();
        worker.join().unwrap();
        assert_eq!(err.to_string(), super::super::smart::LIMIT);
        assert_eq!(out.as_file().metadata().unwrap().len(), 0);
    }

    #[test]
    fn bounded_drive_requests_include_the_last_short_range() {
        let mut video = vec![1; DRIVE_RANGE as usize];
        video[..4].copy_from_slice(b"\x1aE\xdf\xa3");
        let total = video.len() + 17;
        let (url, handle) = server(move |listener| {
            send(
                &mut connect(&listener, "0-4194303"),
                0,
                total,
                video.len(),
                &video,
            );
            send(
                &mut connect(&listener, "4194304-8388607"),
                video.len(),
                total,
                17,
                &[2; 17],
            );
        });
        let out = NamedTempFile::new().unwrap();
        let state = State::new(out.reopen().unwrap(), 0);
        state.download(&url, true, true, u64::MAX).unwrap();
        state.stop();
        handle.join().unwrap();
        let bytes = std::fs::read(out.path()).unwrap();
        assert_eq!(bytes.len(), total);
        assert_eq!(&bytes[total - 17..], &[2; 17]);
    }

    #[test]
    fn pause_stops_a_stalled_writer_and_resume_checks_the_existing_bytes() {
        const BLOCK: usize = 65536;
        const TOTAL: usize = 3 * BLOCK;
        let mut video = vec![2; TOTAL];
        video[..8].copy_from_slice(b"\0\0\0 ftyp");
        let data = video.clone();
        let (url, server) = server(move |listener| {
            let mut socket = connect(&listener, "0-");
            send(&mut socket, 0, TOTAL, TOTAL, &data[..BLOCK + 4096]);
            // Hold this socket open so the first worker is still blocked in read.
            let mut changed = data[BLOCK - 4096..].to_vec();
            changed[3] ^= 1;
            send(
                &mut connect(&listener, "61440-"),
                BLOCK - 4096,
                TOTAL,
                changed.len(),
                &changed,
            );
            send(
                &mut connect(&listener, "61440-"),
                BLOCK - 4096,
                TOTAL,
                changed.len(),
                &data[BLOCK - 4096..],
            );
        });
        let ctx = Context::default();
        let out = NamedTempFile::new().unwrap();
        let run = |size| {
            Direct::start(
                &ctx,
                url.clone(),
                out.reopen().unwrap(),
                size,
                "mp4",
                u64::MAX,
            )
            .unwrap()
        };
        let first = run(0);
        let size = || out.as_file().metadata().unwrap().len();
        wait(|| size() == BLOCK as u64);
        assert_eq!(first.expected(), TOTAL as u64);
        let now = Instant::now();
        drop(first);
        assert!(now.elapsed() < Duration::from_secs(2));
        let mut changed = run(TOTAL as u64);
        wait(|| match changed.poll() {
            Ok(false) => false,
            Err(e) if e == CHANGED => true,
            other => panic!("Expected a changed video error: {other:?}"),
        });
        assert_eq!(size(), BLOCK as u64);
        let mut resumed = run(TOTAL as u64);
        wait(|| resumed.poll().unwrap());
        server.join().unwrap();
        assert_eq!(std::fs::read(out.path()).unwrap(), video);
    }

    #[test]
    fn reject_limits_wrong_formats_bad_ranges_and_incomplete_responses() {
        for response in [
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n<!DOCTYPE",
            "HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 206 Partial\r\nContent-Length: 9\r\nContent-Range: bytes 0-8/9\r\n\r\n<!DOCTYPE",
            "HTTP/1.1 206 Partial\r\nContent-Length: 9\r\nContent-Range: bytes 1-9/10\r\n\r\n\0\0\0 ftypa",
            "HTTP/1.1 206 Partial\r\nContent-Length: 9\r\nContent-Range: bytes 0-9/10\r\n\r\n\0\0\0 ftypa",
            "HTTP/1.1 206 Partial\r\nContent-Length: 10\r\nContent-Range: bytes 0-9/10\r\n\r\n\0\0\0 ftypa",
        ] {
            let (url, handle) = server(move |listener| {
                connect(&listener, "0-")
                    .write_all(response.as_bytes())
                    .unwrap();
            });
            let out = NamedTempFile::new().unwrap();
            let state = State::new(out.reopen().unwrap(), 0);
            assert!(state.download(&url, false, false, u64::MAX).is_err());
            state.stop();
            handle.join().unwrap();
            assert_eq!(out.as_file().metadata().unwrap().len(), 0);
        }
    }
}
