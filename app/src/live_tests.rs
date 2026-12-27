#[test]
#[ignore = "uses public catalog and release services"]
fn finds_one_piece_and_episode_948() {
    let rows = crate::catalog::catalog("One Piece", 1, false).unwrap();
    let anime = rows.iter().find(|a| a.id == 21).unwrap();
    assert_eq!(anime.mal, 21);
    let temp = tempfile::tempdir().unwrap();
    let eps = crate::episodes::page(temp.path(), 21, 10).unwrap();
    assert!(eps.iter().any(|e| e.number == 948 && !e.title.is_empty()));
    let releases = crate::catalog::releases("One Piece 948").unwrap();
    assert!(
        releases
            .iter()
            .any(|r| r.download_id.is_some() && crate::catalog::valid_hash(&r.hash))
    );
}

#[test]
#[ignore = "reads the public AniList catalog"]
fn search_suggestions_and_browse_filters() {
    use crate::catalog::*;
    assert!(catalog("", 1, false).unwrap().len() >= 9);
    let rows = suggestions("attack on titan", false).unwrap();
    assert!(rows.iter().any(|a| a.id == 16498));
    let (genres, tags) = filter_options().unwrap();
    assert!(genres.iter().any(|s| s == "Action") && !tags.is_empty());
    let filter = Filters {
        genre: "Action".into(),
        year: "2013".into(),
        ..Default::default()
    };
    let rows = filtered("", 1, &filter).unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|a| a.year == 2013 && a.genres.iter().any(|g| g == "Action"))
    );
}

#[test]
#[ignore = "checks public torrent file lists against AniList without starting video downloads"]
fn mixed_season_manifests() {
    use crate::catalog::{fetch, parse, sources};
    use serde_json::{Value, json};
    // Independent zero-based file positions in these releases. Gaps include
    // short specials, openings, other shows, and non-video files.
    let packs = [
        (
            2200438,
            "9d6b2d3b70a734a885c3129761963a8e29d9de09",
            vec![
                // 23 and 24 also have creditless versions. 24.5 is a recap.
                (101280, (0..22).chain([23, 25]).collect()),
                (106509, (27..32).collect()),
            ],
        ),
        (
            2150602,
            "d795b2eb922106ab146e00b5104f3ea47da85529",
            vec![
                (101280, (2..26).collect()),
                (108511, (31..43).collect()),
                (116742, (43..55).collect()),
                (156822, (59..83).collect()),
                (116741, (106..118).collect()),
                (139498, vec![0]),
                (182206, vec![1]),
            ],
        ),
        (
            2122896,
            "d58f937170a63a7fb4604519cdaf1f1372d7c8f2",
            vec![
                (16498, (28..53).collect()),
                (20958, (57..69).collect()),
                (99147, (71..83).collect()),
                (104578, (83..93).collect()),
                (110277, (97..113).collect()),
                (131681, (113..125).collect()),
            ],
        ),
        (
            1966977,
            "e1fac6bcdcc1b2999dcd55ad7410deb51fe18688",
            vec![
                (20832, (0..13).collect()),
                (98437, (13..26).collect()),
                (101474, (26..39).collect()),
                (133844, (39..52).collect()),
                (133845, vec![52]),
            ],
        ),
        (
            2192955,
            "588b20875d7e408562c8a773d4bcc8aef3b69d28",
            vec![
                (21202, (12..23).filter(|i| *i != 20).collect()),
                (21699, (23..33).collect()),
                (136804, (35..46).collect()),
            ],
        ),
        (
            2164389,
            "095bd5b1fd91656e63da3523262ef056d93e6ac9",
            vec![
                (113415, (191..=260).step_by(3).collect()),
                (145064, (415..=481).step_by(3).collect()),
                (131573, vec![2]),
            ],
        ),
    ];
    let ids: Vec<u64> = packs
        .iter()
        .flat_map(|(_, _, v)| v.iter().map(|(id, _)| *id))
        .collect();

    let query = "query($ids:[Int]){Page(perPage:50){media(type:ANIME,id_in:$ids){
        id title{english romaji native} synonyms episodes format
        relations{edges{relationType node{id type title{english romaji} format episodes}}}
    }}}";
    let data = fetch(
        "https://graphql.anilist.co",
        Some(json!({"query":query,"variables":{"ids":ids}})),
        &[],
    )
    .unwrap();
    let response: Value = serde_json::from_slice(&data).unwrap();
    let rows = response["data"]["Page"]["media"].as_array().unwrap();
    let anime = |id| rows.iter().filter_map(parse).find(|a| a.id == id).unwrap();
    let root = tempfile::tempdir().unwrap();
    let manifest = |id, hash| {
        let t = crate::playback::Torrent::start(root.path(), hash, Some(id)).unwrap();
        (0..3)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(250));
                t.files_request()().ok()
            })
            .expect("Could not retrieve release metadata")
    };
    let oad = manifest(1807755, "2403a425af0f05c78307a16144c9a0a65bbf0bd7");
    let a = anime(101280);
    let special = anime(106509);
    for ep in 1..=5 {
        assert_eq!(
            sources::saved_file(&a, ep, &oad, ep as usize - 1),
            (None, true)
        );
        assert_eq!(
            sources::room_file(&special, ep, &oad),
            Some(ep as usize - 1)
        );
    }
    println!("{} (106509): 5 / 5 matched", special.title);
    let mut failures = vec![];
    let mut checked = 5;
    for (download, hash, shows) in packs {
        let files = manifest(download, hash);
        for (id, indices) in shows {
            let a = anime(id);
            assert_eq!(a.episodes as usize, indices.len(), "{}", a.title);
            let before = failures.len();
            for (k, expected) in indices.iter().enumerate() {
                let ep = k as u32 + 1;
                let actual = sources::room_file(&a, ep, &files);
                if actual != Some(*expected) {
                    failures.push((id, ep, *expected, actual));
                }
                checked += 1;
            }
            println!(
                "{} ({}): {} / {} matched",
                a.title,
                id,
                indices.len() - (failures.len() - before),
                indices.len()
            );
        }
    }
    println!("Checked {checked} files");
    assert!(
        failures.is_empty(),
        "{:?}",
        &failures[..failures.len().min(8)]
    );
}

#[test]
#[ignore = "requires build.ps1, live AniList, Nyaa and read-only torrent manifests"]
fn automatic_sources() {
    use crate::catalog::{by_id, sources};
    let root = tempfile::tempdir().unwrap();
    for (id, ep) in [
        (21, 1),
        (21, 948),
        (101280, 2),
        (101280, 24),
        (16498, 3),
        (131681, 1),
        (210482, 1),
        (114745, 1),
        (21519, 1),
        (127690, 3),
    ] {
        let anime = by_id(id, false).unwrap();
        let q = sources::query(&anime, ep);
        let list = sources::search(anime.clone(), ep, &q, "jpn", false, "all").unwrap();
        let selected = list
            .iter()
            .filter(|r| r.usable(&[1080, 720, 480]) && r.download_id.is_some())
            .take(4)
            .find_map(|r| {
                let torrent = crate::playback::Torrent::start(root.path(), &r.hash, r.download_id)
                    .expect("Run build.ps1 before the live metadata test");
                let files = (0..3).find_map(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    torrent.files_request()().ok()
                })?;
                let i = r.target.as_ref()?.file(&files)?;
                let file = files.iter().find(|(n, _)| *n == i)?;
                println!("{q}: index {i} {}", file.1);
                assert_eq!(sources::room_file(&anime, ep, &files), Some(i), "{q}");
                Some(i)
            });
        assert!(selected.is_some(), "No matching manifest file for {q}");
    }
}

#[test]
#[ignore = "reads AniList, AniFillerPedia and Kitsu episode metadata"]
fn series_details_and_filler() {
    let root = tempfile::tempdir().unwrap();
    let (a, rows) = crate::catalog::details(21, false).unwrap();
    assert_eq!(a.id, 21);
    assert_eq!(a.mal, 21);
    assert!(a.episodes >= 948 && !a.description.is_empty());
    let mut episodes = crate::episodes::State::default();
    episodes.merge(rows);
    episodes.labels = crate::episodes::labels(root.path(), a.id, a.mal).unwrap();
    assert!(episodes.labels.has_filler());
    assert!(!episodes.labels.needs_mapping);
    assert_eq!(episodes.badge(1, None, false), "");
    episodes.merge(crate::episodes::thumbnails(root.path(), a.mal, 1).unwrap());
    let first = &episodes.rows[&1];
    assert!(!first.title.is_empty() && first.thumbnail.starts_with("https://"));
    println!(
        "{} episode 1, {}. {} episode titles loaded.",
        a.title,
        first.title,
        episodes.rows.len()
    );
}
