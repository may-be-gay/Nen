#[test]
fn watch_order_original_arcs_keep_numbers_for_sort_filler_back_and_batch() {
    let mut screen = Screen::new();
    let dir = tempfile::tempdir().unwrap();
    screen.app.lib.download_folder = Some(dir.path().to_owned());
    screen.app.lib.spoiler_protection = false;
    screen.app.episode_data.rows.insert(
        7,
        crate::episodes::Episode {
            number: 7,
            title: "An optional episode".into(),
            filler: true,
            thumbnail: String::new(),
        },
    );
    screen.settle();
    screen.click(screen.label("All arcs").center(), PointerButton::Primary);
    screen.click(
        screen.label("4–8 · Orange Town").center(),
        PointerButton::Primary,
    );
    assert_eq!(screen.app.watch_order.arc, Some(4));
    assert!(screen.label("04").top() < screen.label("08").top());
    assert!(
        !screen
            .labels
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "03" | "09" | "Load more"))
    );
    screen.click(screen.label("Ascending").center(), PointerButton::Primary);
    screen.click(screen.label("Hide filler").center(), PointerButton::Primary);
    assert!(screen.label("08").top() < screen.label("04").top());
    assert!(!screen.labels.iter().any(|(s, _)| s == "07"));
    assert!(!screen.app.lib.skip_filler.contains(&21));
    assert!(!screen.has("Skip filler automatically"));
    screen.click(
        screen.label("Download arc").center(),
        PointerButton::Primary,
    );
    screen.wait_for_plan();
    screen.label("Download 4 episodes");
    screen.key(Key::Escape);
    assert!(!screen.app.unfinished_downloads());
    screen.app.remember_page();
    screen.app.select(Anime {
        id: 269,
        title: "Bleach".into(),
        ..Default::default()
    });
    assert_eq!(screen.app.watch_order.arc, None);
    screen.app.remember_page();
    assert!(screen.app.visit(&screen.ctx, false));
    assert_eq!(screen.app.watch_order.arc, Some(4));
    assert!(screen.app.hide_filler && screen.app.descending);
    assert!(screen.app.lib.entries.is_empty());
}

#[test]
fn watch_order_original_arc_controls_fit_both_edition_names_and_compact_layouts() {
    let mut screen = Screen::new();
    for (id, name) in [(21, "One Pace"), (269, "Concentrated Bleach")] {
        let mut anime = screen.app.selected.as_deref().unwrap().clone();
        anime.id = id;
        screen.app.select(anime);
        screen.app.episode_data.requested = true;
        screen.app.descending = true;
        screen.app.episode_data.rows.insert(
            2,
            crate::episodes::Episode {
                number: 2,
                title: "A filler".into(),
                filler: true,
                thumbnail: String::new(),
            },
        );
        for width in [
            270., 320., 354., 355., 396., 480., 489., 490., 500., 509., 510., 604., 614., 615.,
            705., 815., 929., 930., 980., 1139., 1140., 1462.,
        ] {
            screen.frame_with_width(vec![], width);
            let labels = [
                "Episodes",
                "Original",
                name,
                "All arcs",
                "Descending",
                "Download season",
                "Hide filler",
            ];
            assert!(!screen.has("Skip filler automatically"));
            for (i, &title) in labels.iter().enumerate() {
                let r = screen.label(title);
                assert!(
                    r.left() >= 243. && r.right() <= 243. + width,
                    "{width} {title} {r:?}"
                );
                for &other in &labels[0..i] {
                    assert!(
                        !r.intersects(screen.label(other)),
                        "{width} {title} overlaps {other}"
                    );
                }
            }
            let arcs = screen.label("All arcs");
            let sort = screen.label("Descending");
            assert!(arcs.right() < sort.left() && (arcs.center().y - sort.center().y).abs() < 2.);
            if width >= 355. {
                let filter = screen.label("Hide filler");
                assert!((filter.center().y - sort.center().y).abs() < 2.);
            }
            let tabs = [screen.label("Original"), screen.label(name)];
            if (490.0..930.0).contains(&width) {
                let heading = screen.label("Episodes");
                assert!((tabs[0].center().y - heading.center().y).abs() < 3.);
                assert!(
                    sort.center().y - tabs[0].center().y >= 41.,
                    "width {width}, tabs {tabs:?}, sort {sort:?}"
                );
            }
            screen.app.edition.shown = true;
            screen.frame_with_width(vec![], width);
            assert_eq!(
                tabs,
                [screen.label("Original"), screen.label(name)],
                "width {width}"
            );
            screen.app.edition.shown = false;
        }
    }
}

#[test]
fn watch_order_explicit_tv_jump_clears_an_unrelated_arc() {
    let mut screen = Screen::new();
    screen.app.watch_order.arc = Some(9);
    screen.app.episode_data.scroll_to = Some(2);
    screen.settle();
    screen.label("All arcs");
    screen.label("02");
    assert_eq!(screen.app.watch_order.arc, None);
}

#[test]
fn watch_order_future_arc_never_offers_a_whole_series_download() {
    let mut screen = Screen::new();
    let mut anime = screen.app.selected.as_deref().cloned().unwrap();
    anime.next_episode = 1156;
    anime.next_airing = u64::MAX;
    anime.episodes = 1155;
    screen.app.select(anime);
    screen.app.lib.spoiler_protection = true;
    screen.app.watch_order.arc = Some(1156);
    screen.app.episode_data.requested = true;
    screen.settle();
    screen.label("Episode 1156");
    assert!(screen.labels.iter().any(|(s, _)| s.starts_with("Upcoming")));
    assert!(
        !screen
            .labels
            .iter()
            .any(|(s, _)| s.starts_with("Download ") || s.contains("Elbaph"))
    );
    screen.frame_with_width(vec![], 270.);
    let sort = screen.label("Ascending");
    assert!(sort.left() >= 243. && sort.right() <= 513.);
    let title = screen.app.selected.clone().unwrap();
    screen.app.open_batch(&screen.ctx, &title);
    assert!(screen.app.dialog.is_none() && !screen.app.unfinished_downloads());
}

#[test]
fn watch_order_all_filler_arcs_remain_reachable() {
    let mut screen = Screen::new();
    screen.app.watch_order.arc = Some(895);
    screen.app.hide_filler = true;
    for n in 895..=896 {
        screen.app.episode_data.rows.insert(
            n,
            crate::episodes::Episode {
                number: n,
                title: format!("Side story {n}"),
                filler: true,
                thumbnail: String::new(),
            },
        );
    }
    screen.settle();
    screen.label("All episodes in this arc are hidden by the filler filter.");
    screen.click(screen.label("Show filler").center(), PointerButton::Primary);
    assert!(screen.label("895").top() < screen.label("896").top());
    assert!(!screen.labels.iter().any(|(s, _)| s == "894" || s == "897"));
}
