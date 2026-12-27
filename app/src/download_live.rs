use super::*;

// Exercise winit's real WM_CLOSE path and hidden-window updates. No folder
// picker, live account, or input to other applications is needed.
#[test]
#[ignore = "temporarily adds a Nen test icon to the Windows tray"]
fn hidden_queue_and_auto_exit() {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    struct Native {
        app: App,
        step: u8,
        release: mpsc::Sender<()>,
        start: Instant,
    }
    impl eframe::App for Native {
        fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
            self.app.update(ctx, frame);
            let hwnd = self.app.parent as _;
            let visible = unsafe { IsWindowVisible(hwnd) != 0 };
            let ready = self.app.transfer.as_ref().is_some_and(|t| t.copied() > 0);
            match self.step {
                0 if visible && ready => {
                    unsafe {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    self.step = 1;
                }
                1 if !visible && self.app.tray_text().contains("50%") => {
                    println!("Hidden with {}", self.app.tray_text());
                    unsafe {
                        PostMessageW(hwnd, WM_APP + 0x4e4, 0, (1 << 16) | 1024);
                    }
                    self.step = 2;
                }
                2 if visible => {
                    println!("Restored via the notification icon");
                    unsafe {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    self.step = 3;
                }
                3 if !visible => {
                    assert!(crate::tray::restore_hidden(&self.app.root));
                    self.step = 4;
                }
                4 if visible => {
                    println!("Restored via the launch signal");
                    unsafe {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    self.step = 5;
                }
                5 if !visible => {
                    self.release.send(()).unwrap();
                    self.step = 6;
                }
                6 if !visible && self.app.lib.saved_downloads.len() == 2 => {
                    println!("Both downloads finished while hidden");
                    self.step = 7;
                }
                _ => {}
            }
            if self.start.elapsed().as_secs() >= 15 {
                eprintln!(
                    "Native test timed out on step {}. Visible {visible}. {}",
                    self.step,
                    self.app.tray_text()
                );
                self.step = 99;
                self.app.exit_nen(ctx);
            }
        }
        fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
            self.app.on_exit(gl);
            fs::write(self.app.root.join("step"), [self.step]).unwrap();
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.dialog = None;
    app.lib.close_to_tray = true;
    app.lib.exit_after_downloads = true;
    let (tx, rx) = mpsc::channel();
    let mut peers = vec![];
    let mut wait = Some(rx);
    let mut bytes = vec![42_u8; 262144];
    bytes[..8].copy_from_slice(b"\0\0\0 ftyp");
    for i in 0..2 {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/test.mp4", server.local_addr().unwrap());
        let mut job = Transfer::edited(
            EditFile::new(269, &edits::catalog(269)[i], 0).unwrap(),
            dest.path().join(format!("{i}.mp4")),
            false,
            None,
        );
        job.resolved = Some(url);
        app.enqueue(job);
        let wait = wait.take();
        let bytes = bytes.clone();
        peers.push(thread::spawn(move || {
            use std::io::BufRead;
            let (mut socket, _) = server.accept().unwrap();
            for line in io::BufReader::new(&socket).lines() {
                if line.unwrap().is_empty() { break; }
            }
            write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Length: 262144\r\nContent-Range: bytes 0-262143/262144\r\nConnection: close\r\n\r\n").unwrap();
            // Allow for curl buffering the last partial pipe block with the headers.
            socket.write_all(&bytes[..135168]).unwrap();
            if let Some(rx) = wait { rx.recv_timeout(Duration::from_secs(16)).unwrap(); }
            socket.write_all(&bytes[135168..]).unwrap();
        }));
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_position([-7000., -7000.])
            .with_inner_size([780., 540.])
            .with_active(false)
            .with_taskbar(false),
        event_loop_builder: Some(Box::new(|b| {
            b.with_any_thread(true);
        })),
        ..Default::default()
    };
    crate::run_window(
        "Nen download test",
        opts,
        Box::new(move |cc| {
            let RawWindowHandle::Win32(h) = cc.window_handle()?.as_raw() else {
                unreachable!()
            };
            app.parent = h.hwnd.get();
            app.repaint = cc.egui_ctx.clone();
            chrome::fonts(&app.repaint);
            // A deadline also wakes a hidden window if it does not process progress.
            let ctx = app.repaint.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(16));
                ctx.request_repaint();
            });
            Ok(Box::new(Native {
                app,
                step: 0,
                release: tx,
                start: Instant::now(),
            }))
        }),
    )
    .unwrap();
    assert_eq!(fs::read(tmp.path().join("step")).unwrap(), [7]);
    for (i, peer) in peers.into_iter().enumerate() {
        peer.join().unwrap();
        assert_eq!(
            fs::read(dest.path().join(format!("{i}.mp4"))).unwrap(),
            bytes
        );
    }
}

#[test]
#[ignore = "starts and cancels real edit downloads in a temporary folder"]
fn edited_download_sources() {
    for source in 0..=2 {
        download_sample(edits::BLEACH, source);
    }
}

#[test]
#[ignore = "downloads a sample of the reviewed One Pace torrent"]
fn edited_download_torrent() {
    download_sample(edits::ONE_PIECE, edition::RELEASE);
}

#[test]
#[ignore = "starts and cancels both One Pace originals in a temporary folder"]
fn edited_download_one_pace() {
    download_sample(edits::ONE_PIECE, 0);
    download_sample(edits::ONE_PIECE, 1);
}

#[test]
#[ignore = "tests the live One Pace dub when available"]
fn edited_download_dub() {
    download_sample(edits::ONE_PIECE, 2);
}

fn download_sample(id: u64, index: usize) {
    let tmp = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let ctx = app.repaint.clone();
    let row = &edits::catalog(id)[0];
    let source = EditFile::new(id, row, index).unwrap();
    let name = source.name();
    let path = out.path().join(&name);
    app.enqueue(Transfer::edited(source, path.clone(), false, None));
    let mut resumed = false;
    let start = Instant::now();
    loop {
        app.transfer_tick(&ctx);
        if let Some(Transfer {
            phase: Phase::Failed(err),
            ..
        }) = app.downloads.queue.front()
        {
            panic!("{name}: {err}");
        }
        assert!(start.elapsed().as_secs() < 75, "{name} timed out");
        let t = app.transfer.as_ref().unwrap();
        if t.copied() >= if resumed { 6 * 1024 * 1024 } else { 262144 } && t.expected > 0 {
            println!(
                "{name}: {} of {} bytes. {}",
                t.copied(),
                t.expected,
                app.tray_text()
            );
            if id == edits::BLEACH && index == edition::DRIVE && !resumed {
                let mut job = app.transfer.take().unwrap();
                job.pause(&ctx);
                let saved = job.copied();
                thread::sleep(Duration::from_millis(120));
                assert_eq!(job.copied(), saved);
                job.phase = Phase::Queued;
                app.downloads.queue.push_back(job);
                resumed = true;
                continue;
            }
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    app.transfer = None;
    assert!(!path.exists() && out.path().read_dir().unwrap().next().is_none());
    assert!(app.lib.saved_downloads.is_empty() && app.lib.entries.is_empty());
}
