use super::*;
use crate::library::Profiles;
use std::path::Path;

fn app(root: &Path) -> App {
    App::initial(
        root.into(),
        File::create(root.join("test.lock")).unwrap(),
        Library::default(),
        Profiles::read(root).unwrap(),
        0,
    )
}

fn series() -> Anime {
    Anime {
        id: edits::ONE_PIECE,
        title: "ONE PIECE".into(),
        format: "TV".into(),
        episodes: 1180,
        ..Default::default()
    }
}

#[test]
fn queue_order_identity_reordering_and_profile_round_trip() {
    let root = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let ctx = Context::default();
    let a = series();
    let tv = Video::episode(&a, 1);
    let edit = Video::edited(&a, &edits::catalog(a.id)[0]);
    let film = Video::episode(
        &Anime {
            id: 123,
            format: "MOVIE".into(),
            title: "Film".into(),
            ..Default::default()
        },
        1,
    );
    for v in [&tv, &edit, &film, &tv] {
        app.queue_video(v.clone(), false);
    }
    assert_eq!(app.visible_queue(), [0, 1, 2]);
    assert_eq!(app.lib.solo_queue[2].label(&app), "Film");
    app.queue_video(film.clone(), true);
    assert_eq!(app.lib.solo_queue[0].key, film.key);
    app.lib.solo_queue[1].adult = true;
    app.lib.show_adult = false;
    assert_eq!(app.visible_queue(), [0, 2]);
    app.edit_queue(&ctx, "up", 1);
    assert_eq!(app.lib.solo_queue[0].key, edit.key);
    assert_eq!(app.lib.solo_queue[1].key, tv.key);
    app.edit_queue(&ctx, "down", 0);
    app.edit_queue(&ctx, "remove", 1);
    assert_eq!(app.visible_queue(), [0]);
    app.lib.private = true;
    app.queue_video(edit, false);
    app.edit_queue(&ctx, "remove", 0);
    assert_eq!(app.first_queued(), None);
    app.lib.private = false;
    assert_eq!(app.first_queued(), Some(0));
    app.save();
    let lib = Library::read(&Profiles::path(root.path(), 0)).unwrap();
    assert_eq!(lib.solo_queue.len(), 2);
    assert_eq!(lib.solo_queue[0].key, film.key);
    assert!(lib.entries.is_empty());
}

#[test]
fn failed_edition_keeps_its_place_and_does_not_start_other_content() {
    let root = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let a = series();
    let missing = Video::from_anime(&a, Key::Edit(a.id, "removed".into()));
    app.queue_video(missing, true);
    app.play_queued(&Context::default(), 0);
    assert!(app.playing.is_none() && app.personal.queued.is_none());
    assert_eq!(app.lib.solo_queue.len(), 1);
    assert!(app.lib.entries.is_empty());
    assert!(app.notice.contains("no longer available"));
}

#[test]
fn a_moment_only_matches_the_same_episode_edition_or_local_file() {
    let root = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let a = series();
    let edit = &edits::catalog(a.id)[0];
    let moment = Moment {
        video: Video::edited(&a, edit),
        millis: 12345,
        text: "Look at the map".into(),
    };
    app.lib.moments.push(moment.clone());
    app.personal.moment = Some(moment);
    let item = Item::Edit(a.clone(), edit, edition::RELEASE);
    assert_eq!(app.moment_start(&item, None), Some(12.345));
    assert_eq!(app.moment_start(&Item::Series(a.clone(), 1), None), None);
    assert_eq!(
        app.moment_start(
            &Item::Edit(a.clone(), &edits::catalog(a.id)[1], edition::RELEASE),
            None
        ),
        None
    );
    app.lib.private = true;
    assert_eq!(app.moment_start(&item, None), None);
    app.lib.private = false;
    app.personal.clear_pending();
    app.save();
    let lib = Library::read(&Profiles::path(root.path(), 0)).unwrap();
    assert_eq!(lib.moments[0].text, "Look at the map");
    assert_eq!(lib.moments[0].millis, 12345);
    assert!(lib.entries.is_empty());

    let path = root.path().join("clip.mkv");
    fs::write(&path, b"source").unwrap();
    let stamp = FileStamp::read(&path).unwrap();
    let m = Moment {
        video: Video::from_anime(&Anime::default(), Key::Local(path.clone(), stamp)),
        millis: 8000,
        text: String::new(),
    };
    fs::write(&path, b"replacement").unwrap();
    app.open_personal(&Context::default(), m.video.clone(), Some(m));
    assert!(app.playing.is_none() && app.personal.moment.is_none());
    assert!(app.notice.contains("no longer available"));
}

#[test]
fn edit_note_from_the_keyboard_and_hide_it_for_unwatched_episodes() {
    use egui::{Event, Key, Pos2, Rect};
    let root = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    app.lib.moments.push(Moment {
        video: Video::episode(&series(), 9),
        millis: 41_000,
        text: String::new(),
    });
    app.lib.spoiler_protection = false;
    let ctx = Context::default();
    chrome::fonts(&ctx);
    let frame = |app: &mut App, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(440., 320.))),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| assert!(app.moments_page(ui)));
        });
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_owned(), t.pos.y + t.galley.size().y / 2.))
                }
                _ => None,
            })
            .collect::<std::collections::HashMap<_, _>>()
    };
    let edit = |app: &mut App| {
        let pos = pos2(440. - 8. - 54., frame(app, vec![])["0:41"]);
        for pressed in [true, false] {
            frame(
                app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed,
                        pos,
                        modifiers: egui::Modifiers::default(),
                    },
                ],
            );
        }
        let labels = frame(app, vec![]);
        assert!(labels.contains_key("Save") && labels.contains_key("Cancel"));
    };
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    };
    edit(&mut app);
    frame(
        &mut app,
        vec![Event::Text("  The bridge  ".into()), key(Key::Enter)],
    );
    assert_eq!(app.lib.moments[0].text, "The bridge");
    assert!(app.personal.editing.is_none());
    assert!(frame(&mut app, vec![]).contains_key("The bridge"));
    edit(&mut app);
    frame(
        &mut app,
        vec![Event::Text(" changed".into()), key(Key::Escape)],
    );
    assert!(app.personal.editing.is_none());
    assert_eq!(app.lib.moments[0].text, "The bridge");
    app.lib.spoiler_protection = true;
    let labels = frame(&mut app, vec![]);
    assert!(!labels.contains_key("The bridge") && labels.contains_key("Note hidden"));
}

#[test]
fn filler_progress_requires_an_exact_gap_with_no_manual_or_mixed_rows() {
    let root = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let a = series();
    app.select(a.clone());
    app.lib.entry(&a).progress = 2;
    app.episode_data.labels = serde_json::from_value(json!({
        "items":{"13":"Filler","14":"Filler","15":"Mixed","16":"Canon"}, "needs_mapping":true
    }))
    .unwrap();
    assert_eq!(app.filler_gap(&a, 5), None);
    app.lib.skip_filler.insert(a.id);
    assert_eq!(app.filler_gap(&a, 5), None);
    app.lib.episode_offsets.insert(a.id, 10);
    assert_eq!(app.filler_gap(&a, 5), Some(3..5));
    assert_eq!(app.filler_gap(&a, 4), None);
    assert_eq!(app.filler_gap(&a, 6), None);
    app.lib.entry(&a).manual.insert(3);
    assert_eq!(app.filler_gap(&a, 5), None);
    app.lib.entry(&a).manual.clear();
    app.lib.private = true;
    assert_eq!(app.filler_gap(&a, 5), None);
    assert_eq!(app.lib.entries[&a.id].progress, 2);
}

#[test]
#[ignore = "Uses bundled mpv, ffmpeg and a hidden Windows test window."]
fn timer_and_saved_scene_use_the_actual_player_without_changing_resume() {
    use crate::app::edition::tests::{live_player, wait_for};
    let root = tempfile::tempdir().unwrap();
    let (_parent, ctx, mut app) = live_player(root.path(), 21);
    let path = root.path().join("silent.mkv");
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
                "60",
                "-an",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let stamp = FileStamp::read(&path);
    app.play(Item::Local(path.clone()), path.as_os_str());
    wait_for(&mut app, &ctx, "local playback", |a| {
        a.playing.as_ref().is_some_and(|p| {
            p.video_ready && p.window_ready && p.position > 0.25 && p.duration > 59.
        })
    });
    app.playing
        .as_ref()
        .unwrap()
        .player
        .control(json!(["seek", 22., "absolute+exact"]))
        .unwrap();
    wait_for(&mut app, &ctx, "seek", |a| {
        a.playing.as_ref().unwrap().position >= 21.9
    });
    app.set_sleep("15");
    assert!(matches!(app.sleep, play_plan::Sleep::At(_)));
    app.sleep = play_plan::Sleep::At(Instant::now());
    wait_for(&mut app, &ctx, "timer paused", |a| {
        a.playing.as_ref().unwrap().paused
    });
    assert_eq!(app.sleep, play_plan::Sleep::Off);
    let saved = Library::read(&Profiles::path(root.path(), 0))
        .unwrap()
        .local_resume(&path, stamp);
    assert!((21.9..24.).contains(&saved), "{saved}");
    app.save_moment();
    app.save_moment();
    assert_eq!(app.lib.moments.len(), 1);
    let m = app.lib.moments[0].clone();
    app.stop();
    app.lib.player.resume_seconds = 10;
    app.lib.record_local(&path, stamp, 9., 60.);
    app.open_personal(&ctx, m.video.clone(), Some(m));
    wait_for(&mut app, &ctx, "scene opened", |a| {
        a.playing.as_ref().is_some_and(|p| {
            p.video_ready
                && p.window_ready
                && p.duration > 59.
                && p.position >= 21.8
                && p.position < 25.
        })
    });
    assert!(app.personal.moment.is_none());
    let p = app.playing.as_ref().unwrap();
    assert!(app.personal.replaying(p));
    p.player
        .control(json!(["seek", 59., "absolute+exact"]))
        .unwrap();
    wait_for(&mut app, &ctx, "scene reached end", |a| a.playing.is_none());
    assert_eq!(app.lib.local_resume(&path, stamp), 9.);
    assert!(app.lib.entries.is_empty());
}
