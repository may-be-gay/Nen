use super::*;

fn app(root: &std::path::Path) -> App {
    App::initial(
        root.to_owned(),
        File::create(root.join("test.lock")).unwrap(),
        Library::default(),
        crate::library::Profiles::read(root).unwrap(),
        0,
    )
}

fn example() -> Anime {
    Anime {
        id: 1,
        title: "Example".into(),
        episodes: 2,
        format: "TV".into(),
        ..Default::default()
    }
}

#[test]
fn preparing_never_opens_source_selection_at_eof() {
    let root = tempfile::tempdir().unwrap();
    let mut app = app(root.path());
    let ctx = Context::default();
    app.lib.auto_next = false;
    app.lib.prepare_next = true;
    app.lib.manual_source = true;
    app.notice = "Playing Example".into();
    app.preparation.episode = Some((1, 2));
    app.playback_finished(&ctx, Item::Series(example(), 1));
    assert!(app.notice.is_empty() && app.dialog.is_none());
    assert!(app.preparation.episode.is_none());
    app.preparation_step(&ctx, Some(Step::Ready(1)));
    assert!(app.preparation.file.is_none());
    app.lib.auto_next = true;
    app.playback_finished(&ctx, Item::Series(example(), 2));
    assert!(app.dialog.is_none());
}

#[test]
fn buffer_ranges_never_overlap_or_read_past_eof() {
    let mib = 1024 * 1024;
    assert!(ranges(0).is_empty());
    assert_eq!(ranges(10 * mib), vec![(0, 10 * mib - 1)]);
    assert_eq!(
        ranges(20 * mib),
        vec![(0, 8 * mib - 1), (18 * mib, 20 * mib - 1)]
    );
}

#[test]
fn shuffled_batches_need_consistent_current_and_next_files() {
    let anime = Anime {
        title: "Example".into(),
        format: "TV".into(),
        episodes: 12,
        ..Default::default()
    };
    let mut files = vec![
        (0, "Example - 03.mkv".into()),
        (12, "Example - 02.mkv".into()),
    ];
    assert_eq!(batch_file(&anime, 2, 3, 12, &files), Some(0));
    assert_eq!(batch_file(&anime, 2, 3, 2, &files), None);
    assert_eq!(batch_file(&anime, 2, 1, 12, &files), None);
    assert_eq!(batch_file(&anime, 3, 4, 0, &files), None);
    files.push((7, "Example - 07.mkv".into()));
    assert_eq!(batch_file(&anime, 2, 7, 12, &files), Some(7));
    assert_eq!(batch_file(&anime, 3, 7, 12, &files), None);
    assert_eq!(batch_file(&anime, 0, 7, 12, &files), None);
    files.push((5, "Example - 03.mp4".into()));
    assert_eq!(batch_file(&anime, 2, 3, 12, &files), None);
}

#[test]
fn upcoming_or_unrelated_titles_are_never_prepared() {
    let mut anime = Anime {
        id: 1,
        episodes: 2,
        next_episode: 2,
        next_airing: u64::MAX,
        ..Default::default()
    };
    assert!(next_item(&Item::Series(anime.clone(), 1)).is_none());
    anime.next_airing = 1;
    assert!(next_item(&Item::Series(anime.clone(), 1)).is_some());
    anime.airing_status = "FINISHED".into();
    let sequel = Anime {
        id: 2,
        format: "TV_SHORT".into(),
        episodes: 6,
        ..Default::default()
    };
    anime.related.push(("SIDE_STORY".into(), sequel.clone()));
    assert!(next_item(&Item::Series(anime.clone(), 2)).is_none());
    anime.related.push(("SEQUEL".into(), sequel));
    let current = Item::Series(anime, 2);
    assert_eq!(next_item(&current).map(|(a, n)| (a.id, n)), Some((2, 1)));
}

#[test]
#[ignore = "requires target/rqbit.exe from build.ps1"]
fn prepare_then_promote_with_local_peer() {
    local_peer_transfer();
}

#[test]
#[ignore = "requires target/rqbit.exe and --test-threads=1 for the shared network policy"]
fn prepare_then_promote_with_bound_peer() {
    let ctx = Context::default();
    crate::network::use_loopback_adapter(
        &ctx,
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
    );
    assert!(crate::network::status().unwrap().is_some());
    local_peer_transfer();
    crate::network::initialize(&ctx, None);
}

// Build a synthetic release. Both swarm endpoints listen on loopback, with
// DHT, trackers and LAN peer discovery disabled. No external media is used.
fn local_peer_transfer() {
    use sha1::{Digest, Sha1};
    use std::net::TcpListener;
    const MIB: usize = 1024 * 1024;
    let root = tempfile::tempdir().unwrap();
    let first = vec![1u8; MIB];
    let next = vec![2u8; 20 * MIB];
    let pieces: Vec<_> = first
        .chunks(16384)
        .chain(next.chunks(16384))
        .flat_map(|p| Sha1::digest(p))
        .collect();
    let metadata = root.path().join("fixture.torrent");
    let release = |mut info: Vec<u8>, pieces: &[u8]| {
        info.extend_from_slice(pieces);
        info.push(b'e');
        fs::write(&metadata, [b"d4:info", &info[..], b"e"].concat()).unwrap();
        Sha1::digest(&info)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let hash = release(format!(
        "d5:filesld6:lengthi{}e4:pathl6:01.mkveed6:lengthi{}e4:pathl6:02.mkveee4:name4:pack12:piece lengthi16384e6:pieces{}:",
        first.len(),next.len(),pieces.len()
    ).into_bytes(), &pieces);

    let seed_root = root.path().join("seed");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let seed = Torrent::start_at(&seed_root, &hash, None, port).unwrap();
    let dir = seed.cache_path().join("pack");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("01.mkv"), &first).unwrap();
    fs::write(dir.join("02.mkv"), &next).unwrap();
    let client = Torrent::start(root.path(), &hash, None).unwrap();
    let add = |t: &Torrent, options: &str| {
        let endpoint = t.endpoint();
        let url = format!(
            "{}?overwrite=true{options}",
            endpoint.rsplit_once('/').unwrap().0
        );
        let raw = format!("@{}", metadata.display());
        fetch(
            &url,
            None,
            &[
                "--noproxy",
                "*",
                "--retry-connrefused",
                "--retry",
                "2",
                "--data-binary",
                &raw,
            ],
        )
        .unwrap();
    };
    let wait = |t: &Torrent| {
        for _ in 0..80 {
            if t.stats_request()().is_ok_and(|s| s["finished"] == true) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        panic!("Fixture peer did not finish")
    };
    add(&seed, "");
    wait(&seed);
    add(
        &client,
        &format!("&only_files=0&initial_peers=127.0.0.1:{port}"),
    );
    wait(&client);
    let current_dir = client.cache_path().to_owned();
    assert!(current_dir.join("pack/0.part").is_file());
    assert_eq!(client.stats_request()().unwrap()["file_progress"][1], 0);
    let upcoming = Torrent::start(root.path(), &hash, None).unwrap();
    let upcoming_dir = upcoming.cache_path().to_owned();
    assert_ne!(current_dir, upcoming_dir);
    let endpoint = upcoming.endpoint();
    add(
        &upcoming,
        &format!("&only_files=0&initial_peers=127.0.0.1:{port}"),
    );
    only_files(&endpoint, &[]).unwrap();
    warm(&endpoint, 1).unwrap();
    let stats = upcoming.stats_request()().unwrap();
    let read = stats["file_progress"][1].as_u64().unwrap();
    assert!(
        (10 * MIB as u64..next.len() as u64).contains(&read),
        "{stats}"
    );
    assert_eq!(stats["finished"], true);
    let files = details(&endpoint).unwrap();
    assert_eq!(files["files"][0]["included"], false);
    assert_eq!(files["files"][1]["included"], false);
    let mut app = app(root.path());
    app.lib.auto_next = true;
    app.lib.prepare_next = true;
    // Keep the fixture offline. A title lookup would also send an unrelated
    // Details message while this test waits for the second Ready message.
    app.lib
        .entry(&example())
        .episode_titles
        .insert(2, "Next chapter".into());
    app.torrent = Some(client);
    app.preparation.background = Some(upcoming);
    app.file_choice = Some(0);
    app.preparation.episode = Some((1, 2));
    app.preparation.file = Some(1);
    let ctx = Context::default();
    app.playback_finished(&ctx, Item::Series(example(), 1));
    assert!(!current_dir.exists());
    assert!(upcoming_dir.is_dir());
    let Msg::Ready(g, Ok(url)) = app.rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("The prepared worker was not promoted");
    };
    assert_eq!(g, app.generation);
    assert!(url == format!("{endpoint}/stream/1"));
    assert_eq!(app.file_choice, Some(1));
    assert_eq!(app.ep, 2);
    let client = app.torrent.as_ref().unwrap();
    wait(client);
    let files = details(&endpoint).unwrap();
    let destination = root.path().join("export.mkv");
    let transfer =
        super::super::video_save::Transfer::start(client, 1, &destination, next.len() as u64)
            .unwrap();
    transfer.finish().unwrap();
    assert_eq!(fs::read(&destination).unwrap(), next);
    assert!(
        super::super::video_save::Transfer::start(client, 1, &destination, next.len() as u64)
            .is_err()
    );
    let incomplete = root.path().join("incomplete.mkv");
    let truncated =
        super::super::video_save::Transfer::start(client, 1, &incomplete, next.len() as u64 + 1)
            .unwrap();
    assert!(truncated.finish().is_err());
    assert!(!incomplete.exists());
    assert_eq!(fs::read(&destination).unwrap(), next);
    assert_eq!(files["files"][0]["included"], false);
    assert_eq!(files["files"][1]["included"], true);
    assert_eq!(
        client.stats_request()().unwrap()["file_progress"][1],
        next.len()
    );

    // A second release has its own worker and no selected files until promotion.
    let pieces = &pieces[first.len() / 16384 * 20..];
    let hash = release(
        format!(
            "d6:lengthi{}e4:name6:02.mkv12:piece lengthi16384e6:pieces{}:",
            next.len(),
            pieces.len()
        )
        .into_bytes(),
        pieces,
    );
    let other = Torrent::start(root.path(), &hash, None).unwrap();
    let other_dir = other.cache_path().to_owned();
    let new_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let other_seed = Torrent::start_at(&seed_root, &hash, None, new_port).unwrap();
    fs::write(other_seed.cache_path().join("02.mkv"), &next).unwrap();
    add(&other_seed, "");
    wait(&other_seed);
    add(
        &other,
        &format!("&only_files=0&initial_peers=127.0.0.1:{new_port}"),
    );
    only_files(&other.endpoint(), &[]).unwrap();
    warm(&other.endpoint(), 0).unwrap();
    assert_eq!(
        details(&other.endpoint()).unwrap()["files"][0]["included"],
        false
    );
    let endpoint = other.endpoint();
    app.preparation.background = Some(other);
    app.preparation.episode = Some((1, 2));
    app.preparation.file = Some(0);
    app.playback_finished(&ctx, Item::Series(example(), 1));
    assert!(!upcoming_dir.exists());
    let Msg::Ready(_, Ok(url)) = app.rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("The separate worker was not promoted");
    };
    assert!(url == format!("{endpoint}/stream/0"));
    wait(app.torrent.as_ref().unwrap());
    let t = app.torrent.as_ref().unwrap();
    let saved = root.path().join("saved-after-back.mkv");
    let transfer =
        super::super::video_save::Transfer::start(t, 0, &saved, next.len() as u64).unwrap();
    app.cancel_source();
    assert!(other_dir.exists());
    transfer.finish().unwrap();
    assert!(!other_dir.exists());
    assert_eq!(fs::read(&saved).unwrap(), next);
    assert_eq!(fs::read(&destination).unwrap(), next);
    assert!(details(&endpoint).is_err());
}

// Kill the program without running Rust destructors. Verify the OS closes
// the helper's real scratch files before any startup scavenging can run.
#[test]
#[ignore = "requires the patched target/rqbit.exe"]
fn crash_releases_stream_files() {
    const ROOT: &str = "NEN_TEST_CRASH_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        let t = Torrent::start(&root, &"a".repeat(40), None).unwrap();
        let url = format!(
            "{}?overwrite=true&only_files=0",
            t.endpoint().rsplit_once('/').unwrap().0
        );
        let info = "d4:infod6:lengthi16384e4:name6:01.mkv12:piece lengthi16384e6:pieces20:01234567890123456789ee";
        fetch(
            &url,
            None,
            &[
                "--noproxy",
                "*",
                "--retry-connrefused",
                "--retry",
                "2",
                "--data-binary",
                info,
            ],
        )
        .unwrap();
        let part = t.cache_path().join("0.part");
        for _ in 0..100 {
            if part.is_file() {
                std::process::exit(0);
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("No scratch file was created");
    }
    let tmp = tempfile::tempdir().unwrap();
    let status = catalog::command(std::env::current_exe().unwrap())
        .env(ROOT, tmp.path())
        .args(["crash_releases_stream_files", "--ignored"])
        .status()
        .unwrap();
    assert!(status.success());
    let cache = tmp.path().join("stream-cache");
    let orphan = fs::read_dir(&cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    for _ in 0..100 {
        if !orphan.join("0.part").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(!orphan.join("0.part").exists());
    crate::stream_cache::Cleanup::startup(tmp.path()).run(tmp.path(), None);
    assert!(!orphan.exists());
}
