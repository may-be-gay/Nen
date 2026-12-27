use super::*;
use crate::library::{Entry, Profiles};
use serde_json::json;
use std::ptr::null_mut;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[path = "drive_tests.rs"]
mod drive;

pub(in crate::app) struct HiddenWindow(windows_sys::Win32::Foundation::HWND);
impl Drop for HiddenWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

pub(in crate::app) fn wait_for(
    app: &mut App,
    ctx: &Context,
    step: &str,
    predicate: impl Fn(&App) -> bool,
) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        unsafe {
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        app.tick(ctx);
        if predicate(app) {
            return;
        }
        if app.dialog == Some(Dialog::SourceError) {
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    panic!(
        "{step}: {}. State {:?}",
        app.notice,
        app.playing.as_ref().map(|p| (
            p.position,
            p.duration,
            p.video_ready,
            p.window_ready,
            p.paused,
            p.buffering
        ))
    );
}

// Uses Nen's actual mpv child window and event loop. No visible window, real
// account, room, tracker write or retained stream. Run after packaging.
fn stream(id: u64, key: &str, baseline: u32, expected: u32) {
    stream_sequence(id, baseline, &[(key, expected)]);
}

pub(in crate::app) fn live_player(root: &std::path::Path, id: u64) -> (HiddenWindow, Context, App) {
    let parent = HiddenWindow(unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            windows_sys::core::w!("STATIC"),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            960,
            540,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null(),
        )
    });
    assert!(!parent.0.is_null());
    let ctx = Context::default();
    let mut app = App::initial(
        root.into(),
        File::create(root.join("test.lock")).unwrap(),
        Library::default(),
        Profiles::read(root).unwrap(),
        parent.0 as isize,
    );
    app.repaint = ctx.clone();
    app.lib.auto_next = false;
    app.lib.volume = 0;
    let a = Anime {
        id,
        episodes: if id == 21 { 1180 } else { 366 },
        format: "TV".into(),
        ..Default::default()
    };
    app.select(a);
    (parent, ctx, app)
}
// Read properties from the exact mpv process that is playing in Nen.
pub(in crate::app) fn player_properties(
    p: &Playing,
    names: &'static [&'static str],
) -> serde_json::Value {
    use std::io::{BufRead, BufReader, Write};
    let pipe = p.player.test_pipe.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut io = BufReader::new(
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(pipe)
                .unwrap(),
        );
        let mut result = json!({});
        for &name in names {
            let cmd = json!({"command":["get_property",name],"request_id":123});
            writeln!(io.get_mut(), "{cmd}").unwrap();
            loop {
                let mut line = String::new();
                assert!(io.read_line(&mut line).unwrap() > 0);
                let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
                if reply["request_id"] == 123 {
                    result[name] = reply["data"].clone();
                    break;
                }
            }
        }
        tx.send(result).unwrap();
    });
    rx.recv_timeout(Duration::from_secs(6)).unwrap()
}

fn stream_sequence(id: u64, baseline: u32, edits: &[(&str, u32)]) {
    stream_audio(id, baseline, edits, "jpn");
}
fn stream_audio(id: u64, mut baseline: u32, edits: &[(&str, u32)], language: &str) {
    let root = tempfile::tempdir().unwrap();
    let (_parent, ctx, mut app) = live_player(root.path(), id);
    app.lib.audio = language.into();
    app.lib.auto_next = baseline == 0;
    app.lib
        .entry(app.selected.as_deref().unwrap())
        .edit_progress(baseline);
    for &(key, expected) in edits {
        let edit = edits::catalog(id).iter().find(|row| row.id == key).unwrap();
        app.start_edit(&ctx, edit);
        wait_for(&mut app, &ctx, "playing", |app| {
            app.playing.as_ref().is_some_and(|p| {
                p.video_ready && p.window_ready && p.position > 0.3 && p.duration > 0.
            })
        });
        let p = app.playing.as_ref().unwrap();
        assert!(matches!(p.item,Item::Edit(_,row,_) if row.id==key));
        if edit.release.is_some() {
            assert_eq!(
                app.edition.attempts.tried,
                [RELEASE],
                "{key} used a fallback"
            );
            assert!(p.edit_stream.is_some());
        } else {
            assert_eq!(id, edits::BLEACH);
            assert_eq!(app.edition.attempts.tried, [usize::from(language == "eng")]);
            assert!(p.edit_stream.is_none());
        }
        assert!(app.torrent.is_none());
        let duration = p.duration;
        let cache = p.edit_stream.as_ref().map(|t| t.cache_path().to_owned());
        if let Some(t) = &p.edit_stream {
            assert_eq!(t.hash, edit.release.as_ref().unwrap().0);
            println!("Verified {} release {}", edits::name(id).unwrap(), t.hash);
        }
        assert!(edit.matches_duration(duration));
        println!(
            "{key} ready: {:.2}s / {:.2}s, sources tried {}",
            p.position,
            duration,
            app.edition.attempts.tried.len()
        );
        p.player
            .control(json!(["set_property", "pause", true]))
            .unwrap();
        wait_for(&mut app, &ctx, "paused", |app| {
            app.playing.as_ref().is_some_and(|p| p.paused)
        });
        app.record();
        assert_eq!(app.lib.entries[&id].progress, baseline);
        accounts::tests::assert_edit_write(&app.lib.entries[&id], baseline, None);
        app.change_source(&ctx);
        assert!(
            app.edition.pending.is_some() && app.source_switch.is_some() && app.playing.is_none()
        );
        app.return_to_source();
        assert!(app.playing.as_ref().unwrap().paused);
        if edit.release.is_some() {
            assert_eq!(app.edition.attempts.tried, [RELEASE]);
        }
        let p = app.playing.as_ref().unwrap();
        p.player
            .control(json!(["seek", duration - 3., "absolute+exact"]))
            .unwrap();
        wait_for(&mut app, &ctx, "seek", |app| {
            app.playing
                .as_ref()
                .is_some_and(|p| p.position > duration - 5.)
        });
        app.record();
        assert_eq!(app.lib.entries[&id].progress, baseline);
        let p = app.playing.as_ref().unwrap();
        println!("{key} paused and sought to {:.2}s", p.position);
        p.player
            .control(json!(["set_property", "pause", false]))
            .unwrap();
        if app.lib.auto_next {
            let next = edit.next(id).unwrap();
            wait_for(&mut app, &ctx, "automatic next edit", |app| {
                app.playing.as_ref().is_some_and(|p| {
                    matches!(p.item,Item::Edit(_,row,_) if row.id==next.id)
                        && p.video_ready
                        && p.window_ready
                        && p.position > 0.3
                })
            });
            println!("Auto next started {}", next.id);
            app.stop();
        } else {
            wait_for(&mut app, &ctx, "ended", |app| {
                app.playing.is_none() && app.dialog.is_none()
            });
        }
        app.save();
        if let Some(path) = cache {
            assert!(!path.exists(), "The temporary stream was not removed");
        }
        let saved = Library::read(&Profiles::path(root.path(), 0)).unwrap();
        let entry = &saved.entries[&id];
        assert!(entry.edits.finished(edit));
        assert!(entry.positions.is_empty() && entry.sources.is_empty());
        assert_eq!(entry.progress, expected);
        accounts::tests::assert_edit_write(
            entry,
            baseline,
            (expected > baseline).then_some(expected),
        );
        accounts::tests::assert_edit_write(entry, expected, None);
        println!(
            "Saved TV progress for {id}: {baseline} -> {}",
            entry.progress
        );
        baseline = expected;
    }
}
#[test]
#[ignore = "uses live release metadata to check the One Pace mirror retry"]
fn live_one_pace_mirror_retry() {
    let root = tempfile::tempdir().unwrap();
    let edit = &edits::catalog(21)[0];
    let (hash, mirror) = edit.release.as_ref().unwrap();
    let other = &edits::arc_rows(21, Some("Orange Town"))[0];
    let other_mirror = other.release.as_ref().unwrap().1;
    assert!(other_mirror.is_some() && other_mirror != *mirror);
    // The wrong pack cannot pass the hash check. Only the project's
    // metadata for the correct release can produce this file list.
    let torrent = Torrent::edited(root.path(), edits::ONE_PIECE, hash, other_mirror).unwrap();
    let files = torrent.files_request()().unwrap();
    assert!(release_file(edit, &files).is_ok());
    assert!(release_file(other, &files).is_err());
}

#[test]
#[ignore = "checks torrent startup failure and manual selection with a full stream budget"]
fn live_one_pace_startup_fallback() {
    let root = tempfile::tempdir().unwrap();
    let (_parent, ctx, mut app) = live_player(root.path(), edits::ONE_PIECE);
    let edit = &edits::catalog(edits::ONE_PIECE)[0];
    // Reserve the allowance without writing anything to disk.
    let mut full = crate::stream_cache::Reservation::default();
    full.reserve(1_000_000_000, 1).unwrap();
    app.lib.cache_limit_gb = 1;
    app.start_edit(&ctx, edit);
    let cache = app.edition.stream.as_ref().unwrap().cache_path().to_owned();
    wait_for(&mut app, &ctx, "automatic direct stream", |app| {
        app.playing.as_ref().is_some_and(|p| {
            matches!(p.item,Item::Edit(_,row,0 | 1) if row.id == edit.id)
                && p.window_ready
                && p.video_ready
                && p.position > 1.
                && edit.matches_duration(p.duration)
        })
    });
    assert!(!cache.exists());
    assert!(app.edition.attempts.tried.starts_with(&[RELEASE, 0]));
    assert!(app.edition.stream.is_none());
    app.change_source(&ctx);
    app.try_edit_source(&ctx, Some(RELEASE));
    wait_for(&mut app, &ctx, "manual failure", |app| {
        app.dialog == Some(Dialog::SourceError)
    });
    assert_eq!(app.edition.attempts.tried, [RELEASE]);
    assert!(app.notice.contains("Stream limit reached"));
    app.return_to_source();
    assert!(app.playing.as_ref().unwrap().edit_stream.is_none());
    assert!(!app.edition.attempts.manual);
    assert!(app.edition.attempts.tried.starts_with(&[RELEASE, 0]));
    app.stop();
}

#[test]
#[ignore = "interrupts a real One Pace torrent and resumes on Pixeldrain"]
fn live_one_pace_fallback() {
    let root = tempfile::tempdir().unwrap();
    let (_parent, ctx, mut app) = live_player(root.path(), edits::ONE_PIECE);
    let edit = &edits::catalog(edits::ONE_PIECE)[0];
    app.lib.player.recovery = true;
    app.lib.player.stall_seconds = 10;
    app.lib.player.resume_seconds = 0;
    app.lib.entry(app.selected.as_deref().unwrap()).record_edit(
        edit,
        75.,
        edit.seconds as f64,
        false,
    );
    app.start_edit(&ctx, edit);
    check_torrent_recovery(&mut app, &ctx, edit, 0);
}

fn check_torrent_recovery(app: &mut App, ctx: &Context, edit: &'static Edit, fallback: usize) {
    let id = app.selected.as_ref().unwrap().id;
    wait_for(app, ctx, "torrent playback", |app| {
        app.playing.as_ref().is_some_and(|p| {
            p.window_ready
                && p.video_ready
                && p.position > 75.5
                && edit.matches_duration(p.duration)
        })
    });
    let p = app.playing.as_mut().unwrap();
    assert!(matches!(p.item, Item::Edit(_, _, RELEASE)));
    let stopped_at = p.position;
    let stream = p.edit_stream.take().unwrap();
    let cache = stream.cache_path().to_owned();
    drop(stream);
    assert!(!cache.exists());
    println!("Stopped the test torrent at {stopped_at:.2}s");
    wait_for(app, ctx, "Pixeldrain recovery", |app| {
        app.playing.as_ref().is_some_and(|p| {
            matches!(p.item,Item::Edit(_, row, source) if row.id == edit.id && source == fallback)
                && p.window_ready
                && p.video_ready
                && !p.paused
                && p.position >= stopped_at
                && edit.matches_duration(p.duration)
        })
    });
    let resumed = app.playing.as_ref().unwrap().position;
    // mpv can consume buffered frames after the worker stops. Compare the
    // new playhead with the final recorded frame, not the disconnect time.
    let saved = app.lib.entries[&id].edits.records[&edit.id].position;
    assert!(saved >= stopped_at && (resumed - saved).abs() < 1.);
    wait_for(app, ctx, "playback after recovery", |app| {
        app.playing
            .as_ref()
            .is_some_and(|p| p.position > resumed + 1.)
    });
    println!(
        "Last torrent position {saved:.2}s, Pixeldrain resumed at {resumed:.2}s, attempts {:?}",
        app.edition.attempts.tried
    );
    assert!(app.playing.as_ref().unwrap().edit_stream.is_none());
    app.stop();
    assert!(!app.lib.entries[&id].edits.finished(edit));
}

#[test]
#[ignore = "checks real Pixeldrain startup after rejecting an unrelated torrent"]
fn live_bleach_wrong_pack() {
    let root = tempfile::tempdir().unwrap();
    let (_parent, ctx, mut app) = live_player(root.path(), edits::BLEACH);
    // Only list the metadata. A One Pace hash must never be accepted for
    // this edit or cause a second request to the One Pace host.
    let mut edit = edits::catalog(edits::BLEACH)[0].clone();
    let mirror = edits::catalog(edits::ONE_PIECE)[0]
        .release
        .as_ref()
        .unwrap()
        .1
        .unwrap();
    edit.release = Some(("0".repeat(40), Some(mirror)));
    let edit = Box::leak(Box::new(edit));
    app.start_edit(&ctx, edit);
    let cache = app.edition.stream.as_ref().unwrap().cache_path().to_owned();
    wait_for(&mut app, &ctx, "subtitled Pixeldrain fallback", |app| {
        app.playing.as_ref().is_some_and(|p| {
            matches!(p.item,Item::Edit(_, row, 0) if row.id == edit.id)
                && p.video_ready
                && p.window_ready
                && p.position > 1.
                && edit.matches_duration(p.duration)
        })
    });
    assert_eq!(app.edition.attempts.tried, [RELEASE, 0]);
    assert!(!cache.exists());
    app.stop();
    assert!(!app.lib.entries[&edits::BLEACH].edits.finished(edit));
}

#[test]
#[ignore = "needs ffmpeg, a private loopback test peer, and live Pixeldrain for recovery"]
fn live_bleach_loopback_recovery() {
    use sha1::{Digest, Sha1};
    use std::net::TcpListener;
    let root = tempfile::tempdir().unwrap();
    let (_parent, ctx, mut app) = live_player(root.path(), edits::BLEACH);
    let edit = edits::catalog(edits::BLEACH)
        .iter()
        .find(|e| e.id == "cb-27.5")
        .unwrap();
    // No public torrent is known. Use a generated test pattern and two
    // loopback-only workers with tracking and discovery disabled.
    let file = root
        .path()
        .join("27.5 - Meanwhile, in the Living World.mkv");
    assert!(
        catalog::command("ffmpeg.exe")
            .args([
                // Enough data per second to drain the loopback socket and mpv
                // buffers well before the recovery timeout.
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=24",
                "-t",
                &edit.seconds.to_string(),
                "-an",
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
            ])
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    let video = fs::read(&file).unwrap();
    let pieces: Vec<_> = video.chunks(16384).flat_map(Sha1::digest).collect();
    let name = file.file_name().unwrap().to_str().unwrap();
    let mut info = format!(
        "d6:lengthi{}e4:name{}:{}12:piece lengthi16384e6:pieces{}:",
        video.len(),
        name.len(),
        name,
        pieces.len()
    )
    .into_bytes();
    drop(video);
    info.extend(pieces);
    info.push(b'e');
    let hash = Sha1::digest(&info)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let data = [b"d4:info", &info[..], b"e"].concat();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let seed = Torrent::start_at(&root.path().join("seed"), &hash, None, port).unwrap();
    fs::rename(&file, seed.cache_path().join(name)).unwrap();
    let post = |t: &Torrent, query: &str| {
        let endpoint = t.endpoint();
        let url = format!("{}?{query}", endpoint.rsplit_once('/').unwrap().0);
        let bytes = catalog::fetch_bytes(
            &url,
            Some(&data),
            &["--noproxy", "*", "--retry-connrefused", "--retry", "2"],
        )
        .unwrap();
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
    };
    post(&seed, "overwrite=true");
    wait_for(&mut app, &ctx, "fixture seed", |_| {
        seed.stats_request()().is_ok_and(|s| s["finished"] == true)
    });
    let client = Torrent::start(root.path(), &hash, None).unwrap();
    let list = post(&client, "list_only=true");
    assert_eq!(list["details"]["info_hash"], hash);
    let files = crate::playback::video_files(&list["details"]).unwrap();
    let index = release_file(edit, &files).unwrap();
    post(
        &client,
        &format!("overwrite=true&only_files={index}&initial_peers=127.0.0.1:{port}"),
    );
    let url = format!("{}/stream/{index}", client.endpoint());
    app.lib.audio = "eng".into();
    app.lib.player.recovery = true;
    app.lib.player.stall_seconds = 10;
    app.lib.player.resume_seconds = 0;
    app.lib.entry(app.selected.as_deref().unwrap()).record_edit(
        edit,
        75.,
        edit.seconds as f64,
        false,
    );
    app.edition.pending = Some(edit);
    app.edition.attempts.tried.push(RELEASE);
    app.edition.stream = Some(Box::new(client));
    app.dialog = Some(Dialog::Finding);
    app.edit_resolved(&ctx, RELEASE, Ok(url));
    check_torrent_recovery(&mut app, &ctx, edit, 1);
    assert_eq!(app.edition.attempts.tried, [RELEASE, 1]);
}

#[test]
#[ignore = "streams the complete Impel Down pack across split TV episodes"]
fn live_impel_down_torrent() {
    stream_sequence(
        21,
        423,
        &[
            ("impel-down-02", 424),
            ("impel-down-03", 432),
            ("impel-down-04", 434),
            ("impel-down-05", 437),
            ("impel-down-06", 439),
            ("impel-down-07", 442),
        ],
    );
}

#[test]
#[ignore = "streams the size-labelled Punk Hazard release"]
fn live_punk_hazard_torrent() {
    stream_sequence(21, 603, &[("punk-hazard-12", 603), ("punk-hazard-13", 606)]);
}

#[test]
#[ignore = "plays One Pace across two omitted filler gaps"]
fn live_filler_one_pace() {
    stream(21, "reverse-mountain-01", 53, 61);
}
#[test]
#[ignore = "plays the mixed episode after the Bount filler arc"]
fn live_filler_bleach() {
    stream(269, "cb-0", 63, 109);
}
#[test]
#[ignore = "checks that Fan Letter does not increase TV progress"]
fn live_fan_letter() {
    stream(21, "one-piece-fan-letter-01", 7, 7);
}
#[test]
#[ignore = "checks that the April Fools release does not increase TV progress"]
fn live_warship_island() {
    stream(21, "warship-island-01-april-fools-2025-01", 7, 7);
}
#[test]
#[ignore = "streams both parts of One Piece TV episode 6 in reverse order"]
fn live_split_one_pace_reverse() {
    stream_sequence(21, 3, &[("orange-town-02", 3), ("orange-town-01", 7)]);
}
#[test]
#[ignore = "streams both parts of Bleach TV episode 13"]
fn live_split_bleach() {
    stream_sequence(269, 11, &[("cb-08", 12), ("cb-09", 14)]);
}
#[test]
#[ignore = "plays video from the project's public release service"]
fn live_one_pace() {
    stream(21, "the-trials-of-koby-meppo-01", 67, 69);
}
#[test]
#[ignore = "plays video from the project's public release service"]
fn live_concentrated_bleach() {
    stream(269, "cb-02", 1, 3);
}
#[test]
#[ignore = "checks the final published dub and the boundary before TV episode 190"]
fn live_bleach_dub() {
    stream_audio(edits::BLEACH, 165, &[("cb-57", 167)], "eng");
}

// Discovery is a maintainer check only. A title match cannot authorize
// an automatic stream or replace an editor-reviewed mapping.
#[test]
#[ignore = "queries Nen's public providers without downloading video"]
fn check_bleach_torrents() {
    let title = edits::name(edits::BLEACH).unwrap();
    for (name, result) in [
        ("Nyaa", catalog::releases(title)),
        ("Bangumi Moe", catalog::bangumi(title)),
    ] {
        let results = result.unwrap();
        println!("{name}: {} results for {title}", results.len());
        for row in results {
            println!("{} | {} seeds | {}", row.hash, row.seeds, row.title);
        }
    }
}
#[test]
#[ignore = "plays the first two published editions from One Pace"]
fn live_romance_dawn_special_then_tv() {
    stream(21, "romance-dawn-01", 0, 0);
}
#[test]
#[ignore = "plays the first two published edits from Concentrated Bleach"]
fn live_bleach_auto_next() {
    stream(269, "cb-01", 0, 1);
}

#[test]
fn arc_filters_keep_every_release_in_viewing_order() {
    for (id, count) in [(21, 38), (269, 3)] {
        let all = edits::arc_rows(id, None);
        let mut seen = HashSet::new();
        let mut combined = Vec::new();
        for edit in all {
            if seen.insert(&edit.arc) {
                let (offset, rows) = edits::arc_with_offset(id, Some(&edit.arc));
                assert_eq!(offset, combined.len(), "{}", edit.arc);
                assert!(rows.iter().all(|r| r.arc == edit.arc));
                combined.extend(rows.iter().map(|r| &r.id));
            }
        }
        assert_eq!(seen.len(), count);
        assert!(combined.into_iter().eq(all.iter().map(|e| &e.id)));
    }
    let first = &edits::catalog(21)[0];
    assert_eq!(first.id, "romance-dawn-01");
    assert_eq!(
        first.label(true),
        "Romance Dawn 01 · The Dawn of an Adventure"
    );
    assert_eq!(first.coverage(), "Prologue · Chapter 1");
    assert!(first.episodes.is_empty());
    assert_eq!(first.next(21).unwrap().episodes, [1]);
    let bleach = edits::catalog(269);
    for (from, middle, to) in [("cb-27", "cb-27.5", "cb-28"), ("cb-35", "cb-0", "cb-36")] {
        let edit = bleach
            .iter()
            .find(|e| e.id == from)
            .unwrap()
            .next(269)
            .unwrap();
        assert_eq!(edit.id, middle);
        assert_eq!(edit.next(269).unwrap().id, to);
    }
}

#[test]
fn every_edit_has_a_distinct_preview_independent_of_tv_credit() {
    let mut images = HashSet::new();
    for row in edits::catalog(21) {
        let url = row.still.as_deref().unwrap();
        assert!(
            url.starts_with("https://onepace.net/_next/image?url=%2F_next%2Fstatic%2Fmedia%2F")
                && url.ends_with(".jpg&w=256&q=75")
                || url.starts_with("https://static.tvmaze.com/uploads/images/medium_landscape/")
                    && url.ends_with(".jpg")
        );
        assert!(images.insert(url), "{}", row.id);
    }
    let mut previews = HashSet::new();
    for row in edits::catalog(269) {
        let n = row.preview_episode().unwrap();
        assert!(row.episodes.contains(&n) || (row.id == "cb-27.5" && n == 33));
        assert!(previews.insert(n), "{}", row.id);
    }
}

#[test]
fn only_reviewed_projects_and_redirects_are_supported() {
    assert!(pixel_file("http://pixeldrain.net/u/abc").is_none());
    assert!(pixel_file("https://pixeldrain.net.example.org/u/abc").is_none());
    assert!(pixel_file("https://pixeldrain.net/u/abc/def").is_none());
    assert_eq!(
        pixel_file("https://pixeldrain.net/u/abc").unwrap(),
        "https://pixeldrain.net/api/file/abc"
    );
    assert!(edits::catalog(116674).is_empty());
    for (id, expected) in [(21, 479), (269, 59)] {
        let rows = edits::catalog(id);
        assert_eq!(rows.len(), expected);
        let mut ids = HashSet::new();
        let mut drive_urls = HashSet::new();
        for row in rows {
            assert!(ids.insert(&row.id));
            assert!(row.seconds > 0 && !row.arc.is_empty() && !row.number.is_empty());
            assert!(row.episodes.windows(2).all(|ns| ns[0] < ns[1]));
            assert!(
                row.episodes
                    .iter()
                    .all(|&n| n > 0 && n <= if id == 21 { 1200 } else { 366 })
            );
            assert!(row.sources.len() >= 2);
            if id == edits::ONE_PIECE {
                assert!(row.release.is_some());
            }
            if let Some((hash, mirror)) = &row.release {
                assert!(catalog::valid_hash(hash));
                if id == edits::BLEACH {
                    assert!(matches!(mirror, Some(1..)));
                }
            }
            for (index, source) in row.sources.iter().enumerate() {
                if id == 21 {
                    assert!(source.starts_with(&format!("https://onepace.net/go/{}?", row.id)));
                } else if index == DRIVE {
                    assert!(drive_urls.insert(drive_url(source).unwrap()));
                } else {
                    assert_eq!(resolve(source).unwrap(), *source);
                }
            }
        }
        assert_eq!(
            drive_urls.len(),
            if id == edits::BLEACH { expected } else { 0 }
        );
    }
}
#[test]
fn pack_selection_needs_a_unique_checksum_in_the_video_filename() {
    let edit = edits::catalog(21)
        .iter()
        .find(|row| row.id == "orange-town-02")
        .unwrap();
    let mut files = vec![
        (0, "Orange Town 01 [CBFE01C7].mkv".to_string()),
        (7, "[FAFCDE38]/Orange Town 02.mkv".to_string()),
        (1, "Orange Town 03 [9C115EE6].mkv".to_string()),
    ];
    assert!(release_file(edit, &files).is_err());
    files.push((9, "Pack/Orange Town 02 [1080p][FAFCDE38].mkv".into()));
    assert_eq!(release_file(edit, &files).unwrap(), 9);
    files.push((3, "Duplicate [fafcde38].mkv".into()));
    assert!(release_file(edit, &files).is_err());
}
#[test]
fn torrent_first_keeps_direct_audio_choices_and_bleach_order() {
    let dual = &edits::catalog(21)[0];
    let sub = edits::catalog(21)
        .iter()
        .find(|e| e.sources.len() == 2)
        .unwrap();
    assert_eq!(source_order(21, dual, "eng"), [RELEASE, 2, 0]);
    assert_eq!(source_order(21, dual, "jpn"), [RELEASE, 0, 1]);
    assert_eq!(source_order(21, sub, "eng"), [RELEASE, 0, 1]);
    let mut bleach = edits::catalog(269)[0].clone();
    bleach.release = None;
    assert_eq!(source_order(269, &bleach, "eng"), [1, DRIVE]);
    assert_eq!(source_order(269, &bleach, "jpn"), [0, DRIVE]);
    bleach.release = Some(("a".repeat(40), Some(1)));
    assert_eq!(source_order(269, &bleach, "eng"), [RELEASE, 1, DRIVE]);
    assert_eq!(source_order(269, &bleach, "jpn"), [RELEASE, 0, DRIVE]);
    assert_eq!(source_name(269, RELEASE), "Concentrated Bleach torrent");
}

#[test]
fn bleach_pack_requires_one_exact_edit_including_bonus_and_interlude() {
    let catalog = edits::catalog(edits::BLEACH);
    let mut files = vec![
        (1, "Bleach Kai/01.mkv".to_owned()),
        (2, "TV/Bleach S01E01.mkv".to_owned()),
        (3, "01 - Starter.mkv".to_owned()),
        (4, "01 - Death and Strawberry (Dub).mp4".to_owned()),
        (5, "27 - Meanwhile, in the Living World.mkv".to_owned()),
        (6, "35 - the rotator; the sand.mkv".to_owned()),
    ];
    assert!(release_file(&catalog[0], &files).is_err());
    for (i, edit) in catalog.iter().enumerate() {
        // Use the editor's sub filename as an independent reference for
        // punctuation, spaces and the placement of 35.5 (0).
        let (name, _) = url::form_urlencoded::parse(edit.sources[0].as_bytes())
            .next()
            .unwrap();
        let stem = name
            .rsplit('/')
            .next()
            .unwrap()
            .strip_suffix(" (Sub).mp4")
            .unwrap();
        files.push((100 + i, format!("Pack\\{}\\{stem}.mkv", edit.arc)));
    }
    for (i, edit) in catalog.iter().enumerate() {
        assert_eq!(release_file(edit, &files).unwrap(), 100 + i);
    }
    files.push((301, "Another/01 - Death and Strawberry.mkv".to_owned()));
    assert!(release_file(&catalog[0], &files).is_err());
}

#[test]
fn correct_impel_down_pack_and_punk_hazard_file_only() {
    let pack = edits::arc_rows(21, Some("Impel Down"));
    assert_eq!(pack.len(), 10);
    for row in pack {
        let (hash, mirror) = row.release.as_ref().unwrap();
        assert_eq!(hash, "2e1a040b1de930368ae027be070e6e8bc134b709");
        assert_eq!(*mirror, Some(1140836));
    }
    let punk = edits::arc_rows(21, Some("Punk Hazard"));
    let edit = punk.iter().find(|row| row.id == "punk-hazard-13").unwrap();
    let basename = "[One Pace][679-680] Punk Hazard 13 [720p][316829437].mkv";
    let mut files = vec![(5, format!("pack/{basename}"))];
    assert_eq!(release_file(edit, &files).unwrap(), 5);
    assert!(release_file(&punk[0], &files).is_err());
    let mut changed = edit.clone();
    changed.release = pack[0].release.clone();
    assert!(release_file(&changed, &files).is_err());
    changed.release = edit.release.clone();
    changed.sources[0] = pack[0].sources[0].clone();
    assert!(release_file(&changed, &files).is_err());
    files.push((2, basename.into()));
    assert!(release_file(edit, &files).is_err());
    assert!(release_file(edit, &vec![(2, basename.replace("316829437", "316829438"))]).is_err());
}
#[test]
fn partial_or_mismatched_videos_do_not_credit_anything() {
    let mut e = Entry::default();
    e.anime.id = 269;
    let edit = &edits::catalog(269)[0];
    let duration = edit.seconds as f64;
    e.record_edit(edit, duration * 0.92, duration, false);
    assert_eq!(e.progress, 0);
    assert_eq!(e.last_edit().unwrap().id, edit.id);
    e.record_edit(edit, 400., 400., true);
    assert_eq!(e.progress, 0);
    e.record_edit(edit, 0., duration, true);
    assert_eq!(e.progress, 0);
    e.record_edit(edit, duration, duration, true);
    assert_eq!(e.progress, 1);
    assert_eq!(e.resume_edit().unwrap().id, "cb-02");
    e.record_episode(1, 10., 1400., false);
    assert!(e.resume_edit().is_none());
    assert!(e.edits.finished(edit));
    e.set_status("COMPLETED");
    assert!(e.start_rewatch());
    assert!(e.edits.empty());
}

#[test]
fn manual_gap_and_regular_episode_both_release_queued_edits() {
    let mut entry = Entry::default();
    entry.anime.id = 21;
    entry.edit_progress(44);
    let buggy = edits::catalog(21)
        .iter()
        .find(|edit| edit.episodes.contains(&46))
        .unwrap();
    let d = buggy.seconds as f64;
    entry.record_edit(buggy, d, d, true);
    assert_eq!(entry.progress, 44);
    let mut original = entry.clone();
    entry.edit_progress(45);
    original.record_episode(45, 1320., 1400., false);
    for e in [entry, original] {
        assert_eq!(e.progress, 47);
        assert!(e.watched.is_empty());
        accounts::tests::assert_edit_write(&e, 44, Some(47));
    }
}
