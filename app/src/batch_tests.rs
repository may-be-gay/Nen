use super::super::tests::app;
use super::*;

fn series(id: u64) -> Arc<Anime> {
    Arc::new(Anime {
        id,
        title: "Series. Test / Season 2".into(),
        format: "TV".into(),
        episodes: 120,
        ..Default::default()
    })
}

impl Batch {
    pub(in crate::app::video_save) fn wait_for_folder(&mut self) {
        let start = Instant::now();
        while self.scan.is_some() {
            self.check_folder();
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "Folder scan stalled"
            );
            thread::yield_now();
        }
    }
}

fn plan_for(app: &mut App, id: u64) -> Batch {
    app.open_batch(&app.repaint.clone(), &series(id));
    let mut batch = app.downloads.batch.take().unwrap();
    batch.wait_for_folder();
    batch
}

fn confirm(mut batch: Batch, app: &mut App) {
    batch.preview = Some(batch.plan(app));
    batch.queue(app);
}

#[test]
fn season_includes_every_aired_episode_in_order_and_skips_saved_queued_and_filler() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.lib.download_folder = Some(dest.path().into());
    app.descending = true;
    app.hide_filler = true;
    let a = series(17);
    app.episode_data.rows.insert(
        4,
        crate::episodes::Episode {
            number: 4,
            title: String::new(),
            filler: true,
            thumbnail: String::new(),
        },
    );
    let path = dest.path().join("series. TEST Season 2 - 01.MKV");
    fs::write(&path, b"already saved").unwrap();
    fs::write(dest.path().join("Series. Test Season 2 - 02.srt"), b"subs").unwrap();
    app.download_episode(&a, 3);
    app.downloads.queue[0].phase = Phase::Paused;
    let mut batch = plan_for(&mut app, a.id);
    let preview = batch.plan(&app).unwrap();
    assert_eq!((preview.saved, preview.queued, preview.filler), (1, 1, 1));
    assert_eq!(preview.files.len(), 117);
    assert_eq!(preview.files[0].0, "Series. Test Season 2 - 02");
    batch.preview = Some(Ok(preview));
    batch.queue(&mut app);
    assert!(app.transfer.is_none());
    let numbers = app.downloads.queue.iter().skip(1).map(|job| {
        let (anime, n) = job.episode.as_ref().unwrap();
        assert_eq!(anime.id, 17);
        assert_eq!(job.destination.parent(), Some(dest.path()));
        assert!(matches!(job.phase, Phase::Queued));
        assert_eq!(job.allow_search, Some(true));
        *n
    });
    assert!(numbers.eq(std::iter::once(2).chain(5..=120)));
    let repeat = plan_for(&mut app, 17).plan(&app).unwrap();
    assert!(repeat.files.is_empty());
    assert_eq!(repeat.queued, 118);
    assert_eq!(fs::read(path).unwrap(), b"already saved");
}

#[test]
fn limits_the_range_and_never_requests_an_unreleased_episode() {
    let mut a = (*series(42)).clone();
    a.airing_status = "NOT_YET_RELEASED".into();
    assert_eq!(aired_count(&a), 0);
    a.airing_status = "RELEASING".into();
    a.next_episode = 32;
    a.next_airing = u64::MAX;
    assert_eq!(aired_count(&a), 31);
    a.next_airing = 1;
    assert_eq!(aired_count(&a), 32);
    a.next_episode = 0;
    a.last_airing = Some((9, 1));
    assert_eq!(aired_count(&a), 9);
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.open_batch(&app.repaint.clone(), &Arc::new(a));
    let mut batch = app.downloads.batch.take().unwrap();
    for (start, end) in [
        ("0", "2"),
        ("1", "10"),
        ("9", "4"),
        ("", "9"),
        ("x", "4"),
        ("1", ""),
    ] {
        let Selection::Season { first, last, .. } = &mut batch.selection else {
            panic!()
        };
        *first = start.into();
        *last = end.into();
        assert!(batch.plan(&app).is_err());
    }
    let Selection::Season { first, last, .. } = &mut batch.selection else {
        panic!()
    };
    *first = "04".into();
    *last = "6".into();
    assert_eq!(batch.plan(&app).unwrap().files.len(), 3);
    confirm(batch, &mut app);
    assert!(!app.unfinished_downloads(), "no destination selected");
}

#[test]
fn manual_sources_and_reported_files_are_respected_and_override_is_local() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let a = series(11);
    app.lib.manual_source = true;
    app.lib.download_folder = Some(dest.path().into());
    app.lib.report_wrong(a.id, 1, "wrong");
    let sources = &mut app.lib.entry(&a).sources;
    sources.insert(1, ("wrong".into(), None, 0));
    sources.insert(2, ("ok".into(), None, 1));
    let mut batch = plan_for(&mut app, a.id);
    let preview = batch.plan(&app).unwrap();
    assert_eq!(preview.missing, 119);
    assert!(matches!(
        preview.files.as_slice(),
        [(_, Episode::Regular(2))]
    ));
    let Selection::Season { automatic, .. } = &mut batch.selection else {
        panic!()
    };
    *automatic = true;
    confirm(batch, &mut app);
    assert!(app.lib.manual_source);
    assert_eq!(app.downloads.queue.len(), 120);
    assert!(
        app.downloads
            .queue
            .iter()
            .all(|t| t.allow_search == Some(true))
    );
}

#[test]
fn every_arc_stays_in_editor_order_and_keeps_its_selected_release() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.edition.shown = true;
    app.descending = true;
    let mut partial = false;
    for id in [edits::ONE_PIECE, edits::BLEACH] {
        let mut batch = plan_for(&mut app, id);
        assert!(batch.plan(&app).unwrap().files.is_empty());
        let mut total = 0;
        for arc in edits::arcs(id) {
            let rows = edits::arc_rows(id, Some(arc));
            let available = source_options(id, arc);
            assert!(!available.is_empty());
            total += rows.len();
            for (source, label) in available {
                batch.selection = Selection::Arc {
                    arc: Some(arc),
                    source,
                };
                let preview = batch.plan(&app).unwrap();
                assert!(!preview.files.is_empty());
                assert_eq!(preview.files.len() + preview.missing, rows.len());
                if preview.missing > 0 {
                    partial = true;
                    assert!(label.contains(&format!("{} of {}", preview.files.len(), rows.len())));
                }
                let actual = preview.files.iter().map(|(name, file)| {
                    let Episode::Edit(f) = file else { panic!() };
                    assert_eq!((f.series, f.source, f.edit.arc.as_str()), (id, source, arc));
                    assert_eq!(name, &f.name());
                    f.edit.id.as_str()
                });
                assert!(
                    actual.eq(rows
                        .iter()
                        .filter(|e| if source == edition::RELEASE {
                            e.release.is_some()
                        } else {
                            e.sources.get(source).is_some()
                        })
                        .map(|e| e.id.as_str()))
                );
            }
        }
        assert_eq!(total, edits::catalog(id).len());
    }
    assert!(partial);
}

#[test]
fn folder_and_edit_version_are_shared_with_single_downloads() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let id = edits::ONE_PIECE;
    app.edition.shown = true;
    app.edition.arc = Some("Romance Dawn");
    app.lib.download_folder = Some(dest.path().into());
    let first = &edits::catalog(id)[0];
    app.download_edit(id, first, edition::RELEASE);
    app.download_edit(id, first, 0);
    let file = EditFile::new(id, &edits::catalog(id)[1], edition::RELEASE).unwrap();
    fs::write(dest.path().join(file.name()), b"video").unwrap();
    let batch = plan_for(&mut app, id);
    let p = batch.plan(&app).unwrap();
    assert_eq!((p.queued, p.saved, p.files.len()), (1, 1, 2));
    confirm(batch, &mut app);
    assert_eq!(app.downloads.queue.len(), 4);
    assert!(
        app.downloads
            .queue
            .iter()
            .all(|job| job.destination.parent() == Some(dest.path()))
    );
    assert!(
        app.downloads
            .queue
            .iter()
            .skip(2)
            .all(|j| j.edit.unwrap().source == edition::RELEASE)
    );
    app.lib.download_folder = Some(tmp.path().into());
    assert!(app.default_download_folder().is_none());
    assert!(plan_for(&mut app, id).plan(&app).is_err());
    app.lib.download_folder = Some(dest.path().join("missing"));
    assert!(plan_for(&mut app, id).plan(&app).is_err());
}

#[test]
fn complete_arc_writes_the_correct_files_and_only_quits_after_the_last_save() {
    use std::io::{BufRead, Write};
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let ctx = app.repaint.clone();
    app.lib.exit_after_downloads = true;
    app.edition.shown = true;
    app.edition.arc = Some("Substitute Soul Reaper");
    let id = edits::BLEACH;
    let mut batch = plan_for(&mut app, id);
    batch.start(&ctx, dest.path().into(), tmp.path());
    let started = Instant::now();
    batch.wait_for_folder();
    batch.remember = true;
    confirm(batch, &mut app);
    assert_eq!(app.default_download_folder().as_deref(), Some(dest.path()));
    assert!(app.dirty);
    let rows = edits::arc_rows(id, app.edition.arc);
    assert_eq!(app.downloads.queue.len(), rows.len());
    assert!(rows.len() > 2);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    for (index, job) in app.downloads.queue.iter_mut().enumerate() {
        job.resolved = Some(format!("http://{addr}/{index}.mp4"));
        let file = job.edit.unwrap();
        assert_eq!(file.edit.id, rows[index].id);
        assert_eq!(file.source, 0);
    }
    let server = thread::spawn(move || {
        for n in 0..rows.len() {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = io::BufReader::new(&stream).lines();
            assert!(
                reader
                    .next()
                    .unwrap()
                    .unwrap()
                    .starts_with(&format!("GET /{n}.mp4 "))
            );
            for line in reader {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(stream,"HTTP/1.1 206 Partial Content\r\nContent-Length: 8192\r\nContent-Range: bytes 0-8191/8192\r\nConnection: close\r\n\r\n").unwrap();
            stream.write_all(b"\0\0\0 ftyp").unwrap();
            stream.write_all(&vec![n as u8; 8184]).unwrap();
        }
    });
    while app.unfinished_downloads() {
        assert!(!app.closing.quit_pending);
        app.transfer_tick(&ctx);
        for job in &app.downloads.queue {
            if let Phase::Failed(msg) = &job.phase {
                panic!("{msg}")
            }
        }
        assert!(started.elapsed() < Duration::from_secs(15));
        thread::sleep(Duration::from_millis(2));
    }
    server.join().unwrap();
    assert!(app.closing.finished && app.closing.quit_pending);
    assert_eq!(app.lib.saved_downloads.len(), rows.len());
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), rows.len());
    for (index, edit) in rows.iter().enumerate() {
        let path = dest.path().join(EditFile::new(id, edit, 0).unwrap().name());
        let bytes = fs::read(path).unwrap();
        assert_eq!(bytes.len(), 8192);
        assert!(bytes[8..].iter().all(|&b| b == index as u8));
    }
    let second = plan_for(&mut app, id).plan(&app).unwrap();
    assert!(second.files.is_empty());
    assert_eq!(second.saved, rows.len());
    assert!(
        app.lib.entries.is_empty(),
        "downloading must not change watch history"
    );
}

#[test]
fn disappearing_folder_stops_the_batch_without_opening_more_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    app.lib.download_folder = Some(dest.path().into());
    app.lib.exit_after_downloads = true;
    let plan = plan_for(&mut app, 12);
    confirm(plan, &mut app);
    app.downloads.queue[3].phase = Phase::Paused;
    let other = tempfile::tempdir().unwrap();
    app.enqueue(Transfer::queued(
        other.path().join("other.mkv"),
        None,
        false,
    ));
    dest.close().unwrap();
    app.transfer_tick(&app.repaint.clone());
    assert!(app.transfer.is_none() && !app.closing.quit_pending);
    assert_eq!(app.downloads.queue.len(), 121);
    assert!(matches!(app.downloads.queue[120].phase, Phase::Queued));
    for (i, task) in app.downloads.queue.iter().take(120).enumerate() {
        assert_eq!(task.episode.as_ref().unwrap().1, i as u32 + 1);
        if i == 3 {
            assert!(matches!(task.phase, Phase::Paused));
        } else {
            assert!(matches!(&task.phase,Phase::Failed(msg) if msg==MISSING_FOLDER));
        }
    }
}

#[test]
fn a_new_video_or_player_request_cannot_duplicate_a_pending_episode() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let a = series(31);
    app.lib.download_folder = Some(dest.path().into());
    let plan = plan_for(&mut app, a.id);
    confirm(plan, &mut app);
    let path = dest
        .path()
        .join(clean_name(&a.title, 1))
        .with_added_extension("Mp4");
    app.enqueue(Transfer::queued(path.clone(), Some((a.clone(), 1)), false));
    assert_eq!(app.downloads.queue.len(), 120);
    fs::write(&path, b"saved in another window").unwrap();
    app.transfer_tick(&app.repaint.clone());
    assert!(matches!(&app.downloads.queue.back().unwrap().phase,Phase::Failed(e) if e==EXISTS));
    assert!(app.transfer.is_none());
    app.downloads.queue.clear();
    app.download_episode(&a, 1);
    assert_eq!(app.notice, EXISTS);
    assert!(app.downloads.queue.is_empty());
    assert_eq!(fs::read(path).unwrap(), b"saved in another window");
}

#[test]
fn late_metadata_updates_the_count_without_replacing_a_custom_range() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app(tmp.path());
    let mut a = (*series(37)).clone();
    a.airing_status = "RELEASING".into();
    a.total_known = true;
    assert!(!app.offers_batch(&a));
    a.next_episode = 10;
    a.next_airing = u64::MAX;
    assert!(app.offers_batch(&a));
    app.hide_filler = true;
    app.open_batch(&app.repaint.clone(), &Arc::new(a.clone()));
    let mut batch = app.downloads.batch.take().unwrap();
    let p = batch.plan(&app).unwrap();
    assert_eq!(p.files.len(), 9);
    batch.preview = Some(Ok(p));
    app.downloads.batch = Some(batch);
    a.next_episode = 12;
    app.selected = Some(Arc::new(a.clone()));
    app.receive_episodes(
        a.id,
        vec![crate::episodes::Episode {
            number: 3,
            title: "Filler".into(),
            filler: true,
            thumbnail: String::new(),
        }],
    );
    let mut batch = app.downloads.batch.take().unwrap();
    assert!(batch.preview.is_none());
    assert_eq!(batch.plan(&app).unwrap().files.len(), 10);
    let Selection::Season { last, .. } = &mut batch.selection else {
        panic!()
    };
    *last = "6".into();
    app.downloads.batch = Some(batch);
    a.next_episode = 13;
    app.selected = Some(Arc::new(a));
    app.refresh_batch();
    let p = app.downloads.batch.as_ref().unwrap().plan(&app).unwrap();
    assert_eq!((p.filler, p.files.len()), (1, 5));
}
