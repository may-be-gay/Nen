//! Isolated local stand-ins for tests/player_smoke.py --sources.
//! This module is excluded from normal builds and all release builds.
use super::*;

const CURRENT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "cccccccccccccccccccccccccccccccccccccccc";

impl App {
    pub(super) fn fixture_active(&self) -> bool {
        std::env::var_os("NEN_RUST_DATA").is_some()
            && std::env::var("NEN_TEST_SERIES").as_deref() == Ok("1")
    }

    pub(super) fn start_fixture(&mut self) {
        let anime = Anime {
            title: "Nen playback test".into(),
            episodes: 1,
            format: "TV".into(),
            ..Default::default()
        };
        self.select(anime.clone());
        self.file_choice = Some(0);
        self.play(
            Item::Series(anime, 1),
            self.root.join("Nen playback test.mkv").as_os_str(),
        );
    }

    // PrintWindow cannot capture the OpenGL surface on a private desktop.
    pub(super) fn capture_picker(&self, ctx: &Context) {
        let filename = match self.source_view {
            dialogs::SourceView::Releases => "picker.png",
            dialogs::SourceView::Failed(_) => "failed.png",
            _ => return,
        };
        let key = egui::Id::new(("capture", self.generation, filename));
        let started = ctx.data_mut(|data| *data.get_temp_mut_or_insert_with(key, Instant::now));
        if started.elapsed() < Duration::from_millis(150) {
            ctx.request_repaint_after(Duration::from_millis(40));
            return;
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|ev| match ev {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let pixels: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            image::save_buffer(
                self.root.join(filename),
                &pixels,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
        } else if !self.root.join(filename).exists() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
    }

    pub(super) fn fixture_releases(&mut self) {
        self.results_rel = [
            (
                CURRENT,
                "[Test] Nen playback test - 01 [1080p] [Dual Audio]",
                72,
            ),
            (
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "[Studio] Nen playback test - 01 [1080p]",
                8,
            ),
            (OTHER, "Nen playback test S01E01 [720p] [Japanese]", 1),
        ]
        .into_iter()
        .map(|(hash, title, seeds)| Release {
            provider: "Nyaa",
            title: title.into(),
            hash: hash.into(),
            seeds,
            size: "1.2 GiB".into(),
            audio: catalog::sources::Audio::parse(title),
            download_id: None,
            target: self
                .selected
                .as_deref()
                .map(|a| catalog::sources::room_target(a, 1)),
        })
        .collect();
        self.lib.source_policy(0, 1).filter(&mut self.results_rel);
        self.matched_releases = self.results_rel.len();
        self.show_releases();
    }

    pub(super) fn choose_fixture(&mut self, hash: &str) {
        let (choice, name) = match hash {
            CURRENT => (0, "Nen playback test.mkv"),
            OTHER => (1, "Other source.mkv"),
            _ => (2, "Missing source.mkv"),
        };
        self.file_choice = Some(choice);
        self.generation += 1;
        let path = self.root.join(name).to_string_lossy().into_owned();
        let result = if self.auto_source && choice == 2 {
            Err("Fixture source unavailable".into())
        } else {
            Ok(path)
        };
        let _ = self.tx.send(Msg::Ready(self.generation, result));
        self.repaint.request_repaint();
    }

    pub(super) fn fixture_hash(&self, file: Option<usize>) -> &'static str {
        if file == Some(1) { OTHER } else { CURRENT }
    }
}
