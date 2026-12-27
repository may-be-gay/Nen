use super::*;

fn node(id: u64, year: u32, month: u32, day: u32) -> Value {
    json!({
        "id": id, "type": "ANIME", "format": "TV", "title": {"english":format!("Part {id}")},
        "isAdult":false, "startDate":{"year":year, "month":month, "day":day}
    })
}

fn media(rows: Vec<Value>) -> Value {
    json!({"data":{"Page":{"media":rows}}})
}

fn item(id: u64) -> Anime {
    Anime {
        id,
        title: format!("Part {id}"),
        format: "TV".into(),
        ..Default::default()
    }
}

fn populated(id: u64) -> Guide {
    let mut guide = Guide::new(&item(id), false);
    for part in story_for(id).unwrap().iter().rev() {
        guide.add(Title::local(&item(part.id), Role::Main));
    }
    guide.queue.clear();
    guide.sort();
    guide
}

#[test]
fn ranges_use_local_numbers_and_the_same_title_can_return_after_a_film() {
    let lib = Library::default();
    for (id, end, film, resume, required) in [
        (133844, 7, 133845, 8, true),
        (21827, 4, 101432, 5, false),
        (1735, 493, 16870, 494, true),
        (163139, 5, 168013, 6, false),
        (99749, 7, 21191, 8, false),
        (269, 299, 8247, 300, false),
        (21, 896, 105143, 897, false),
        (235, 231, 1364, 232, false),
        (235, 1197, 198369, 1198, false),
    ] {
        let guide = populated(film);
        let rows = guide.order(true, None);
        let i = current_row(&rows, id, end).unwrap();
        assert_eq!(rows[i + 1].anime.id, film);
        assert_eq!(current_row(&rows, id, resume), Some(i + 2));
        assert_eq!(rows[i + 2].start(), Some(resume));
        assert_eq!(
            next(&rows, i, &lib),
            Some(if required { i + 1 } else { i + 2 })
        );
        assert_eq!(next(&rows, i + 1, &lib), Some(i + 2));
        assert_eq!(
            guide
                .order(false, None)
                .iter()
                .filter(|r| r.anime.id == id)
                .count(),
            1
        );
    }
    let guide = populated(100049);
    let rows = guide.order(true, None);
    assert_eq!(current_row(&rows, 100049, 2), Some(0));
    assert!(subtitle(&rows[0]).starts_with("Episode 2 · Optional · The Frozen Bond"));
    assert_eq!(current_row(&rows, 100049, 1), Some(2));
    assert!(subtitle(&rows[2]).ends_with("Memory Snow"));
    assert_eq!(rows[3].start(), Some(12));
    assert_eq!(next(&rows, 1, &lib), Some(3));
}

#[test]
fn split_seasons_do_not_skip_required_steps_or_give_early_credit() {
    let mut g = populated(113415);
    let mut lib = Library::default();
    let rows = g.order(true, None);
    assert_eq!(rows[0].range_label().unwrap(), "Episodes 1–5");
    assert_eq!(rows[1].anime.id, 131573);
    assert_eq!(rows[2].anime.id, 113415);
    assert_eq!(current_row(&rows, 145064, 6), Some(3));
    for n in 6..23 {
        lib.entry(&item(145064)).mark_watched(n);
    }
    assert!(!watched(&rows[3], &lib));
    assert_eq!(next(&rows, 2, &lib), Some(3));
    lib.entry(&item(145064)).mark_watched(23);
    assert!(watched(&rows[3], &lib));
    assert!(!watched(&rows[0], &lib));
    assert_eq!(lib.entries[&145064].progress, 0);
    assert_eq!(next(&rows, 2, &lib), Some(4));
    g.titles.retain(|t| t.anime.id != 131573);
    assert!(g.missing_parts(None));
    assert_eq!(next(&g.order(true, None), 0, &lib), None);
    let mut g = populated(101922);
    g.titles.retain(|t| t.anime.id != TRAIN_FILM);
    assert!(!g.missing_parts(None));
    assert_eq!(next(&g.order(true, None), 0, &lib), Some(1));
    g.titles.retain(|t| t.anime.id != TRAIN_TV);
    assert!(g.missing_parts(None));
    assert_eq!(next(&g.order(true, None), 0, &lib), None);
}

#[test]
fn recaps_versions_branches_and_unaired_steps_are_not_required_twice() {
    let mut lib = Library::default();
    let g = populated(30);
    let rows = g.order(true, None);
    assert_eq!(rows[1].number, rows[2].number);
    lib.entry(&item(32)).status = "COMPLETED".into();
    assert_eq!(next(&rows, 0, &lib), None);
    assert!(!completed(&lib, 30));
    assert!(story_for(2759).unwrap().iter().all(|p| p.id != 30));
    assert!(story_for(1575).unwrap().iter().all(|p| p.id != 97880));
    let mut g = populated(17074);
    let rows = g.order(true, None);
    let i = current_row(&rows, 17074, 10).unwrap();
    assert!(!rows[i + 1].is_main());
    assert_eq!(next(&rows, i, &lib), Some(i + 2));
    g.titles
        .iter_mut()
        .find(|t| t.anime.id == 17074)
        .unwrap()
        .anime
        .next_episode = 17;
    assert_eq!(next(&g.order(true, None), i, &lib), None);
    let mut g = populated(21827);
    g.titles.retain(|t| t.anime.id != 101432);
    assert!(!g.missing_parts(None));
    assert_eq!(next(&g.order(true, None), 0, &lib), Some(1));
}

#[test]
fn guide_sorts_by_air_date_rejects_unrelated_or_filtered_titles_and_stops_at_cycles() {
    assert_eq!(variables(&[5], true), json!({"ids": [5]}));
    assert_eq!(
        variables(&[5], false),
        json!({"ids": [5], "adult": false, "excluded": ["Ecchi"]})
    );
    let mut first = node(5, 2021, 3, 21);
    let mut special = node(9, 2021, 3, 22);
    special["format"] = json!("SPECIAL");
    let mut recap = node(2, 2021, 5, 5);
    recap["format"] = json!("MOVIE");
    let mut book = node(10, 2020, 2, 15);
    book["type"] = json!("MANGA");
    let mut adult = node(11, 2020, 2, 15);
    adult["isAdult"] = json!(true);
    let mut excluded = node(12, 2020, 2, 15);
    excluded["genres"] = json!(["Ecchi"]);
    first["relations"] = json!({"edges":[
        {"relationType":"SUMMARY","node":recap},
        {"relationType":"SEQUEL","node":node(3,2021,5,1)},
        {"relationType":"PREQUEL","node":node(1,2021,3,20)},
        {"relationType":"SIDE_STORY","node":special},
        {"relationType":"CHARACTER","node":node(4,2010,1,1)},
        {"relationType":"ALTERNATIVE","node":node(6,0,0,0)},
        {"relationType":"SIDE_STORY","node":book},
        {"relationType":"SIDE_STORY","node":adult},
        {"relationType":"SIDE_STORY","node":excluded},
    ]});
    let response = media(vec![first]);
    assert_eq!(parse_page(response.clone(), true).unwrap().len(), 8);
    let mut guide = Guide::new(&item(5), false);
    guide.apply(&[5], parse_page(response, false).unwrap());
    let ids = |g: &Guide| {
        g.order(false, None)
            .iter()
            .map(|s| s.anime.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&guide), [1, 5, 9, 3, 2, 6]);
    assert_eq!(guide.titles[2].role, Role::Side);
    assert_eq!(guide.titles[4].role, Role::Recap);
    assert_eq!(guide.titles[5].role, Role::Alternate);
    assert_eq!(guide.queue, [3, 1]);
    let mut last = node(3, 2021, 5, 1);
    last["relations"] = json!({"edges":[{"relationType":"PREQUEL","node":node(5,2021,3,21)}]});
    guide.apply(
        &[1, 3],
        parse_page(media(vec![last, node(1, 2021, 3, 20)]), false).unwrap(),
    );
    assert_eq!(ids(&guide), [1, 5, 9, 3, 2, 6]);
    assert!(!guide.has_more());
    assert!(parse_page(json!({"errors":[{"message":"retry"}]}), false).is_err());
    assert!(parse_page(media(vec![]), true).is_err());
    assert!(parse_page(media(vec![]), false).unwrap().is_empty());
    assert!(parse_page(json!({"errors":[{}],"data":{"Page":{"media":[]}}}), false).is_err());
}

#[test]
fn mugen_train_is_one_story_step_and_two_separate_list_entries() {
    let mut anime = item(101922);
    anime.related = vec![
        ("SEQUEL".into(), item(142329)),
        ("SIDE_STORY".into(), item(4300)),
        ("SEQUEL".into(), item(TRAIN_TV)),
        ("SEQUEL".into(), item(TRAIN_FILM)),
    ];
    let guide = Guide::new(&anime, false);
    assert!(guide.queue.len() <= PAGE);
    assert_eq!(guide.order(false, None).len(), 5);
    let rows = guide.order(true, None);
    assert_eq!(
        rows.iter().map(|s| s.anime.id).collect::<Vec<_>>(),
        [101922, TRAIN_FILM, TRAIN_TV, 142329]
    );
    assert_eq!(rows[1].number, rows[2].number);
    let mut lib = Library::default();
    assert_eq!(next(&rows, 0, &lib), Some(1));
    assert_eq!(next(&rows, 1, &lib), Some(3));
    assert_eq!(next(&rows, 2, &lib), Some(3));
    for id in [TRAIN_FILM, TRAIN_TV] {
        lib.entries.clear();
        lib.entry(&item(id)).status = "COMPLETED".into();
        assert_eq!(next(&rows, 0, &lib), Some(3));
        assert_eq!(lib.entries.len(), 1);
        assert_eq!(completed(&lib, TRAIN_FILM), id == TRAIN_FILM);
        assert_eq!(completed(&lib, TRAIN_TV), id == TRAIN_TV);
    }
    assert!(story_for(999999).is_none());
}

#[test]
fn story_order_is_limited_to_verified_entries_and_excludes_titan_recaps() {
    let mut ids = HashSet::new();
    for &series in STORIES {
        let anchor = series
            .iter()
            .find(|p| story_for(p.id) == Some(series))
            .unwrap();
        let mut guide = Guide::new(&item(anchor.id), false);
        let mut seen = HashSet::new();
        for &part in series {
            if seen.insert(part.id) {
                if ids.insert(part.id) {
                    assert_eq!(story_for(part.id), Some(series));
                } else {
                    assert!(matches!(part.id, 10087 | 11741));
                    assert_eq!(paths_for(series), paths_for(story_for(part.id).unwrap()));
                }
            }
            assert!(part.last == 0 || part.first > 0 && part.first <= part.last);
            guide.add(Title::local(&item(part.id), Role::Main));
        }
        let mut requested = seen.clone();
        for (_, path) in guide.paths() {
            requested.extend(path.iter().map(|p| p.id));
        }
        assert_eq!(guide.queue.len(), requested.len());
        assert!(guide.queue.iter().all(|id| requested.contains(id)));
        assert!(guide.queue.len() <= 4 * PAGE);
        assert_eq!(guide.order(false, None).len(), seen.len());
        let rows = guide.order(true, None);
        assert_eq!(rows.len(), series.len());
        for (i, row) in rows.iter().enumerate() {
            assert!(row.number > 0);
            let part = row.part.unwrap();
            assert_eq!(part.optional, !row.is_main());
            assert_eq!(current_row(&rows, part.id, part.first.max(1)), Some(i));
            if part.alternate {
                assert_eq!(rows[i - 1].number, row.number);
            }
        }
        for id in seen {
            let mut spans: Vec<_> = series.iter().filter(|p| p.id == id).collect();
            if spans.len() > 1 {
                spans.sort_by_key(|p| p.first);
                assert_eq!(spans[0].first, 1);
                for pair in spans.windows(2) {
                    assert_eq!(pair[0].last + 1, pair[1].first, "Gap or overlap in {id}");
                }
            }
        }
    }
    let mut guide = Guide::new(&item(16498), false);
    for id in [20691, 20692, 100465, 119113, 20958] {
        guide.add(Title::local(&item(id), Role::Main));
    }
    guide.sort();
    let rows = guide.order(false, None);
    assert_eq!(rows.iter().filter(|s| s.role == Role::Recap).count(), 4);
    assert_eq!(
        rows[next(&rows, 0, &Library::default()).unwrap()].anime.id,
        20958
    );
    assert_eq!(guide.order(true, None).len(), 2);
    assert!(Guide::new(&item(20691), false).has_more());
    let position = |id| SLIME.iter().position(|part| part.id == id).unwrap();
    assert!(position(161802) < position(108511));
    assert!(position(139498) < position(156822));
    assert!(position(182206) < position(182205));
}

#[test]
fn a_story_menu_keeps_parallel_timelines_separate() {
    for root in [
        10087, 11741, 356, 19603, 20791, 1575, 97880, 30, 2759, 14719, 190327,
    ] {
        let mut guide = Guide::new(&item(root), false);
        for id in guide.queue.clone() {
            guide.add(Title::local(&item(id), Role::Main));
        }
        let default = guide.default_path().unwrap();
        let release = guide.order(false, None).len();
        for (index, (_, path)) in guide.paths().iter().enumerate() {
            let rows = guide.order(true, Some(index));
            assert!(!guide.missing_parts(Some(index)));
            assert_eq!(
                rows.iter().map(|r| r.anime.id).collect::<Vec<_>>(),
                path.iter().map(|p| p.id).collect::<Vec<_>>()
            );
            assert_eq!(guide.order(false, Some(index)).len(), release);
            if index == default {
                assert!(current_row(&rows, root, 1).is_some());
            } else if !matches!(root, 10087 | 11741) {
                assert!(current_row(&rows, root, 1).is_none());
            }
            if matches!(root, 10087 | 11741) {
                assert_eq!(
                    rows[next(&rows, 1, &Library::default()).unwrap()].anime.id,
                    [356, 19603, 20791][index]
                );
            }
        }
    }
}

#[test]
fn version_and_range_clicks_open_details_without_changing_list_entries() {
    use egui::{Event, Modifiers, PointerButton, Pos2, Shape};
    let root = tempfile::tempdir().unwrap();
    let mut app = App::initial(
        root.path().to_owned(),
        File::create(root.path().join("test.lock")).unwrap(),
        Library::default(),
        crate::library::Profiles::read(root.path()).unwrap(),
        0,
    );
    let mut anime = item(101922);
    anime.related = [TRAIN_FILM, TRAIN_TV, 142329, 145139]
        .into_iter()
        .map(|id| ("SEQUEL".into(), item(id)))
        .collect();
    let ctx = Context::default();
    chrome::fonts(&ctx);
    app.lib.private = true;
    app.lib.show_adult = false;
    app.lib.spoiler_protection = true;
    app.select(anime.clone());
    let mut guide = Guide::new(&anime, false);
    guide.queue.clear();
    for t in &mut guide.titles {
        t.anime.cover = "test".into();
        let image = egui::ColorImage::filled([4, 6], Color32::WHITE);
        let texture = ctx.load_texture(t.anime.id.to_string(), image, Default::default());
        app.covers.insert(t.anime.id, (texture.clone(), u64::MAX));
        app.covers
            .insert(t.anime.id | (1u64 << 62), (texture, u64::MAX));
    }
    app.watch_order = View {
        key: Some((anime.id, true, false)),
        guide: Arc::new(guide),
        ..Default::default()
    };
    let draw = |app: &mut App, width, events| {
        let anime = app.selected.as_deref().unwrap().clone();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 650.))),
            events,
            ..Default::default()
        };
        let mut labels = HashMap::new();
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.order_link(ui, &anime));
            if let Some(dialog) = app.dialog {
                app.show_dialog(ctx, dialog);
            }
        });
        for shape in output.shapes {
            if let Shape::Text(t) = shape.shape {
                let r = Rect::from_min_size(t.pos, t.galley.size());
                if shape.clip_rect.intersects(r) {
                    labels.insert(t.galley.text().to_owned(), r);
                }
            }
        }
        labels
    };
    let click = |app: &mut App, pos| {
        for pressed in [true, false] {
            draw(
                app,
                760.,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    };
    // Opening the guide must not add rows or move the page behind it.
    let open = |app: &mut App| {
        draw(app, 760., vec![]);
        let labels = draw(app, 760., vec![]);
        assert!(!labels.contains_key("Release order"));
        click(app, labels["Watch order"].center());
        draw(app, 760., vec![]);
        assert_eq!(app.dialog, Some(Dialog::WatchOrder));
    };
    let outside = Pos2::new(8., 320.);
    open(&mut app);
    click(&mut app, outside);
    assert_eq!(app.dialog, None);
    open(&mut app);
    let bounds = ctx.memory(|m| {
        m.area_rect(egui::Id::new(("dialog", Dialog::WatchOrder)))
            .unwrap()
    });
    click(&mut app, bounds.right_top() + vec2(-39., 36.));
    assert_eq!(app.dialog, None);
    open(&mut app);
    draw(
        &mut app,
        760.,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(app.dialog, None);
    open(&mut app);
    for width in [270., 390., 760.] {
        draw(&mut app, width, vec![]);
        let labels = draw(&mut app, width, vec![]);
        assert!(labels["Part 112151"].top() < labels["Part 129874"].top());
        assert!(!labels.contains_key("Next"));
        assert!(labels["Current"].right() < width);
    }
    assert_ne!(app.covers[&anime.id].1, u64::MAX);
    for id in [TRAIN_TV, 142329] {
        assert_eq!(app.covers[&id].1, u64::MAX);
        assert_eq!(app.covers[&(id | 1u64 << 62)].1, u64::MAX);
    }
    assert!(app.pending.is_empty());
    let labels = draw(&mut app, 760., vec![]);
    assert!(app.dialog == Some(Dialog::WatchOrder));
    assert!(!labels.contains_key("or"));
    click(&mut app, labels["Story order"].center());
    assert!(app.watch_order.story);
    let labels = draw(&mut app, 760., vec![]);
    assert!(labels["or"].top() > labels["Part 112151"].bottom());
    assert!(labels["or"].bottom() < labels["Part 129874"].top());
    click(&mut app, labels["Part 129874"].center());
    assert_eq!(app.selected.as_ref().unwrap().id, TRAIN_TV);
    assert!(app.dialog.is_none());
    assert!(app.lib.entries.is_empty() && !app.dirty && app.playing.is_none());

    // A later range of the current entry needs its own click target and history.
    let mut violet = item(21827);
    violet.episodes = 13;
    app.select(violet);
    app.watch_order = View {
        key: Some((21827, true, false)),
        guide: Arc::new(populated(21827)),
        story: true,
        ..Default::default()
    };
    app.open_dialog(Dialog::WatchOrder);
    app.remember_page();
    draw(&mut app, 760., vec![]);
    let labels = draw(&mut app, 760., vec![]);
    let after = labels
        .iter()
        .find(|(s, _)| s.contains("5–13"))
        .unwrap()
        .1
        .center();
    click(&mut app, after);
    assert_eq!(app.selected.as_ref().unwrap().id, 21827);
    assert_eq!(app.watch_order.target, Some(5));
    assert_eq!(app.episode_data.scroll_to, Some(5));
    assert!(app.dialog.is_none());
    app.remember_page();
    assert!(app.visit(&ctx, false));
    assert!(app.dialog == Some(Dialog::WatchOrder) && app.watch_order.story);
    assert_eq!(app.watch_order.target, None);
    app.dialog = None;
    assert!(app.visit(&ctx, true));
    assert_eq!(app.watch_order.target, Some(5));
    assert!(app.lib.entries.is_empty() && !app.dirty && app.playing.is_none());

    // A timeline with only three entries should not reserve all seven slots.
    app.select(item(10087));
    let mut fate = Guide::new(&item(10087), false);
    for id in fate.queue.clone() {
        fate.add(Title::local(&item(id), Role::Main));
    }
    fate.queue.clear();
    app.watch_order = View {
        key: Some((10087, true, false)),
        guide: Arc::new(fate),
        story: true,
        ..Default::default()
    };
    open(&mut app);
    let labels = draw(&mut app, 760., vec![]);
    assert!(app.order_size(&ctx).y < 400.);
    click(&mut app, labels["Fate"].center());
    let options = draw(&mut app, 760., vec![]);
    assert!(options.contains_key("Unlimited Blade Works"));
    click(&mut app, outside);
    assert_eq!(app.dialog, Some(Dialog::WatchOrder));
    assert!(!egui::Popup::is_any_open(&ctx));
    click(&mut app, labels["Fate"].center());
    draw(&mut app, 760., vec![]);
    click(&mut app, options["Unlimited Blade Works"].center());
    let labels = draw(&mut app, 760., vec![]);
    assert_eq!(app.watch_order.path, Some(1));
    assert!(labels.contains_key("Part 19603") && !labels.contains_key("Part 356"));
    assert_eq!(app.dialog, Some(Dialog::WatchOrder));
    click(&mut app, outside);
    assert_eq!(app.dialog, None);
    assert_eq!(app.selected.as_ref().unwrap().id, 10087);
    assert!(app.lib.entries.is_empty() && !app.dirty && app.playing.is_none());
}

#[test]
fn cached_metadata_can_be_loaded_on_a_worker_without_an_account_or_network() {
    let temp = tempfile::tempdir().unwrap();
    let cached = vec![
        Title::local(&item(5), Role::Main),
        Title::local(&item(3), Role::Side),
    ];
    catalog::cached(temp.path(), "order-v2-false-5", 86400, || Ok(cached)).unwrap();
    let mut view = View {
        guide: Arc::new(Guide::new(&item(5), false)),
        ..Default::default()
    };
    view.load(&Context::default(), temp.path().to_owned(), false, false);
    let start = Instant::now();
    while view.pending.is_some() {
        view.poll();
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::yield_now();
    }
    assert!(!view.failed && !view.guide.has_more());
    assert_eq!(view.guide.titles.len(), 2);
    view.reset();
    assert!(view.guide.titles.is_empty() && view.key.is_none());
}

#[test]
#[ignore = "Requires anonymous access to AniList metadata"]
fn all_story_ranges_fit_their_anilist_titles() {
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for &series in STORIES {
        for p in series {
            if seen.insert(p.id) {
                all.push(p.id);
            }
        }
    }
    // Use the production query and parser. Leave enough time between
    // requests to stay below AniList's reduced 30-request minute.
    for (i, ids) in all.chunks(PAGE).enumerate() {
        if i > 0 {
            thread::sleep(Duration::from_millis(3000));
        }
        let result = page(ids, true, None).unwrap();
        for &id in ids {
            let a = &result
                .iter()
                .find(|t| t.anime.id == id && t.role == Role::Main)
                .unwrap_or_else(|| panic!("Missing AniList title {id}"))
                .anime;
            let series = story_for(id).unwrap();
            let spans = series.iter().filter(|p| p.id == id);
            let last = spans.clone().max_by_key(|p| p.first).unwrap().last;
            if last > 0 && a.total_known {
                assert_eq!(last, a.episodes, "{} ({id})", a.title);
            }
            for p in spans {
                if p.first > 0 && a.row_count() > 0 {
                    assert!(p.first <= a.row_count(), "{} ({id})", a.title);
                }
            }
        }
    }
    println!(
        "Verified {} distinct AniList IDs in {} guides",
        seen.len(),
        STORIES.len()
    );
}

#[test]
#[ignore = "Requires anonymous access to AniList metadata"]
fn public_metadata_has_both_train_versions_and_bleach_films_and_specials() {
    let mut train = Guide::new(&item(101922), false);
    train.advance(false, None).unwrap();
    let story = train.order(true, None);
    assert_eq!(story[1].anime.id, TRAIN_FILM);
    assert_eq!(story[1].anime.format, "MOVIE");
    assert_eq!(story[2].anime.id, TRAIN_TV);
    assert_eq!(story[2].anime.episodes, 7);
    assert!(story.iter().any(|s| s.anime.id == 178788));
    let mut bleach = Guide::new(&item(edits::BLEACH), false);
    bleach.advance(false, None).unwrap();
    for (id, format) in [(834, "SPECIAL"), (1686, "MOVIE"), (116674, "TV")] {
        assert!(
            bleach
                .titles
                .iter()
                .any(|s| s.anime.id == id && s.anime.format == format)
        );
    }
    assert_eq!(bleach.order(true, None).len(), BLEACH.len());
    let mut titan = Guide::new(&item(16498), false);
    titan.advance(false, None).unwrap();
    assert_eq!(titan.order(true, None).len(), TITAN.len());
    assert!(
        titan
            .titles
            .iter()
            .any(|row| row.anime.id == 119113 && row.role == Role::Recap)
    );
    let mut slime = Guide::new(&item(101280), false);
    slime.advance(false, None).unwrap();
    assert_eq!(slime.order(true, None).len(), SLIME.len());
    assert_eq!(slime.order(true, None)[1].anime.id, 161802);
    let mut piece = Guide::new(&item(edits::ONE_PIECE), false);
    piece.advance(false, None).unwrap();
    assert!(
        piece
            .titles
            .iter()
            .any(|s| s.anime.id == 141902 && s.anime.format == "MOVIE")
    );
    assert!(
        piece
            .titles
            .iter()
            .all(|s| s.anime.format != "MUSIC" && !s.anime.adult)
    );
}
