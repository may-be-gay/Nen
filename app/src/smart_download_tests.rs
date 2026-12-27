use super::super::tests::app;
use super::*;
use std::io::Write;

fn show(id: u64) -> Anime {
    Anime {
        id,
        title: "Test".into(),
        episodes: 12,
        format: "TV".into(),
        ..Default::default()
    }
}

#[test]
fn enrollment_is_explicit_and_profile_local() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let a = show(10);
    let ctx = app.repaint.clone();
    app.smart_tick(&ctx);
    assert!(app.downloads.queue.is_empty());
    app.lib.private = true;
    app.enable_smart(&a, false, dest.path(), 1, 1);
    assert!(!dest.path().join(FOLDER).exists());
    app.lib.private = false;
    app.enable_smart(&a, false, dest.path(), 4, 1);
    assert!(app.downloads.queue.is_empty());
    app.enable_smart(&a, false, dest.path(), 3, 1);
    assert_eq!(app.downloads.queue.len(), 3);
    assert_eq!(app.smart_options(a.id, false), (Some(3), 1));
    app.downloads = Default::default();
    app.profiles.active = 1;
    app.smart_tick(&ctx);
    assert!(app.downloads.queue.is_empty());
    assert!(app.downloads.smart.manifest.plans.is_empty());
    app.profiles.active = 0;
    app.smart_tick(&ctx);
    assert_eq!(app.downloads.queue.len(), 3);
}

fn publish_first(app: &mut App) -> PathBuf {
    publish_data(app, b"video")
}

fn publish_data(app: &mut App, bytes: &[u8]) -> PathBuf {
    let ctx = app.repaint.clone();
    app.transfer = app.downloads.queue.pop_front();
    app.set_smart_allowance();
    let task = app.transfer.as_mut().unwrap();
    if task.episode.is_some() {
        task.destination = task.destination.with_added_extension("mkv");
    }
    let dest = task.destination.clone();
    task.expected = bytes.len() as u64;
    task.prepare_output().unwrap();
    task.output.as_mut().unwrap().write_all(bytes).unwrap();
    task.save(&ctx);
    let start = Instant::now();
    // Only the local publish phase is run. Do not start other queued sources.
    while app.transfer.is_some() {
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(matches!(
            &app.transfer.as_ref().unwrap().phase,
            Phase::Saving(_)
        ));
        app.transfer_tick(&ctx);
        thread::yield_now();
    }
    assert!(!app.downloads.smart.failed, "{}", app.downloads.smart.issue);
    assert!(app.lib.saved_downloads.is_empty());
    assert_eq!(fs::read(&dest).unwrap(), bytes);
    dest
}

fn finish(app: &mut App, a: &Anime, n: u32) {
    app.lib.entry(a).record_episode(n, 0., 1200., true);
    app.note_smart_completion(Id(a.id, false), Episode::Tv(n));
    app.smart_tick(&app.repaint.clone());
}

#[test]
fn finish_only_replaces_confirmed_watched_files_and_keep_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let a = show(10);
    let id = Id(a.id, false);
    app.enable_smart(&a, false, dest.path(), 2, 2);
    let first = publish_first(&mut app);
    let second = publish_first(&mut app);
    let manual = first.parent().unwrap().join("My video.mkv");
    fs::write(&manual, b"sibling").unwrap();
    app.lib.saved_downloads.insert(manual.clone(), 7);
    assert!(app.smart_ready(a.id, 1));
    app.select(a.clone());
    app.ep = 1;
    assert!(app.has_smart_episode());
    app.lib.private = true;
    assert!(!app.has_smart_episode());
    app.lib.private = false;
    app.lib.entry(&a).record_episode(1, 60., 1200., false);
    app.note_smart_completion(id, Episode::Tv(1));
    app.smart_tick(&app.repaint.clone());
    assert!(first.exists());
    // A remote list update alone cannot cause any automatic deletion.
    app.lib.entry(&a).mark_watched(1);
    app.smart_tick(&app.repaint.clone());
    assert!(first.exists());
    finish(&mut app, &a, 1);
    assert!(!first.exists());
    assert!(second.exists());
    assert_eq!(app.downloads.queue.len(), 1);
    assert_eq!(app.downloads.queue[0].episode.as_ref().unwrap().1, 3);
    app.keep_smart(id, Some(&Episode::Tv(2)));
    assert!(app.lib.saved_downloads.contains_key(&second));
    app.downloads = Default::default();
    app.smart_tick(&app.repaint.clone());
    assert!(!app.smart_ready(a.id, 2));
    finish(&mut app, &a, 2);
    assert_eq!(fs::read(second).unwrap(), b"video");
    assert_eq!(fs::read(manual).unwrap(), b"sibling");
    assert!(
        app.downloads
            .queue
            .iter()
            .all(|t| t.episode.as_ref().unwrap().1 > 2)
    );
    app.keep_smart(id, None);
    assert!(app.downloads.queue.is_empty());
    assert!(app.downloads.smart.manifest.plans.is_empty());
}

#[test]
fn replaced_modified_linked_and_manually_saved_files_are_never_removed() {
    for scenario in 0..4 {
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let a = show(8);
        app.enable_smart(&a, false, dest.path(), 1, 1);
        let path = publish_first(&mut app);
        match scenario {
            0 => {
                let mtime = path.metadata().unwrap().modified().unwrap();
                fs::rename(&path, dest.path().join("moved.mkv")).unwrap();
                let mut replacement = File::create(&path).unwrap();
                replacement.write_all(b"other").unwrap();
                replacement.set_modified(mtime).unwrap();
            }
            1 => fs::write(&path, b"changed").unwrap(),
            2 => fs::hard_link(&path, dest.path().join("mine.mkv")).unwrap(),
            _ => {
                app.lib.saved_downloads.insert(path.clone(), 5);
            }
        }
        let expected = fs::read(&path).unwrap();
        finish(&mut app, &a, 1);
        assert_eq!(fs::read(path).unwrap(), expected);
    }
}

#[test]
fn interrupted_file_drops_and_paused_space_counts_across_series() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    app.enable_smart(&show(1), false, dest.path(), 1, 1);
    app.enable_smart(&show(2), false, dest.path(), 1, 1);
    let first = app.downloads.queue.front_mut().unwrap();
    let mut temp = NamedTempFile::new_in(first.destination.parent().unwrap()).unwrap();
    temp.write_all(b"partial").unwrap();
    let path = temp.path().to_owned();
    first.output = Some(temp);
    first.phase = Phase::Paused;
    first.expected = GB - 7;
    app.transfer = app.downloads.queue.pop_back();
    app.set_smart_allowance();
    let second = app.transfer.as_mut().unwrap();
    second.expected = 8;
    assert_eq!(second.download_limit(), 7);
    assert_eq!(second.prepare_output().unwrap_err().to_string(), LIMIT);
    assert!(second.output.is_none());
    app.transfer = None;
    app.downloads = Default::default();
    assert!(!path.exists());
    app.smart_tick(&app.repaint.clone());
    assert_eq!(app.downloads.smart.manifest.used(), 0);
    assert_eq!(app.downloads.queue.len(), 2);
}

#[test]
fn fan_edits_progress_in_editor_order_without_touching_tv_files() {
    for series in [edits::ONE_PIECE, edits::BLEACH] {
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let a = show(series);
        app.enable_smart(&a, true, dest.path(), 2, 1);
        let first = &edits::catalog(series)[0];
        let second = first.next(series).unwrap();
        assert_eq!(app.downloads.queue.len(), 2);
        assert_eq!(app.downloads.queue[0].edit.unwrap().edit.id, first.id);
        assert_eq!(app.downloads.queue[1].edit.unwrap().edit.id, second.id);
        let path = publish_first(&mut app);
        app.select(a.clone());
        assert!(app.has_smart_edit(first));
        assert!(!app.smart_ready(series, 1));
        let id = Id(series, true);
        app.note_smart_completion(id, Episode::Edit(first.id.clone()));
        app.smart_tick(&app.repaint.clone());
        assert!(path.exists());
        app.keep_smart(id, None);
        assert!(app.lib.saved_downloads.contains_key(&path));
        assert!(path.exists());
    }
}

#[test]
fn profile_deletion_removes_smart_metadata_only() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    app.enable_smart(&show(7), false, dest.path(), 1, 1);
    let video = publish_first(&mut app);
    app.profiles.active = 1;
    app.profiles.names.insert(1, "Other".into());
    app.profiles.delete(root.path(), 0).unwrap();
    assert!(!root.path().join("smart-0.json").exists());
    assert!(video.exists());
}

#[test]
#[ignore = "Run alone. Needs ffmpeg, the local mpv binary and a disconnected test adapter."]
fn managed_files_play_and_complete_in_the_hidden_player() {
    use crate::app::edition::tests::{live_player, wait_for};
    use serde_json::json;
    let blocked = Context::default();
    crate::network::use_loopback_adapter(
        &blocked,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    assert!(crate::network::status().is_err());
    for (series, edited) in [(10, false), (edits::ONE_PIECE, true), (edits::BLEACH, true)] {
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let (_parent, ctx, mut app) = live_player(root.path(), series);
        let a = Anime {
            episodes: 2,
            ..show(series)
        };
        let first = edited.then(|| &edits::catalog(series)[0]);
        let seconds = first.map_or(20, |edit| edit.seconds);
        let clip = root.path().join("fixture.mkv");
        assert!(
            catalog::command("ffmpeg.exe")
                .args([
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=teal:s=160x90:r=2",
                    "-t",
                    &seconds.to_string(),
                    "-an",
                    "-c:v",
                    "mpeg4",
                ])
                .arg(&clip)
                .status()
                .unwrap()
                .success()
        );
        let video = fs::read(clip).unwrap();
        app.select(a.clone());
        app.lib.manual_source = true;
        app.lib.auto_next = !edited;
        app.enable_smart(&a, edited, dest.path(), if edited { 1 } else { 2 }, 1);
        let path = publish_data(&mut app, &video);
        let second = (!edited).then(|| publish_data(&mut app, &video));
        assert!(app.downloads.queue.is_empty());
        if let Some(edit) = first {
            app.start_edit(&ctx, edit);
        } else {
            app.play_episode(&ctx);
        }
        assert!(
            app.playing.is_some(),
            "Offline playback failed. {}",
            app.notice
        );
        wait_for(&mut app, &ctx, "managed video ready", |app| {
            app.playing
                .as_ref()
                .is_some_and(|p| p.video_ready && p.window_ready && p.position >= 0.3)
        });
        let playing = app.playing.as_ref().unwrap();
        assert!(playing.local_stamp.is_some());
        assert!(app.torrent.is_none() && playing.edit_stream.is_none());
        assert!((playing.duration - f64::from(seconds)).abs() < 1.);
        assert!(matches!(
            (&playing.item, first),
            (Item::Series(_, 1), None) | (Item::Edit(..), Some(_))
        ));
        if edited {
            app.stop();
            app.smart_tick(&ctx);
            assert!(path.exists());
            continue;
        }
        playing
            .player
            .control(json!(["seek", 19.0, "absolute+exact"]))
            .unwrap();
        wait_for(&mut app, &ctx, "automatic next local episode", |app| {
            app.playing.as_ref().is_some_and(|p| {
                p.video_ready && p.local_stamp.is_some() && matches!(p.item, Item::Series(_, 2))
            })
        });
        assert!(!path.exists());
        let playing = app.playing.as_ref().unwrap();
        playing
            .player
            .control(json!(["set_property", "pause", true]))
            .unwrap();
        playing
            .player
            .control(json!(["seek", 18., "absolute+exact"]))
            .unwrap();
        wait_for(&mut app, &ctx, "paused after watched threshold", |app| {
            app.playing
                .as_ref()
                .is_some_and(|p| p.paused && p.position >= 17.5)
        });
        app.record();
        app.smart_tick(&ctx);
        let second = second.unwrap();
        assert!(second.exists());
        app.stop();
        app.smart_tick(&ctx);
        assert!(!second.exists());
        assert!(app.downloads.queue.is_empty());
        assert_eq!(app.lib.entries[&series].progress, 2);
    }
    crate::network::initialize(&blocked, None);
}

#[test]
#[ignore = "Run alone with ffmpeg, bundled mpv and the disconnected test adapter."]
fn offline_queue_timer_and_filler_follow_the_same_play_plan() {
    use crate::app::edition::tests::{live_player, wait_for};
    use crate::app::{personal::Video, play_plan::Sleep};
    use serde_json::json;
    let blocked = Context::default();
    crate::network::use_loopback_adapter(
        &blocked,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    assert!(crate::network::status().is_err());
    let clips = tempfile::tempdir().unwrap();
    let path = clips.path().join("video.mkv");
    assert!(
        catalog::command("ffmpeg.exe")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=teal:s=160x90:r=8",
                "-t",
                "20",
                "-an",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let video = fs::read(path).unwrap();
    for queue in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let (_parent, ctx, mut app) = live_player(root.path(), 10);
        let a = Anime {
            episodes: 4,
            total_known: true,
            ..show(10)
        };
        app.select(a.clone());
        app.lib.skip_filler.insert(a.id);
        app.episode_data.labels_requested = true;
        app.episode_data.labels = serde_json::from_value(json!({
            "items":{"1":"Canon","2":"Filler","3":"Mixed","4":"Canon"}, "needs_mapping":false
        }))
        .unwrap();
        app.lib.auto_next = false;
        app.lib.manual_source = true;
        app.enable_smart(&a, false, dest.path(), 3, 1);
        for n in [1, 3, 4] {
            let _ = publish_data(&mut app, &video);
            assert!(app.smart_ready(a.id, n));
        }
        assert!(!app.smart_ready(a.id, 2));
        assert!(app.downloads.queue.is_empty());
        if queue {
            for n in [1, 4, 3] {
                app.queue_video(Video::episode(&a, n), false);
            }
            app.play_queued(&ctx, 0);
            assert_eq!(app.lib.solo_queue.len(), 3);
        } else {
            app.play_episode(&ctx);
        }
        let ready = |app: &App, n| {
            app.playing.as_ref().is_some_and(|p| {
                p.video_ready
                    && p.window_ready
                    && p.position > 0.2
                    && p.duration > 19.
                    && matches!(p.item,Item::Series(_,ep) if ep==n)
            })
        };
        let end = |app: &App| {
            app.playing
                .as_ref()
                .unwrap()
                .player
                .control(json!(["seek", 19.25, "absolute+exact"]))
                .unwrap()
        };
        wait_for(&mut app, &ctx, "first episode", |app| ready(app, 1));
        if queue {
            assert_eq!(app.lib.solo_queue.len(), 2);
        } else {
            app.set_sleep("next");
            assert_eq!(app.sleep, Sleep::Next);
        }
        end(&app);
        let next = if queue { 4 } else { 3 };
        wait_for(&mut app, &ctx, "planned episode", |app| ready(app, next));
        app.record();
        assert_eq!(app.lib.entries[&a.id].progress, 1);
        if queue {
            assert_eq!(app.lib.solo_queue.len(), 1);
            assert_eq!(app.sleep, Sleep::Off);
        } else {
            assert_eq!(app.sleep, Sleep::End);
            app.lib.auto_next = true;
            app.queue_video(Video::episode(&a, 4), false);
        }
        end(&app);
        if queue {
            wait_for(&mut app, &ctx, "last queued video", |app| ready(app, 3));
            assert!(app.lib.solo_queue.is_empty());
            assert_eq!(app.lib.entries[&a.id].progress, 1);
            end(&app);
        }
        wait_for(&mut app, &ctx, "stop at the boundary", |app| {
            app.playing.is_none()
        });
        assert!(app.torrent.is_none() && app.downloads.queue.is_empty());
        assert_eq!(app.lib.entries[&a.id].progress, if queue { 4 } else { 3 });
        assert_eq!(app.lib.entries[&a.id].status == "COMPLETED", queue);
        assert_eq!(app.lib.solo_queue.len(), usize::from(!queue));
    }
    crate::network::initialize(&blocked, None);
}

#[test]
fn windows_releases_crash_partials_even_without_tempfile_cleanup() {
    let dest = tempfile::tempdir().unwrap();
    let mut out = partial(dest.path()).unwrap();
    let path = out.path().to_owned();
    out.disable_cleanup(true);
    let mut writer = out.as_file().try_clone().unwrap();
    writer.write_all(b"partial").unwrap();
    drop(out);
    assert_eq!(writer.metadata().unwrap().len(), 7);
    drop(writer);
    assert!(!path.exists());
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
}

#[test]
fn filler_skips_only_for_the_selected_series_with_the_correct_offset() {
    use serde_json::json;
    for (same_series, offset, first) in [(true, Some(10), 2), (false, Some(10), 1), (true, None, 1)]
    {
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let a = show(11);
        app.select(show(if same_series { a.id } else { 8 }));
        app.lib.skip_filler.insert(a.id);
        if let Some(n) = offset {
            app.lib.episode_offsets.insert(a.id, n);
        }
        app.episode_data.labels = serde_json::from_value(json!({
            "items": {"11":"Filler","12":"Mixed","13":"Canon"}, "needs_mapping": true,
        }))
        .unwrap();
        app.enable_smart(&a, false, dest.path(), 1, 1);
        assert_eq!(app.downloads.queue[0].episode.as_ref().unwrap().1, first);
    }
}

#[test]
fn active_private_mode_suspends_smart_jobs_and_private_playback_never_retires() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let a = show(11);
    app.enable_smart(&a, false, dest.path(), 2, 1);
    let path = publish_first(&mut app);
    app.transfer = app.downloads.queue.pop_front();
    app.lib.private = true;
    app.transfer_tick(&app.repaint.clone());
    assert!(app.transfer.is_none());
    assert_eq!(app.downloads.queue.len(), 1);
    app.smart_finished(&Item::Series(a.clone(), 1));
    app.lib.private = false;
    app.smart_tick(&app.repaint.clone());
    assert!(path.exists());
}

#[test]
fn allowance_blocks_before_opening_a_source_and_resumes_after_limit_change() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    app.enable_smart(&show(4), false, dest.path(), 2, 1);
    app.downloads.queue[0].expected = GB + 1;
    app.transfer_tick(&app.repaint.clone());
    assert!(app.transfer.is_none());
    assert!(
        app.downloads
            .queue
            .iter()
            .all(|t| matches!(&t.phase, Phase::Failed(reason) if reason == LIMIT))
    );
    assert!(app.downloads.queue.iter().all(|t| t.output.is_none()));
    assert!(app.set_smart_limit(2));
    assert!(
        app.downloads
            .queue
            .iter()
            .all(|t| matches!(t.phase, Phase::Queued))
    );
}

#[test]
fn update_handles_disconnected_folders_and_removed_files_without_touching_siblings() {
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let id = Id(10, false);
    app.enable_smart(&show(10), false, dest.path(), 1, 1);
    let path = publish_first(&mut app);
    let sibling = path.parent().unwrap().join("local.mkv");
    fs::write(&sibling, b"user video").unwrap();
    let parent = dest.path().join(FOLDER);
    let away = dest.path().join("away");
    fs::rename(&parent, &away).unwrap();
    app.update_smart(id, None);
    assert_eq!(app.downloads.smart.issue, MISSING_FOLDER);
    assert_eq!(app.downloads.smart.manifest.used(), 5);
    assert!(app.downloads.queue.is_empty());
    fs::rename(&away, &parent).unwrap();
    assert!(app.smart_ready(10, 1));
    fs::remove_file(path).unwrap();
    app.update_smart(id, Some(3));
    assert_eq!(app.downloads.smart.manifest.used(), 0);
    assert_eq!(app.downloads.queue.len(), 3);
    assert_eq!(fs::read(sibling).unwrap(), b"user video");
}
