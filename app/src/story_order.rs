//! Checked viewing sequences. Numbers always refer to the local AniList entry.
//! Keep alternate timelines separate even when they share a prequel.
use crate::edits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub id: u64,
    // Zero means the start or end of the full title, including ongoing series.
    pub first: u32,
    pub last: u32,
    pub note: &'static str,
    pub optional: bool,
    pub alternate: bool,
}

pub type Story = &'static [Part];

const fn title(id: u64) -> Part {
    Part {
        id,
        first: 0,
        last: 0,
        note: "",
        optional: false,
        alternate: false,
    }
}
const fn range(id: u64, first: u32, last: u32) -> Part {
    Part {
        first,
        last,
        ..title(id)
    }
}
const fn span(id: u64, first: u32, last: u32, text: &'static str) -> Part {
    Part {
        note: text,
        ..range(id, first, last)
    }
}
const fn note(id: u64, text: &'static str) -> Part {
    Part {
        note: text,
        ..title(id)
    }
}
const fn side(id: u64, text: &'static str) -> Part {
    Part {
        optional: true,
        ..note(id, text)
    }
}
const fn extra(id: u64, first: u32, last: u32, text: &'static str) -> Part {
    Part {
        optional: true,
        ..span(id, first, last, text)
    }
}
const fn version(id: u64, text: &'static str) -> Part {
    Part {
        alternate: true,
        ..note(id, text)
    }
}

pub const TRAIN_FILM: u64 = 112151;
pub const TRAIN_TV: u64 = 129874;
pub const DEMON_SLAYER: Story = &[
    title(101922),
    note(TRAIN_FILM, "Covers TV episodes 2–7"),
    version(TRAIN_TV, "7 episodes · New opening episode"),
    title(142329),
    title(145139),
    title(166240),
    title(178788),
    title(195200),
    title(195201),
];
pub const TITAN: Story = &[
    side(20811, "Levi prequel"),
    title(16498),
    side(18397, "Cadet years and Ilse’s Notebook"),
    title(20958),
    extra(99634, 1, 2, "Wall Sina, Goodbye"),
    title(99147),
    range(104578, 1, 6),
    extra(99634, 3, 3, "Lost in the Cruel World"),
    range(104578, 7, 10),
    title(110277),
    title(131681),
    title(146984),
    title(162314),
];
pub const SLIME: Story = &[
    title(101280),
    note(161802, "Between seasons 1 and 2"),
    title(108511),
    title(116742),
    side(139498, "After season 2"),
    title(156822),
    side(182206, "After season 3"),
    title(182205),
    title(217331),
    title(221468),
];
pub const BLEACH: Story = &[
    range(edits::BLEACH, 1, 109),
    side(1686, "Standalone film"),
    range(edits::BLEACH, 110, 125),
    side(2889, "Standalone film"),
    range(edits::BLEACH, 126, 215),
    side(4835, "Standalone film"),
    range(edits::BLEACH, 216, 299),
    side(8247, "After the episode 299 prologue"),
    range(edits::BLEACH, 300, 366),
    title(116674),
    title(159322),
    title(169755),
    title(185874),
];
const OP: u64 = edits::ONE_PIECE;
const ONE_PIECE: Story = &[
    range(OP, 1, 18),
    side(459, "After Syrup Village"),
    range(OP, 19, 53),
    side(460, "After Loguetown"),
    side(1094, "East Blue special"),
    range(OP, 54, 130),
    side(461, "Standalone film"),
    range(OP, 131, 138),
    side(462, "Standalone film"),
    range(OP, 139, 143),
    side(463, "Before Jaya"),
    range(OP, 144, 219),
    side(1238, "After Long Ring Long Land"),
    range(OP, 220, 224),
    side(464, "Standalone film"),
    range(OP, 225, 228),
    side(465, "Before Water 7"),
    range(OP, 229, 429),
    side(8740, "Strong World prequel"),
    side(4155, "After the episodes 426–429 tie-in"),
    side(9999, "Short film"),
    range(OP, 430, 516),
    side(20835, "During the two-year break"),
    range(OP, 517, 522),
    side(182469, "Another view of the reunion"),
    range(OP, 523, 578),
    side(16468, "Prelude to Film Z"),
    side(12859, "After Glorious Island"),
    range(OP, 579, 750),
    side(21831, "Prelude to Film Gold"),
    side(21880, "Film Gold prologue"),
    side(21335, "After Heart of Gold"),
    range(OP, 751, 896),
    side(105143, "After the episodes 895–896 tie-in"),
    range(OP, 897, 1085),
    side(141902, "After leaving Wano to avoid spoilers"),
    range(OP, 1086, 0),
];
const NARUTO: Story = &[
    range(20, 1, 101),
    side(442, "Standalone film"),
    range(20, 102, 160),
    side(936, "Standalone film"),
    range(20, 161, 196),
    side(2144, "Standalone film"),
    range(20, 197, 220),
    range(1735, 1, 32),
    side(2472, "Standalone film"),
    range(1735, 33, 71),
    side(4437, "Standalone film"),
    range(1735, 72, 126),
    side(6325, "Standalone film"),
    range(1735, 127, 143),
    side(8246, "Standalone film"),
    range(1735, 144, 196),
    side(10589, "Standalone film"),
    range(1735, 197, 311),
    side(13667, "Alternate story · Prologue in episode 311"),
    range(1735, 312, 493),
    note(16870, "Before the wedding arc"),
    range(1735, 494, 500),
    side(21579, "Also told in Boruto episode 18"),
    range(97938, 1, 52),
    side(21220, "Alternate version of Boruto episodes 53–66"),
    range(97938, 53, 293),
    title(165523),
];
const MY_HERO: Story = &[
    side(185736, "Vigilantes · Prequel"),
    side(195322, "Vigilantes · Season 2"),
    title(21459),
    title(21856),
    side(100723, "Before training camp"),
    range(100166, 1, 12),
    side(122349, "Before the license exam"),
    range(100166, 13, 25),
    title(104276),
    range(117193, 1, 13),
    side(108553, "Winter side story"),
    range(117193, 14, 25),
    side(126659, "During the internship"),
    title(139630),
    range(163139, 1, 5),
    side(168013, "Before the final battle"),
    range(163139, 6, 21),
    title(182896),
    note(204356, "Epilogue"),
];
const FAIRY_TAIL: Story = &[
    span(20626, 91, 100, "Fairy Tail Zero · Prequel"),
    range(6702, 1, 124),
    side(12049, "Standalone film"),
    range(6702, 125, 175),
    span(20626, 1, 90, "TV 176–265"),
    span(20626, 101, 102, "TV 276–277"),
    span(99749, 1, 7, "TV 278–284"),
    side(21191, "Before Alvarez"),
    span(99749, 8, 51, "TV 285–328"),
    title(139095),
];
const DRAGON_BALL: Story = &[
    title(223),
    range(813, 1, 288),
    note(170083, "After the Buu arc"),
    title(21175),
    title(101302),
    title(133898),
    span(813, 289, 291, "Ten-year epilogue"),
];
const BLACK_CLOVER: Story = &[
    range(97940, 1, 157),
    side(131680, "During the training break"),
    range(97940, 158, 170),
    title(195604),
    title(221654),
];
const GEASS_TV: Story = &[
    title(1575),
    side(8888, "Akito 1 · Between the TV seasons"),
    side(15197, "Akito 2"),
    side(15199, "Akito 3"),
    side(15201, "Akito 4"),
    side(21178, "Akito 5"),
    title(2904),
];
const GEASS_FILMS: Story = &[
    note(101811, "Film continuity · Part 1"),
    note(101812, "Film continuity · Part 2"),
    note(101813, "Film continuity · Part 3"),
    title(97880),
    title(126830),
];
const KUROKO: Story = &[
    range(11771, 1, 22),
    side(16916, "TV 22.5"),
    range(11771, 23, 25),
    range(16894, 1, 16),
    side(19669, "TV 41.5"),
    range(16894, 17, 25),
    title(20725),
    side(21235, "TV 75.5"),
    title(21377),
];
const STEINS_GATE: Story = &[
    range(9253, 1, 22),
    note(21624, "Episode 23β · Alternate timeline"),
    note(21127, "Continues episode 23β"),
    span(9253, 23, 24, "Original timeline"),
    side(10863, "After episode 24"),
    side(11577, "After the special"),
];
// Optional viewing breaks follow the Japanese broadcast, with a continuing
// case kept together. The first movie of 2027 has no checked TV position yet.
const CONAN: Story = &[
    range(235, 1, 54),
    side(779, "Film 1"),
    range(235, 55, 97),
    side(780, "Film 2"),
    range(235, 98, 140),
    side(781, "Film 3"),
    range(235, 141, 186),
    side(1363, "Film 4"),
    range(235, 187, 231),
    side(1364, "Film 5"),
    range(235, 232, 275),
    side(1365, "Film 6"),
    range(235, 276, 315),
    side(1366, "Film 7"),
    range(235, 316, 356),
    side(1367, "Film 8"),
    range(235, 357, 393),
    side(1505, "Film 9"),
    range(235, 394, 434),
    side(1506, "Film 10"),
    range(235, 435, 470),
    side(2171, "Film 11"),
    range(235, 471, 504),
    side(4447, "Film 12"),
    range(235, 505, 531),
    side(5460, "Film 13"),
    range(235, 532, 570),
    side(6467, "Film 14"),
    range(235, 571, 613),
    side(9963, "Film 15"),
    range(235, 614, 651),
    side(12117, "Film 16"),
    range(235, 652, 694),
    side(14735, "Film 17"),
    range(235, 695, 735),
    side(20546, "Film 18"),
    range(235, 736, 774),
    side(21646, "Film 19"),
    range(235, 775, 813),
    side(21470, "Film 20"),
    range(235, 814, 855),
    side(98222, "Film 21"),
    range(235, 856, 898),
    side(100653, "Film 22"),
    range(235, 899, 936),
    side(106206, "Film 23"),
    range(235, 937, 1002),
    side(113653, "Film 24"),
    range(235, 1003, 1039),
    side(142219, "Film 25"),
    range(235, 1040, 1080),
    side(156841, "Film 26"),
    range(235, 1081, 1120),
    side(169754, "Film 27"),
    range(235, 1121, 1159),
    side(185212, "Film 28"),
    range(235, 1160, 1197),
    side(198369, "Film 29"),
    range(235, 1198, 0),
];
const PSYCHO_PASS: Story = &[
    title(13601),
    title(20513),
    note(20514, "2116"),
    note(104382, "Case 2 · Looks back at 2112"),
    note(102649, "Case 1 · Winter 2117"),
    note(104990, "Case 3 · 2117"),
    note(153687, "2118 · Before season 3"),
    note(108307, "2120"),
    title(113917),
];
const JOJO: Story = &[
    note(14719, "Parts 1 and 2"),
    note(20474, "Part 3"),
    title(20799),
    note(21450, "Part 4"),
    side(21778, "Rohan side stories"),
    note(102883, "Part 5"),
    note(131942, "Part 6"),
    title(146722),
];
const STEEL_BALL_RUN: Story = &[
    note(190327, "Part 7 · Separate continuity"),
    title(210482),
    title(220622),
];
const GINTAMA: Story = &[
    title(918),
    title(9969),
    title(15417),
    side(15335, "Alternate future"),
    span(20996, 1, 34, "TV 266–299"),
    note(99714, "Earlier stories · TV 329–341"),
    span(20996, 35, 51, "TV 300–316"),
    note(97889, "TV 317–328"),
    title(100784),
    title(101925),
    note(126819, "Before The Very Final"),
    title(114129),
];
const TOKYO_GHOUL: Story = &[
    side(21132, "Arima prequel"),
    side(21326, "Tsukiyama prequel"),
    title(20605),
    title(20850),
    title(100240),
    title(102351),
];
const SINS: Story = &[
    title(20789),
    title(21385),
    title(99539),
    side(99540, "Standalone film"),
    title(108928),
    title(116752),
    title(128740),
    title(141352),
    title(162291),
    title(148862),
    title(176292),
];
const KONOSUBA: Story = &[
    side(150075, "Megumin prequel"),
    title(21202),
    side(21574, "Season 1 bonus"),
    title(21699),
    side(97996, "Season 2 bonus"),
    title(102976),
    title(136804),
    side(181244, "Season 3 bonus"),
    title(187924),
];
const MUSHOKU: Story = &[
    title(108465),
    range(127720, 1, 5),
    side(141534, "Alongside TV episode 16"),
    range(127720, 6, 12),
    title(146065),
    title(166873),
    title(178789),
    title(217434),
];
const EVANGELION: Story = &[
    range(30, 1, 24),
    span(30, 25, 26, "TV ending"),
    version(32, "Alternate ending to episodes 25–26"),
];
const REBUILD: Story = &[
    note(2759, "Rebuild · Separate continuity"),
    title(3784),
    title(3785),
    title(3786),
];
// These three adaptations tell different versions of the same war.
// Only the two parts of the prequel belong to all three routes.
const FATE: Story = &[
    note(10087, "Prequel · Ten years earlier"),
    title(11741),
    note(356, "Fate route"),
];
const BLADE_WORKS: Story = &[
    FATE[0],
    FATE[1],
    note(19603, "Unlimited Blade Works route"),
    title(20792),
    side(21318, "Alternate ending"),
];
const HEAVENS_FEEL: Story = &[
    FATE[0],
    FATE[1],
    note(20791, "Heaven’s Feel · Part 1"),
    title(21718),
    title(21719),
];
const GRAND_ORDER: Story = &[
    title(97815),
    note(103276, "Sixth Singularity · Part 1"),
    title(103277),
    note(110851, "Babylonia · Episode 0"),
    note(103275, "Seventh Singularity"),
    title(116756),
    side(100728, "Epilogue"),
];
// Keep the 26-episode numbering of the second season, including its three
// summaries. Owarimonogatari uses the 12-episode cut with a long premiere.
const MONOGATARI: Story = &[
    title(9260),
    title(21399),
    title(21400),
    span(21520, 1, 1, "Koyomi Stone"),
    title(15689),
    span(5081, 1, 2, "Hitagi Crab"),
    span(21520, 2, 2, "Koyomi Flower"),
    range(5081, 3, 15),
    range(21520, 3, 4),
    span(11597, 1, 7, "Karen Bee"),
    span(21520, 5, 5, "Koyomi Wind"),
    span(11597, 8, 11, "Tsukihi Phoenix"),
    span(17074, 7, 10, "Mayoi Jiangshi"),
    extra(17074, 11, 11, "Recap"),
    span(17074, 17, 20, "Shinobu Time"),
    span(17074, 1, 5, "Tsubasa Tiger"),
    extra(17074, 6, 6, "Recap"),
    span(21262, 7, 12, "Shinobu Mail"),
    range(21520, 6, 7),
    span(21262, 1, 6, "Ougi and Sodachi"),
    span(17074, 12, 15, "Nadeko Medusa"),
    extra(17074, 16, 16, "Recap"),
    range(21520, 8, 9),
    span(17074, 21, 26, "Hitagi End"),
    range(21520, 10, 10),
    title(20918),
    range(21520, 11, 12),
    title(21745),
    title(100815),
    title(20593),
];
const JUJUTSU_KAISEN: Story = &[
    range(145064, 1, 5),
    note(131573, "Prequel to season 1"),
    title(113415),
    range(145064, 6, 23),
    title(172463),
    title(209895),
];
const SWORD_ART_ONLINE: Story = &[
    range(11757, 1, 2),
    side(124140, "First floor retelling"),
    side(140999, "Fifth floor"),
    range(11757, 3, 25),
    side(20021, "Recap and new quest"),
    range(20594, 1, 14),
    side(100183, "GGO spin-off"),
    side(167141, "GGO spin-off · Season 2"),
    range(20594, 15, 24),
    title(21403),
    title(100182),
    title(108759),
    title(114308),
];
const RE_ZERO: Story = &[
    extra(100049, 2, 2, "The Frozen Bond · Prequel"),
    range(21355, 1, 11),
    extra(100049, 1, 1, "Memory Snow"),
    range(21355, 12, 25),
    title(108632),
    title(119661),
    title(163134),
    title(189046),
    title(219904),
];
const VIOLET_EVERGARDEN: Story = &[
    range(21827, 1, 4),
    side(101432, "Between episodes 4 and 5"),
    range(21827, 5, 13),
    side(109190, "Side story"),
    title(103047),
];
const OVERLORD: Story = &[
    title(20832),
    title(98437),
    title(101474),
    range(133844, 1, 7),
    note(133845, "Between episodes 7 and 8 of season 4"),
    range(133844, 8, 13),
];
const DR_STONE: Story = &[
    title(105333),
    title(113936),
    note(142876, "Leads into New World"),
    title(131518),
    title(162670),
    title(172019),
    title(189117),
    title(199221),
];
const MADE_IN_ABYSS: Story = &[
    title(97986),
    note(100643, "Continues the first season"),
    title(114745),
    title(160275),
    title(218721),
];
const BUNNY_GIRL: Story = &[
    title(101291),
    title(104157),
    title(154967),
    title(161474),
    title(171046),
    title(199340),
];
const HAIKYU: Story = &[
    title(20464),
    side(20884, "Nekoma side story"),
    title(20992),
    title(21698),
    note(111790, "Tokyo qualifiers"),
    title(106625),
    title(113538),
    title(153658),
    title(174871),
];
const MOB_PSYCHO: Story = &[
    title(21507),
    title(101338),
    side(109819, "After season 2"),
    title(140439),
];
const SPY_FAMILY: Story = &[
    title(140960),
    title(142838),
    title(158927),
    side(158928, "Standalone film after season 2"),
    title(177937),
    title(219714),
];
const CHAINSAW_MAN: Story = &[
    title(127230),
    note(171627, "Continues the TV series"),
    title(204429),
];
const KAGUYA: Story = &[
    title(101921),
    title(112641),
    title(125367),
    note(151384, "After Ultra Romantic"),
    title(194884),
    title(205081),
];
const EUPHONIUM: Story = &[
    title(20912),
    title(21460),
    side(100178, "Parallel story in year 2"),
    title(101992),
    title(150429),
    title(109731),
];
const MADOKA: Story = &[title(9756), title(11981), title(133007)];
const KAIJU: Story = &[
    title(153288),
    side(179999, "After season 1"),
    title(178754),
    title(204362),
];

pub const STORIES: &[Story] = &[
    DEMON_SLAYER,
    TITAN,
    SLIME,
    BLEACH,
    ONE_PIECE,
    NARUTO,
    MY_HERO,
    FAIRY_TAIL,
    DRAGON_BALL,
    BLACK_CLOVER,
    GEASS_TV,
    GEASS_FILMS,
    KUROKO,
    STEINS_GATE,
    CONAN,
    PSYCHO_PASS,
    JOJO,
    STEEL_BALL_RUN,
    GINTAMA,
    TOKYO_GHOUL,
    SINS,
    KONOSUBA,
    MUSHOKU,
    EVANGELION,
    REBUILD,
    FATE,
    BLADE_WORKS,
    HEAVENS_FEEL,
    GRAND_ORDER,
    MONOGATARI,
    JUJUTSU_KAISEN,
    SWORD_ART_ONLINE,
    RE_ZERO,
    VIOLET_EVERGARDEN,
    OVERLORD,
    DR_STONE,
    MADE_IN_ABYSS,
    BUNNY_GIRL,
    HAIKYU,
    MOB_PSYCHO,
    SPY_FAMILY,
    CHAINSAW_MAN,
    KAGUYA,
    EUPHONIUM,
    MADOKA,
    KAIJU,
];

pub fn story_for(id: u64) -> Option<Story> {
    STORIES
        .iter()
        .copied()
        .find(|parts| parts.iter().any(|p| p.id == id))
}

pub type Paths = &'static [(&'static str, Story)];

// Keep different continuities available from the same menu. Do not suggest a
// reboot, an alternate route, or a retelling as the next step of another one.
const PATHS: &[Paths] = &[
    &[
        ("Fate", FATE),
        ("Unlimited Blade Works", BLADE_WORKS),
        ("Heaven’s Feel", HEAVENS_FEEL),
    ],
    &[("TV series", GEASS_TV), ("Film timeline", GEASS_FILMS)],
    &[("TV series", EVANGELION), ("Rebuild films", REBUILD)],
    &[("Parts 1–6", JOJO), ("Steel Ball Run", STEEL_BALL_RUN)],
];

pub fn paths_for(series: Story) -> Paths {
    PATHS
        .iter()
        .copied()
        .find(|paths| paths.iter().any(|(_, path)| *path == series))
        .unwrap_or_default()
}
