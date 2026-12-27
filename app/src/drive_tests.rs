use super::*;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

#[test]
fn drive_requires_an_exact_public_file_and_a_partial_mkv() {
    let link = &edits::catalog(edits::BLEACH)[0].sources[DRIVE];
    assert!(
        drive_url(link)
            .unwrap()
            .starts_with("https://drive.usercontent.google.com/download?id=")
    );
    for invalid in [
        link.replace("https:", "http:"),
        link.replace(".com/", ".com.example.org/"),
        link.replace("/view", "&other=1/view"),
        link.replace("/view", "/more/view"),
        format!("{link}?next=example.org"),
    ] {
        assert!(drive_url(&invalid).is_none());
    }
    let mut data = [0u8; 32].to_vec();
    data[..4].copy_from_slice(b"\x1aE\xdf\xa3");
    for bad in [
        "",
        "200 bytes 0-31/999",
        "206 bytes 0-31/*",
        "206 bytes 1-32/999",
        "206 bytes 0-31/32",
    ] {
        assert!(!drive_partial(&[data.as_slice(), bad.as_bytes()].concat()));
    }
    data.extend_from_slice(b"206 bytes 0-31/190377627");
    assert!(drive_partial(&data));
    data[..4].copy_from_slice(b"<!DO");
    assert!(!drive_partial(&data));
}

#[test]
fn drive_failure_stops_at_the_same_edit_and_respects_manual_choices() {
    let root = tempfile::tempdir().unwrap();
    let (_window, ctx, mut app) = live_player(root.path(), edits::BLEACH);
    let edit = &edits::catalog(edits::BLEACH)[0];
    app.lib.audio = "jpn".into();
    app.edition.pending = Some(edit);
    app.edition.attempts.tried.push(0);
    assert_eq!(app.next_edit_source(edits::BLEACH, edit), Some(DRIVE));
    app.edition.attempts.manual = true;
    assert_eq!(app.next_edit_source(edits::BLEACH, edit), None);
    app.edition.attempts.manual = false;
    app.lib.manual_source = true;
    assert_eq!(app.next_edit_source(edits::BLEACH, edit), None);
    app.lib.manual_source = false;
    app.edition.attempts.tried.push(DRIVE);
    app.dialog = Some(Dialog::Finding);
    app.edit_resolved(
        &ctx,
        DRIVE,
        Err("Google Drive declined the request.".into()),
    );
    assert_eq!(app.next_edit_source(edits::BLEACH, edit), None);
    assert!(app.dialog == Some(Dialog::SourceError));
    assert_eq!(app.edition.pending.unwrap().id, edit.id);
    assert!(app.notice.contains("Google Drive"));
    assert!(app.playing.is_none() && app.torrent.is_none());
}

fn properties(p: &Playing) -> Value {
    player_properties(
        p,
        &[
            "file-size",
            "stream-pos",
            "options/curl-max-request-size",
            "demuxer-cache-state",
            "seekable",
            "current-tracks/audio/lang",
            "current-tracks/sub/lang",
        ],
    )
}

// Only replace the first response, after the app has selected the normal
// Pixeldrain URL. mpv sees a real HTTP error without exhausting any quota.
fn reject_pixel(app: &mut App, ctx: &Context, source: usize) {
    let url = loop {
        if let Msg::EditSource(g, i, result) = app.rx.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            assert_eq!((g, i), (app.generation, source));
            break result.unwrap();
        }
    };
    assert!(url.starts_with("https://pixeldrain.com/api/filesystem/"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let mock = thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            if let Ok((mut socket, _)) = listener.accept() {
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut headers = BufReader::new(&socket);
                loop {
                    let mut line = String::new();
                    assert!(headers.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("Nen did not request the test source");
    });
    app.edit_resolved(ctx, source, Ok(format!("http://{addr}/limited.mp4")));
    mock.join().unwrap();
}

#[test]
#[ignore = "simulates Pixeldrain HTTP 429, then streams real Drive releases"]
fn live_bleach_drive_after_limit() {
    for (key, language, expected, direct) in [("cb-01", "jpn", "ja", 0), ("cb-57", "eng", "en", 1)]
    {
        let root = tempfile::tempdir().unwrap();
        let (_window, ctx, mut app) = live_player(root.path(), edits::BLEACH);
        let edit = edits::catalog(edits::BLEACH)
            .iter()
            .find(|e| e.id == key)
            .unwrap();
        app.lib.audio = language.into();
        let start = Instant::now();
        app.start_edit(&ctx, edit);
        reject_pixel(&mut app, &ctx, direct);
        wait_for(&mut app, &ctx, "Drive playback", |app| {
            app.playing.as_ref().is_some_and(|p| {
                matches!(p.item,Item::Edit(_, row, DRIVE) if row.id == key)
                    && p.video_ready
                    && p.window_ready
                    && p.position > 0.35
                    && edit.matches_duration(p.duration)
            })
        });
        let p = app.playing.as_ref().unwrap();
        let stats = properties(p);
        let size = stats["file-size"].as_u64().unwrap();
        let pos = stats["stream-pos"].as_u64().unwrap();
        let cache = &stats["demuxer-cache-state"];
        println!(
            "{key} 429 -> Drive in {:.2}s. Stream position {pos}/{size} bytes. Buffer {} bytes. Audio {}, subtitles {}.",
            start.elapsed().as_secs_f64(),
            cache["total-bytes"],
            stats["current-tracks/audio/lang"],
            stats["current-tracks/sub/lang"]
        );
        assert_eq!(stats["seekable"], true);
        assert_eq!(stats["options/curl-max-request-size"], 4 * 1024 * 1024);
        assert_eq!(stats["current-tracks/audio/lang"], expected);
        if language == "jpn" {
            assert_eq!(stats["current-tracks/sub/lang"], "en");
        }
        assert!(pos > 0 && pos < size / 4);
        assert_eq!(cache["eof-cached"], false);
        assert!(cache.get("file-cache-bytes").is_none());
        assert_eq!(app.edition.attempts.tried, [direct, DRIVE]);
        let target = p.duration * 0.85;
        p.player
            .control(json!(["set_property", "pause", true]))
            .unwrap();
        wait_for(&mut app, &ctx, "pause", |app| {
            app.playing.as_ref().is_some_and(|p| p.paused)
        });
        app.playing
            .as_ref()
            .unwrap()
            .player
            .control(json!(["seek", target, "absolute+exact"]))
            .unwrap();
        wait_for(&mut app, &ctx, "seek near end", |app| {
            app.playing
                .as_ref()
                .is_some_and(|p| p.paused && !p.buffering && (p.position - target).abs() < 1.)
        });
        let p = app.playing.as_ref().unwrap();
        let later = properties(p);
        println!(
            "{key} paused and sought to {:.2}s. Stream position {} bytes.",
            p.position, later["stream-pos"]
        );
        assert!(later["stream-pos"].as_u64().unwrap() > size / 2);
        p.player
            .control(json!(["set_property", "pause", false]))
            .unwrap();
        wait_for(&mut app, &ctx, "continue after seek", |app| {
            app.playing
                .as_ref()
                .is_some_and(|p| !p.paused && p.position > target + 1.)
        });
        app.stop();
        let entry = &app.lib.entries[&edits::BLEACH];
        assert_eq!(entry.progress, 0);
        assert!(!entry.edits.finished(edit));
    }
}

#[test]
#[ignore = "interrupts the test player during a real Pixeldrain stream, then resumes on Drive"]
fn live_bleach_drive_resume() {
    let root = tempfile::tempdir().unwrap();
    let (_window, ctx, mut app) = live_player(root.path(), edits::BLEACH);
    let edit = &edits::catalog(edits::BLEACH)[1];
    app.lib.player.resume_seconds = 10;
    let entry = app.lib.entry(app.selected.as_deref().unwrap());
    entry.edit_progress(1);
    entry.record_edit(edit, 120., edit.seconds as f64, false);
    app.start_edit(&ctx, edit);
    wait_for(&mut app, &ctx, "Pixeldrain", |app| {
        app.playing.as_ref().is_some_and(|p| {
            matches!(p.item, Item::Edit(_, _, 0))
                && p.window_ready
                && p.video_ready
                && p.position > 111.
        })
    });
    // Stop only the isolated test player's child. Normal recovery must
    // continue from the interrupted frame without a second smart rewind.
    app.playing
        .as_mut()
        .unwrap()
        .player
        .process
        .0
        .kill()
        .unwrap();
    wait_for(&mut app, &ctx, "recovery to Drive", |app| {
        app.playing.as_ref().is_some_and(|p| {
            matches!(p.item,Item::Edit(_, row, DRIVE) if row.id == edit.id)
                && p.window_ready
                && p.video_ready
                && !p.buffering
                && !p.paused
                && p.position > 0.
                && edit.matches_duration(p.duration)
        })
    });
    let entry = &app.lib.entries[&edits::BLEACH];
    let saved = entry.edits.records[&edit.id].position;
    let resumed = app.playing.as_ref().unwrap().position;
    println!("cb-02 last Pixeldrain position {saved:.2}s, Drive resumed at {resumed:.2}s.");
    assert!((saved - resumed).abs() < 1.);
    assert_eq!(entry.progress, 1);
    assert!(!entry.edits.finished(edit));
    assert_eq!(app.edition.attempts.tried, [0, DRIVE]);
    assert_eq!(app.next_edit_source(edits::BLEACH, edit), None);
    wait_for(&mut app, &ctx, "continued playback", |app| {
        app.playing
            .as_ref()
            .is_some_and(|p| p.position > resumed + 1.)
    });
    app.change_source(&ctx);
    assert_eq!(app.current_edit_source(), Some(DRIVE));
    app.return_to_source();
    let p = app.playing.as_ref().unwrap();
    p.player
        .control(json!(["seek", p.duration - 3., "absolute+exact"]))
        .unwrap();
    wait_for(&mut app, &ctx, "Drive completion", |app| {
        app.playing.is_none() && app.dialog.is_none()
    });
    let entry = &app.lib.entries[&edits::BLEACH];
    assert!(entry.edits.finished(edit));
    assert_eq!(entry.progress, 3);
    accounts::tests::assert_edit_write(entry, 1, Some(3));
}
