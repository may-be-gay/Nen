//! Original TV episode numbers. These are independent of edit credits, filler
//! labels and any offset used to map a third-party guide.
//! One Piece uses the Crunchyroll arc ranges and one-piece.com/story.
//! Bleach follows the 16 TV groups at aniplex.co.jp/bleach/dvd.
use super::*;
use egui::{FontId, vec2};

// Each entry starts one episode after the preceding range. The last expands
// with the catalog on a continuing series. Keep broadcast interruptions
// separate so every episode appears exactly once.
const ONE_PIECE: &[(u32, &str)] = &[
    (1, "Romance Dawn"),
    (4, "Orange Town"),
    (9, "Syrup Village"),
    (19, "Baratie"),
    (31, "Arlong Park"),
    (46, "Buggy Side Story"),
    (48, "Loguetown"),
    (54, "Warship Island"),
    (62, "Reverse Mountain"),
    (64, "Whisky Peak"),
    (68, "Koby and Helmeppo"),
    (70, "Little Garden"),
    (78, "Drum Island"),
    (92, "Alabasta"),
    (131, "Post-Alabasta"),
    (136, "Goat Island"),
    (139, "Ruluka Island"),
    (144, "Jaya"),
    (153, "Skypiea"),
    (196, "G-8"),
    (207, "Long Ring Long Land"),
    (220, "Ocean’s Dream"),
    (225, "Foxy’s Return"),
    (227, "Water 7"),
    (264, "Enies Lobby"),
    (313, "Post-Enies Lobby"),
    (326, "Ice Hunter"),
    (337, "Thriller Bark"),
    (382, "Spa Island"),
    (385, "Sabaody Archipelago"),
    (406, "Boss Luffy"),
    (408, "Amazon Lily"),
    (422, "Impel Down 1"),
    (426, "Little East Blue"),
    (430, "Impel Down 2"),
    (457, "Marineford"),
    (490, "Post-War"),
    (517, "Return to Sabaody"),
    (523, "Fish-Man Island"),
    (575, "Z’s Ambition"),
    (579, "Punk Hazard"),
    (626, "Caesar Retrieval"),
    (629, "Dressrosa"),
    (747, "Silver Mine"),
    (751, "Zou"),
    (780, "Marine Rookie"),
    (783, "Whole Cake Island"),
    (878, "Reverie"),
    (890, "Wano 1"),
    (895, "Carbonic King"),
    (897, "Wano 2"),
    (907, "Romance Dawn Special"),
    (908, "Wano 3"),
    (1029, "Uta’s Past"),
    (1031, "Wano 3 continued"),
    (1089, "Egghead Island"),
    (1156, "Elbaph"),
];

const BLEACH: &[(u32, &str)] = &[
    (1, "Substitute Soul Reaper"),
    (21, "Soul Society Infiltration"),
    (42, "Soul Society Rescue"),
    (64, "Bount"),
    (92, "Bount Invasion"),
    (110, "Arrancar Arrival"),
    (132, "Hueco Mundo"),
    (152, "Arrancar Battles"),
    (168, "The New Captain"),
    (190, "Arrancar vs. Soul Reapers"),
    (206, "Turn Back the Pendulum"),
    (213, "Battle of Karakura"),
    (230, "Zanpakuto Rebellion"),
    (266, "Fall of the Arrancar"),
    (317, "Gotei 13 Invasion"),
    (343, "Lost Substitute Soul Reaper"),
];

fn ranges(id: u64, count: u32) -> impl Iterator<Item = (u32, u32, &'static str)> {
    let (arcs, count) = match id {
        edits::ONE_PIECE => (ONE_PIECE, count),
        edits::BLEACH => (BLEACH, count.min(366)),
        _ => (&[][..], 0),
    };
    arcs.iter()
        .enumerate()
        .take_while(move |(_, (first, _))| *first <= count)
        .map(move |(i, &(first, name))| {
            let last = arcs.get(i + 1).map_or(count, |next| count.min(next.0 - 1));
            (first, last, name)
        })
}

#[derive(Default)]
pub(super) struct Picker {
    key: (u64, u32, u32),
    choices: Vec<(Option<u32>, String)>,
}

impl Picker {
    fn update(&mut self, id: u64, count: u32, reveal: u32) {
        if self.key == (id, count, reveal) {
            return;
        }
        self.key = (id, count, reveal);
        self.choices.clear();
        self.choices.push((None, "All arcs".into()));
        for (first, last, name) in ranges(id, count) {
            let mut label = if first == last {
                format!("Episode {first}")
            } else {
                format!("{first}–{last}")
            };
            if first <= reveal {
                label.push_str(" · ");
                label.push_str(name);
            }
            self.choices.push((Some(first), label));
        }
    }
}

impl App {
    pub(in crate::app) fn tv_arc_bounds(&self, a: &Anime) -> Option<(u32, u32)> {
        let start = self.watch_order.arc?;
        ranges(a.id, a.row_count().min(100_000))
            .find(|&(first, _, _)| first == start)
            .map(|(first, last, _)| (first, last))
    }

    pub(in crate::app) fn tv_arc_selector(&mut self, ui: &mut Ui, a: &Anime, reserve: f32) {
        let reveal = if self.lib.spoiler_protection && !completed(&self.lib, a.id) {
            self.lib
                .entries
                .get(&a.id)
                .map_or(1, |e| e.progress.saturating_add(1))
        } else {
            u32::MAX
        };
        let view = &mut self.watch_order;
        view.picker.update(a.id, a.row_count().min(100_000), reveal);
        let choices = &view.picker.choices;
        let selected = choices
            .iter()
            .find(|(n, _)| *n == view.arc)
            .map_or("All arcs", |(_, name)| name.as_str());
        ui.allocate_ui_with_layout(
            vec2((ui.available_width() - reserve).clamp(90., 215.), 36.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                if let Some(arc) = chrome::select_value(
                    ui,
                    "TV arc",
                    selected,
                    FontId::proportional(12.),
                    36.,
                    choices.iter().map(|(n, label)| (*n, label.as_str())),
                    view.arc,
                ) {
                    view.arc = arc;
                    self.episode_data.scroll_to = None;
                    self.episodes_open = true;
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_broadcast_numbers_are_contiguous_and_never_cross_series() {
        for (id, last) in [(edits::ONE_PIECE, 1180), (edits::BLEACH, 366)] {
            let numbers = ranges(id, last).flat_map(|(lo, hi, _)| lo..=hi);
            assert!(numbers.eq(1..=last));
            assert!(ranges(id, 0).next().is_none());
        }
        assert!(ranges(116674, 13).next().is_none());
        assert_eq!(ranges(edits::BLEACH, 400).last().unwrap().1, 366);
        assert_eq!(
            ranges(edits::ONE_PIECE, 1029).last(),
            Some((1029, 1029, "Uta’s Past"))
        );
        assert_eq!(
            ranges(edits::ONE_PIECE, 1180).last(),
            Some((1156, 1180, "Elbaph"))
        );
    }

    #[test]
    fn future_arcs_keep_their_ranges_when_spoilers_are_hidden() {
        let mut picker = Picker::default();
        picker.update(edits::ONE_PIECE, 1180, u32::MAX);
        assert!(picker.choices[2].1.contains("Orange Town"));
        picker.update(edits::ONE_PIECE, 1180, 3);
        assert_eq!(picker.choices[1].1, "1–3 · Romance Dawn");
        assert_eq!(picker.choices[2].1, "4–8");
        assert_eq!(picker.choices.last().unwrap().1, "1156–1180");
        picker.update(edits::BLEACH, 366, 42);
        assert_eq!(picker.choices[3].1, "42–63 · Soul Society Rescue");
        assert_eq!(picker.choices[4].1, "64–91");
    }
}
