use super::*;

fn app() -> (tempfile::TempDir, App) {
    let root = tempfile::tempdir().unwrap();
    let app = App::initial(
        root.path().to_owned(),
        File::create(root.path().join("test.lock")).unwrap(),
        Library::default(),
        crate::library::Profiles::read(root.path()).unwrap(),
        0,
    );
    (root, app)
}

fn show(id: u64, at: u64) -> Anime {
    Anime {
        id,
        title: "Moonrise".into(),
        aliases: vec!["Moonrise".into()],
        format: "TV".into(),
        airing_status: "RELEASING".into(),
        next_episode: 4,
        next_airing: at,
        episodes: 12,
        ..Default::default()
    }
}

fn listing(a: &Anime, title: &str) -> Release {
    Release {
        hash: "abcdef".into(),
        title: title.into(),
        provider: "Nyaa",
        seeds: 2,
        size: "1 GB".into(),
        target: catalog::sources::listing_target(a, 4, title),
        audio: catalog::sources::Audio::parse(title),
        download_id: None,
    }
}

#[test]
fn no_alert_from_broadcast_time_or_unusable_or_ambiguous_sources() {
    let mut lib = Library::default();
    let a = show(9, now());
    let row = airings(&a, None, None)[0];
    assert_eq!(confirmed(&lib, row, vec![]), (false, false));
    for title in [
        "Moonrise - 05 [1080p] [English Dub]",
        "Moonrise S02E04 [1080p] [English Dub]",
        "Moonrise - 01-12 [1080p] [English Dub]",
        "Moonrise - 04A [1080p] [English Dub]",
        "Moonrise EP04B [1080p] [English Dub]",
        "Moonrise - 04 [1080p] [English Dub] [Preview]",
        "Moonrise - 04 [Batch] [1080p] [English Dub]",
        "Moonrise - 04 [Not specified] [English Dub]",
        "Moonrise [Batch] [1080p] [English Dub]",
    ] {
        assert_eq!(
            confirmed(&lib, row, vec![listing(&a, title)]),
            (false, false),
            "{title}"
        );
    }
    for tag in ["English Sub", "Dual Audio", "Japanese Audio", "Eng Sub", ""] {
        let title = format!("[Group] Moonrise - 04 [1080p] [{tag}]");
        assert_eq!(
            confirmed(&lib, row, vec![listing(&a, &title)]),
            (true, false),
            "{title}"
        );
    }
    let mut release = listing(&a, "[Group] Moonrise - 04 [1080p] [English Dub]");
    assert_eq!(confirmed(&lib, row, vec![release.clone()]), (true, true));
    lib.player.blocked_groups = "Group".into();
    assert_eq!(confirmed(&lib, row, vec![release.clone()]), (false, false));
    lib.player.blocked_groups.clear();
    lib.player
        .reported
        .entry(9)
        .or_default()
        .entry(4)
        .or_default()
        .insert("abcdef".into());
    assert_eq!(confirmed(&lib, row, vec![release.clone()]), (false, false));
    lib.player.reported.clear();
    release.seeds = 0;
    assert_eq!(confirmed(&lib, row, vec![release]), (false, false));
}

#[test]
fn episode_then_dub_deduplicates_after_reopening_and_skips_already_watched() {
    let (_root, mut app) = app();
    let time = now() + DAY;
    let a = show(9, time);
    app.set_reminder(&a, Some(Kind::Both));
    assert!(app.lib.entries.is_empty());
    let slot = airings(&a, None, None)[0];
    let sub = listing(&a, "Moonrise - 04 [1080p] [English Subs]");
    let dub = listing(&a, "Moonrise - 04 [1080p] [English Dub]");
    app.lib.reminders.get_mut(&9).unwrap().track(&[slot], time);
    app.accept_release(slot, Ok(vec![dub.clone()]), time - 1);
    assert!(app.schedule.alerts.is_empty(), "early listings cannot fire");
    app.accept_release(slot, Ok(vec![sub.clone()]), time);
    assert_eq!(app.schedule.alerts.len(), 1);
    app.notice.clear();
    app.deliver_alert();
    assert!(app.notice.contains("Episode 4 · New release"));
    app.lib = serde_json::from_slice(&serde_json::to_vec(&app.lib).unwrap()).unwrap();
    app.accept_release(slot, Ok(vec![sub]), time + 2 * DAY);
    assert!(app.schedule.alerts.is_empty());
    app.accept_release(slot, Ok(vec![dub.clone()]), time + 4 * DAY);
    assert_eq!(app.schedule.alerts.len(), 1);
    assert!(app.schedule.alerts.front().unwrap().dub);
    app.accept_release(slot, Ok(vec![dub]), time + 5 * DAY);
    assert_eq!(app.schedule.alerts.len(), 1);
    app.lib.entry(&a).mark_watched(4);
    app.notice.clear();
    app.deliver_alert();
    assert!(app.notice.is_empty());
    assert!(app.schedule.alerts.is_empty());
}

#[test]
fn opt_out_private_and_adult_filters_discard_late_replies() {
    let (_root, mut app) = app();
    let a = show(9, now() + DAY);
    app.lib.audio = "eng".into();
    app.toggle_reminder(&a);
    assert!(app.lib.reminders[&9].kind == Kind::Dub);
    let row = airings(&a, None, None)[0];
    let dub = listing(&a, "Moonrise - 04 [1080p] [English Dub]");
    app.lib
        .reminders
        .get_mut(&9)
        .unwrap()
        .track(&[row], row.airing_at);
    app.lib.private = true;
    app.schedule.cache_rows(&[9], Ok(vec![row]), now());
    app.schedule_tick(&Context::default());
    assert!(app.schedule.cache.is_empty());
    assert!(app.followed(true).is_empty());
    assert!(!app.can_remind(&a));
    app.accept_release(row, Ok(vec![dub.clone()]), row.airing_at);
    app.lib.private = false;
    app.lib.show_adult = false;
    app.lib.entry(&a).anime.adult = true;
    assert!(app.followed(true).is_empty());
    app.accept_release(row, Ok(vec![dub.clone()]), row.airing_at);
    assert!(app.schedule.alerts.is_empty());
    app.lib.show_adult = true;
    app.toggle_reminder(&a);
    assert!(app.lib.reminders.is_empty());
    app.accept_release(row, Ok(vec![dub]), row.airing_at);
    assert!(app.schedule.alerts.is_empty());
}

#[test]
fn schedule_keeps_saved_dates_when_offline_and_honors_rescheduling() {
    let mut state = State::default();
    let time = now();
    let a = show(9, time + DAY);
    let mut row = airings(&a, None, None)[0];
    let mut reminder = Reminder {
        anime: a.clone(),
        since: time,
        ..Default::default()
    };
    reminder.track(&[row], time);
    row.airing_at += DAY;
    state.cache_rows(&[9, 10], Ok(vec![row]), time);
    state.cache_rows(&[9], Err("offline".into()), time + 1);
    assert!(state.cache[&9].failed);
    assert!(state.cache[&10].rows.is_empty());
    let rows = airings(&a, state.cache.get(&9), Some(&reminder));
    assert_eq!(rows, vec![row]);
    assert!(reminder.track(&rows, time));
    assert_eq!(airings(&a, None, Some(&reminder)), vec![row]);
    let lib = Library::default();
    assert!(!reminder.due(&lib, 4, reminder.recent[&4], time + DAY));
    assert!(reminder.due(&lib, 4, reminder.recent[&4], time + 2 * DAY));
    reminder.track(&rows, time + 2 * DAY + MAX_AGE);
    assert!(reminder.recent.is_empty());
}

#[test]
fn only_subscribed_series_get_background_checks() {
    let (_root, mut app) = app();
    for (id, status) in [
        (1, "CURRENT"),
        (2, "REPEATING"),
        (3, "PLANNING"),
        (4, "DROPPED"),
    ] {
        app.lib.entry(&show(id, now() + DAY)).status = status.into();
    }
    app.set_reminder(&show(5, now() + DAY), Some(Kind::Episode));
    assert_eq!(
        app.followed(true).keys().copied().collect::<Vec<_>>(),
        vec![1, 2, 3, 5]
    );
    assert_eq!(
        app.followed(false).keys().copied().collect::<Vec<_>>(),
        vec![5]
    );
}

#[test]
fn tick_handles_a_confirmed_release_and_discards_the_previous_profiles_worker() {
    let (_root, mut app) = app();
    let ctx = Context::default();
    let time = now();
    let a = show(9, time);
    app.set_reminder(&a, Some(Kind::Dub));
    app.notice.clear();
    let slot = airings(&a, None, None)[0];
    let reminder = app.lib.reminders.get_mut(&9).unwrap();
    reminder.since = time - DAY;
    reminder.track(&[slot], time);
    let (send, receive) = mpsc::channel();
    app.schedule.worker = Some(Worker {
        receive,
        canceled: Default::default(),
    });
    let dub = listing(&a, "Moonrise - 04 [1080p] [English Dub]");
    send.send(Reply::Release(slot, Ok(vec![dub]))).unwrap();
    app.schedule_tick(&ctx);
    assert_eq!(app.notice, "Moonrise · Episode 4 · English dub available");
    assert!(app.schedule.worker.is_none());
    assert!(app.schedule.alerts.is_empty());
    assert!(app.lib.entries.is_empty());
    let (send, receive) = mpsc::channel();
    let canceled = Arc::new(AtomicBool::new(false));
    app.schedule.worker = Some(Worker {
        receive,
        canceled: canceled.clone(),
    });
    app.schedule = Default::default();
    assert!(canceled.load(Ordering::Relaxed));
    assert!(send.send(Reply::Calendar(vec![9], Ok(vec![slot]))).is_err());
}

#[test]
fn release_calendar_fits_and_spoilers_stay_hidden() {
    let (_root, mut app) = app();
    let mut a = show(9, now());
    a.title = "Long title ".repeat(32);
    app.lib.episode_names = true;
    app.lib.entry(&a).status = "CURRENT".into();
    app.lib
        .entry(&a)
        .episode_titles
        .insert(4, "Plot twist".into());
    app.lib.spoiler_protection = true;
    app.set_reminder(&a, Some(Kind::Episode));
    let ctx = Context::default();
    chrome::fonts(&ctx);
    for width in [320., 450., 900.] {
        for managing in [false, true] {
            app.schedule.reminders = managing;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.this_week(ui));
            });
            let mut labels = Vec::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    let s = t.galley.text();
                    assert!(
                        t.pos.x >= 0. && t.pos.x + t.galley.size().x <= width,
                        "{s} at {:?} beyond {width}",
                        t.pos
                    );
                    labels.push(s);
                }
            }
            assert!(!labels.iter().any(|s| s.contains("Plot twist")));
            let expected = if managing {
                "New episodes"
            } else {
                "Episode 4"
            };
            assert!(labels.contains(&expected), "{labels:?}");
        }
    }
}

#[test]
fn selecting_a_day_editing_the_bell_and_opening_the_episode() {
    use egui::{Event, Pos2, Rect, vec2};
    let (_root, mut app) = app();
    let a = show(9, now());
    app.lib.entry(&a).status = "CURRENT".into();
    let ctx = Context::default();
    chrome::fonts(&ctx);
    let frame = |app: &mut App, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 550.))),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.this_week(ui));
        });
        output
            .shapes
            .into_iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(t) = shape.shape {
                    let rect = Rect::from_min_size(t.pos, t.galley.size());
                    return Some((t.galley.text().to_owned(), rect));
                }
                None
            })
            .collect::<HashMap<_, _>>()
    };
    let click = |app: &mut App, pos: Pos2| {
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
        frame(app, vec![]);
        frame(app, vec![])
    };
    let labels = frame(&mut app, vec![]);
    let other_day = labels.get("Mon").unwrap_or_else(|| &labels["Tue"]);
    let labels = click(&mut app, other_day.center());
    assert!(app.schedule.selected.is_some());
    assert!(!labels.contains_key("Moonrise"));
    let labels = click(&mut app, labels["Today"].center());
    assert!(app.schedule.selected.is_none());
    let bell = egui::pos2(768., labels["Moonrise"].center().y + 10.);
    let labels = click(&mut app, bell);
    assert!(app.selected.is_none());
    assert!(labels.contains_key("English dubs"), "{labels:?}");
    let labels = click(&mut app, labels["English dubs"].center());
    assert!(app.lib.reminders[&9].kind == Kind::Dub);
    let labels = click(&mut app, labels["Reminders (1)"].center());
    assert!(app.schedule.reminders);
    let labels = click(&mut app, labels["Back to week"].center());
    assert!(!app.schedule.reminders);
    click(&mut app, labels["Moonrise"].center());
    assert_eq!(app.selected.as_ref().unwrap().id, 9);
    assert_eq!(app.episode_data.scroll_to, Some(4));
}
