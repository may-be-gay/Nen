use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, vec2};
use std::io::Write;

#[path = "download_live.rs"]
mod live;

#[test]
fn edited_sources_have_matching_names_and_no_tv_fallback() {
    for series in [edits::ONE_PIECE, edits::BLEACH] {
        for edit in edits::catalog(series) {
            let mut names = HashSet::new();
            for index in 0..=edition::RELEASE {
                let file = EditFile::new(series, edit, index);
                if index == edition::RELEASE && edit.release.is_none()
                    || index != edition::RELEASE && index >= edit.sources.len()
                {
                    assert!(file.is_none());
                    continue;
                }
                let name = file.unwrap().name();
                assert!(name.starts_with(edits::name(series).unwrap()));
                assert!(is_video(Path::new(&name)));
                assert!(!name.contains(['/', '\\', ':', '?', '*', '<', '>', '"', '|']));
                assert!(names.insert(name));
            }
        }
    }
    let bleach = &edits::catalog(269)[0];
    assert!(EditFile::new(21, bleach, 0).is_none());
    assert!(
        EditFile::new(269, bleach, edition::DRIVE)
            .unwrap()
            .name()
            .ends_with(".mkv")
    );
    assert!(
        EditFile::new(21, &edits::catalog(21)[0], 2)
            .unwrap()
            .name()
            .ends_with(".mp4")
    );
}

#[test]
fn resumed_export_appends_only_remaining_bytes_and_never_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    let original = tmp.path().join("video.mkv");
    let bytes = b"intro\nbody\ncredits";
    fs::write(&original, bytes).unwrap();
    let url = url::Url::from_file_path(&original).unwrap();
    let mut output = NamedTempFile::new_in(tmp.path()).unwrap();
    output.write_all(&bytes[..6]).unwrap();
    let length = bytes.len() as u64;
    let mut process = writer(&output, url.as_str(), length).unwrap();
    assert!(process.0.wait().unwrap().success());
    let saved = tmp.path().join("user choice.mkv");
    publish(output, &saved, length, false).unwrap();
    assert_eq!(fs::read(&saved).unwrap(), bytes);
    let mut collision = NamedTempFile::new_in(tmp.path()).unwrap();
    collision.write_all(b"oops").unwrap();
    assert!(publish(collision, &saved, 4, false).is_err());
    assert_eq!(fs::read(&saved).unwrap(), bytes);
    let incomplete = NamedTempFile::new_in(tmp.path()).unwrap();
    let target = tmp.path().join("truncated.mkv");
    assert!(publish(incomplete, &target, length, false).is_err());
    assert!(!target.exists());
}

pub(super) fn app(root: &Path) -> App {
    let mut app = App::initial(
        root.to_owned(),
        File::create(root.join("test.lock")).unwrap(),
        Library::default(),
        crate::library::Profiles::read(root).unwrap(),
        0,
    );
    app.dialog = Some(Dialog::Settings);
    app.tab = "Storage";
    chrome::fonts(&app.repaint);
    app
}

#[test]
#[ignore = "Run alone. This test changes the process network policy and uses only local data."]
fn network_switch_preserves_the_partial_download_and_paused_jobs() {
    check_local_network_switch(false);
}

#[test]
#[ignore = "Run alone. This test changes the process network policy and uses only local data."]
fn network_switch_suspends_and_resumes_only_the_managed_writer() {
    check_local_network_switch(true);
}

fn check_local_network_switch(smart: bool) {
    use crate::network::{self, Change};
    use std::io::BufRead;
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let ctx = app.repaint.clone();
    let online = Arc::new(AtomicBool::new(true));
    network::use_loopback_adapter(&ctx, online.clone());
    // Only 127.0.0.1 is reserved for IPC. Use IPv6 so curl actually goes
    // through the same relay as a remote download.
    let listener = std::net::TcpListener::bind("[::1]:0").unwrap();
    let url = format!("http://{}/clip.mp4", listener.local_addr().unwrap());
    let file = EditFile::new(269, &edits::catalog(269)[0], 0).unwrap();
    let dest = if smart {
        let a = Anime {
            id: 269,
            title: "Test".into(),
            ..Default::default()
        };
        app.select(a.clone());
        app.enable_smart(&a, true, folder.path(), 1, 1);
        let job = &mut app.downloads.queue[0];
        // Always use this local direct-file fixture, independent of editor mirrors.
        job.edit = Some(file);
        job.destination = job.destination.with_file_name(file.name());
        job.destination.clone()
    } else {
        let dest = folder.path().join("clip.mp4");
        app.enqueue(Transfer::edited(file, dest.clone(), false, None));
        dest
    };
    app.downloads.queue[0].resolved = Some(url.clone());
    let mut paused = Transfer::queued(folder.path().join("paused.mkv"), None, false);
    paused.phase = Phase::Paused;
    app.enqueue(paused);

    let mut bytes = vec![7; 262144];
    bytes[..8].copy_from_slice(b"\0\0\0 ftyp");
    let data = bytes.clone();
    let peer = thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let headers = io::BufReader::new(&stream)
                .lines()
                .map(|l| l.unwrap())
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>();
            let range = headers
                .iter()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("range: bytes=")
                        .and_then(|s| s.trim_end_matches('-').parse::<usize>().ok())
                })
                .unwrap();
            if attempt == 0 {
                assert_eq!(range, 0);
            } else {
                assert!(range > 0);
            }
            let end = if attempt == 0 { 135168 } else { data.len() };
            write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {range}-262143/262144\r\nConnection: close\r\n\r\n", data.len()-range).unwrap();
            stream.write_all(&data[range..end]).unwrap();
            if attempt == 0 {
                // Keep the first request open until Nen suspends it.
                let _ = io::Read::read(&mut stream, &mut [0]);
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(12);
    while !app.transfer.as_ref().is_some_and(|t| t.copied() > 0) {
        assert!(Instant::now() < deadline);
        app.transfer_tick(&ctx);
        thread::sleep(Duration::from_millis(10));
    }
    let change = Change::start(&ctx, None).unwrap();
    assert!(!change.ready());
    assert!(network::access().is_err());
    drop(change);
    assert!(network::access().is_ok());
    online.store(false, Ordering::SeqCst);
    while network::status().is_ok() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    app.transfer_tick(&ctx);
    assert!(network::access().is_err());
    assert!(!network::check_anilist());
    let mut mpv = catalog::command("mpv.exe");
    assert!(network::media(&mut mpv, "https://example.invalid/video".as_ref()).is_err());
    assert!(
        network::media(&mut mpv, "local.mkv".as_ref())
            .unwrap()
            .is_none()
    );
    assert!(app.tray_text().contains("Waiting for network"));
    assert!(app.transfer.is_none() && !dest.exists());
    assert!(app.downloads.queue[0].copied() > 0);
    assert!(matches!(app.downloads.queue[1].phase, Phase::Paused));
    // Reuse the local fixture instead of resolving a real release URL.
    app.downloads.queue[0].resolved = Some(url);
    online.store(true, Ordering::SeqCst);
    while !app.lib.saved_downloads.contains_key(&dest) && !app.has_smart_edit(file.edit) {
        assert!(Instant::now() < deadline, "{}", app.notice);
        app.transfer_tick(&ctx);
        thread::sleep(Duration::from_millis(10));
    }
    peer.join().unwrap();
    assert_eq!(app.has_smart_edit(file.edit), smart);
    assert_eq!(app.lib.saved_downloads.contains_key(&dest), !smart);
    assert_eq!(fs::read(&dest).unwrap(), bytes);
    assert_eq!(app.downloads.queue.len(), 1);
    assert!(matches!(app.downloads.queue[0].phase, Phase::Paused));
    Change::start(&ctx, None).unwrap().apply();
}

#[test]
fn no_automatic_episode_export_for_reported_or_unreleased_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let a = Arc::new(Anime {
        id: 3,
        title: "A / B: The Movie".into(),
        episodes: 3,
        next_airing: u64::MAX,
        next_episode: 3,
        ..Default::default()
    });
    assert!(!app.can_download_episode(&a, 3));
    assert!(app.can_download_episode(&a, 1));
    let ctx = app.repaint.clone();
    let destination = tempfile::tempdir().unwrap();
    let path = destination.path().join(clean_name(&a.title, 1));
    assert_eq!(path.file_name().unwrap(), "A B The Movie - 01");
    assert!(!safe_folder(tmp.path(), tmp.path()));
    app.lib.manual_source = true;
    app.download_episode(&a, 1);
    assert_eq!(app.notice, MANUAL_DOWNLOAD);
    assert!(!app.downloads.busy());
    app.lib.manual_source = false;
    app.lib.report_wrong(a.id, 1, "abc");
    let mut blocked = Transfer::queued(path.clone(), Some((a.clone(), 1)), false);
    blocked.selected = Some(Selected {
        hash: "ABC".into(),
        download_id: None,
        index: 0,
        endpoint: String::new(),
        worker: Weak::new(),
    });
    app.enqueue(blocked);
    app.enqueue(Transfer::queued(path, None, false));
    assert_eq!(app.downloads.queue.len(), 1);
    assert!(!app.can_download_episode(&a, 1));
    app.dialog = Some(Dialog::Finding);
    app.notice = "Opening video".into();
    app.transfer_tick(&ctx);
    assert_eq!(app.notice, "Opening video");
    assert!(matches!(&app.downloads.queue[0].phase, Phase::Failed(e) if e.contains("blocked")));
}

#[test]
fn paused_jobs_are_skipped_and_private_saves_leave_no_history() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.lib.exit_after_downloads = true;
    let ctx = app.repaint.clone();
    let mut paused = Transfer::queued(tmp.path().join("paused.mkv"), None, false);
    let output = NamedTempFile::new_in(tmp.path()).unwrap();
    let temp = output.path().to_owned();
    paused.output = Some(output);
    paused.pause(&ctx);
    app.enqueue(paused);
    let (send, rx) = mpsc::channel();
    let mut job = Transfer::queued(tmp.path().join("published.mkv"), None, false);
    send.send(Ok(None)).unwrap();
    job.phase = Phase::Saving(rx);
    job.expected = 99;
    app.transfer = Some(job);
    app.transfer_tick(&ctx);
    assert_eq!(
        app.lib
            .saved_downloads
            .get(&tmp.path().join("published.mkv")),
        Some(&99)
    );
    app.lib.private = true;
    let private = tmp.path().join("private.mkv");
    let mut job = Transfer::queued(private.clone(), None, false);
    let (send, rx) = mpsc::channel();
    send.send(Ok(None)).unwrap();
    job.phase = Phase::Saving(rx);
    app.transfer = Some(job);
    app.transfer_tick(&ctx);
    assert!(!app.lib.saved_downloads.contains_key(&private));
    assert!(!app.closing.quit_pending);
    app.enqueue(Transfer::queued(
        tmp.path().join("invalid.mkv"),
        None,
        false,
    ));
    app.transfer_tick(&ctx);
    assert!(matches!(app.downloads.queue[0].phase, Phase::Paused));
    assert!(matches!(app.downloads.queue[1].phase, Phase::Failed(_)));
    assert!(app.tray_text().contains("1 paused · 1 failed"));
    assert!(!app.closing.quit_pending);
    assert!(temp.is_file());
    app.downloads.queue.remove(0);
    assert!(!temp.exists());
}

fn frame(app: &mut App, events: Vec<Event>) -> egui::FullOutput {
    let ctx = app.repaint.clone();
    ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 900.))),
            events,
            ..Default::default()
        },
        |ctx| {
            if !app.download_window(ctx) {
                app.show_dialog(ctx, app.dialog.unwrap_or(Dialog::Settings));
            }
        },
    )
}

fn label(app: &mut App, name: &str) -> Pos2 {
    for _ in 0..3 {
        frame(app, vec![]);
    }
    frame(app, vec![])
        .shapes
        .iter()
        .find_map(|s| {
            if let egui::Shape::Text(t) = &s.shape
                && t.galley.text() == name
            {
                Some(t.pos + t.galley.size() * 0.5)
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("Missing storage control {name}"))
}

fn click(app: &mut App, name: &str) -> egui::FullOutput {
    let pos = label(app, name);
    let mut send = |pressed| {
        frame(
            app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ],
        )
    };
    send(true);
    send(false)
}

fn close_blocked(app: &mut App) -> bool {
    let ctx = app.repaint.clone();
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 900.))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let out = ctx.run(input, |ctx| {
        app.download_window(ctx);
    });
    out.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .contains(&egui::ViewportCommand::CancelClose)
}

#[test]
fn closing_with_downloads_requires_a_choice_and_keeps_the_current_dialog() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    assert!(!close_blocked(&mut app));
    let mut job = Transfer::queued(tmp.path().join("queued.mkv"), None, false);
    job.phase = Phase::Paused;
    app.enqueue(job);
    assert!(close_blocked(&mut app));
    label(&mut app, "Minimize to tray");
    click(&mut app, "Keep open");
    assert!(app.dialog == Some(Dialog::Settings));
    assert!(app.unfinished_downloads());
    label(&mut app, "Resume");
    assert!(close_blocked(&mut app));
    let out = click(&mut app, "Cancel downloads and quit");
    assert!(
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Close)
    );
    assert!(!close_blocked(&mut app));
}

#[test]
fn tray_menu_allows_management_and_asks_before_quitting() {
    use crate::tray::Action;
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let ctx = app.repaint.clone();
    app.lib.close_to_tray = true;
    app.enqueue(Transfer::queued(tmp.path().join("test.mkv"), None, true));
    app.restore_from_tray(&ctx, Action::Downloads);
    label(&mut app, "Downloads");
    click(&mut app, "Pause");
    assert!(matches!(app.downloads.queue[0].phase, Phase::Paused));
    click(&mut app, "Close");
    app.restore_from_tray(&ctx, Action::Quit);
    label(&mut app, "Quit with unfinished downloads?");
    click(&mut app, "Keep open");
    assert!(app.unfinished_downloads());
    click(&mut app, "Cancel");
    assert!(!app.unfinished_downloads());
    let out = ctx.run(Default::default(), |ctx| {
        app.restore_from_tray(ctx, Action::Quit)
    });
    assert!(
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Close)
    );
}

#[test]
fn enable_smart_downloads_in_the_dialog_and_turn_them_off_in_storage() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.lib.download_folder = Some(dest.path().into());
    let series = Anime {
        id: 16,
        title: "Test show".into(),
        episodes: 12,
        ..Default::default()
    };
    app.select(series.clone());
    app.open_batch(&app.repaint.clone(), &Arc::new(series));
    // The confirmation button stays disabled while the folder scan is running.
    app.downloads.batch.as_mut().unwrap().wait_for_folder();
    click(&mut app, "Use smart downloads for this series");
    assert!(app.downloads.queue.is_empty());
    click(&mut app, "2 episodes");
    click(&mut app, "3 episodes");
    click(&mut app, "5 GB");
    click(&mut app, "2 GB");
    click(&mut app, "Turn on smart downloads");
    assert!(app.dialog.is_none());
    assert_eq!(app.smart_options(16, false), (Some(3), 2));
    assert_eq!(app.downloads.queue.len(), 3);
    app.open_dialog(Dialog::Settings);
    click(&mut app, "Storage");
    // No source is started by these UI-only tests.
    app.downloads.queue.clear();
    click(&mut app, "Turn off");
    assert_eq!(app.smart_options(16, false).0, None);
}

#[test]
fn storage_close_settings_are_opt_in_and_persist() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    assert!(!app.lib.close_to_tray && !app.lib.exit_after_downloads);
    click(&mut app, "Minimize to the system tray on close");
    click(&mut app, "Quit Nen when all downloads finish");
    assert!(app.dirty);
    app.save();
    let lib = Library::read(&crate::library::Profiles::path(
        tmp.path(),
        app.profiles.active,
    ))
    .unwrap();
    assert!(lib.close_to_tray && lib.exit_after_downloads);
    assert!(!app.closing.quit_pending);
}

#[test]
fn storage_tab_actions_and_clear_confirmation() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let path = tmp.path().join("show.mkv");
    app.enqueue(Transfer::queued(path.clone(), None, false));
    click(&mut app, "Pause");
    assert!(matches!(app.downloads.queue[0].phase, Phase::Paused));
    click(&mut app, "Resume");
    assert!(matches!(app.downloads.queue[0].phase, Phase::Queued));
    click(&mut app, "Cancel");
    assert!(!app.downloads.busy());
    fs::write(&path, b"saved").unwrap();
    app.lib.saved_downloads.insert(path.clone(), 5);
    click(&mut app, "Forget");
    assert!(app.lib.saved_downloads.is_empty());
    assert!(app.dirty && path.exists());
    click(&mut app, "No limit");
    click(&mut app, "5 GB");
    assert_eq!(app.lib.cache_limit_gb, 5);
    click(&mut app, "Clear cache");
    assert_eq!(app.data_action, Some("Clear downloaded cache"));
    click(&mut app, "Cancel");
    assert!(app.data_action.is_none());
    let old = stream_cache::session(tmp.path()).unwrap().keep();
    fs::write(old.join("0.part"), b"partial").unwrap();
    click(&mut app, "Clear cache");
    click(&mut app, "Clear downloaded cache");
    assert!(app.data_action.is_none());
    assert!(matches!(
        app.rx.recv_timeout(Duration::from_secs(3)),
        Ok(Msg::CacheCleared(Ok(())))
    ));
    assert!(!old.exists());
    assert_eq!(fs::read(path).unwrap(), b"saved");
}

#[test]
fn saved_folder_can_be_reset_without_touching_the_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let dir = dest.path().join("My shows 日本語");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("Saved.mkv"), b"existing").unwrap();
    let profile = crate::library::Profiles::path(tmp.path(), app.profiles.active);
    assert!(app.default_download_folder().is_none());
    app.lib.download_folder = Some(dir.clone());
    app.dirty = true;
    app.save();
    app.lib = Library::read(&profile).unwrap();
    assert_eq!(app.default_download_folder(), Some(dir.clone()));
    click(&mut app, "Ask every time");
    assert!(app.dirty && app.default_download_folder().is_none());
    app.save();
    assert!(Library::read(&profile).unwrap().download_folder.is_none());
    assert_eq!(fs::read(dir.join("Saved.mkv")).unwrap(), b"existing");
}

#[test]
fn storage_queue_bulk_controls_preserve_completed_files_and_handle_multiple_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let existing = dest.path().join("Saved.mkv");
    fs::write(&existing, b"completed").unwrap();
    app.lib.saved_downloads.insert(existing.clone(), 9);
    app.queue_downloads(
        (1..=13).map(|n| Transfer::queued(dest.path().join(format!("Show {n}")), None, false)),
    );
    app.transfer = app.downloads.queue.pop_front();
    app.downloads.queue[1].phase = Phase::Failed("Retry this file".into());
    click(&mut app, "Pause all");
    assert!(app.transfer.is_none());
    assert_eq!(app.downloads.queue.len(), 13);
    assert_eq!(
        app.downloads
            .queue
            .iter()
            .filter(|j| matches!(j.phase, Phase::Paused))
            .count(),
        12
    );
    click(&mut app, "Retry failed");
    assert_eq!(
        app.downloads
            .queue
            .iter()
            .filter(|j| matches!(j.phase, Phase::Queued))
            .count(),
        1
    );
    click(&mut app, "Resume all");
    assert!(
        app.downloads
            .queue
            .iter()
            .all(|j| matches!(j.phase, Phase::Queued))
    );
    label(&mut app, "1–6 of 13");
    click(&mut app, "Cancel all");
    click(&mut app, "Keep downloads");
    assert_eq!(app.downloads.queue.len(), 13);
    click(&mut app, "Cancel all");
    click(&mut app, "Cancel downloads");
    assert!(!app.unfinished_downloads());
    assert!(!app.closing.quit_pending);
    assert_eq!(app.lib.saved_downloads.len(), 1);
    assert_eq!(fs::read(existing).unwrap(), b"completed");
}
