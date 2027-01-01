use super::*;
use crate::options::Choices;
use egui::{Key, Modifiers, Rect, RichText, vec2};

// Each hit points into a real settings page. Search never edits a copy of a value.
type Hit = (&'static str, &'static str, &'static str, &'static str);
const INDEX: &[Hit] = &[
    (
        "App",
        "Appearance",
        "theme light dark system colour",
        "appearance",
    ),
    (
        "App",
        "Network interface",
        "vpn ip address binding proxy adapter",
        "network",
    ),
    (
        "App",
        "Automatic updates",
        "download installation version",
        "update",
    ),
    ("App", "Show NSFW content", "adult mature", "adult"),
    (
        "App",
        "Share activity on Discord",
        "show watching presence",
        "discord",
    ),
    ("App", "Compact view", "size density grid", "compact"),
    ("App", "Episode names", "show titles spoilers", "names"),
    (
        "App",
        "Hide comments",
        "discussion button anime episode",
        "comments",
    ),
    (
        "App",
        "Blur unwatched images",
        "thumbnails preview hide posters",
        "blur",
    ),
    (
        "App",
        "Spoiler protection",
        "hide names descriptions seasons",
        "spoilers",
    ),
    (
        "App",
        "Content notes",
        "advisories warnings before playback violence sexual content self-harm abuse substances",
        "advisory",
    ),
    ("App", "Phone remote", "pair control device mobile", "phone"),
    ("App", "Private session", "incognito history", "private"),
    (
        "App",
        "AniList and MyAnimeList links",
        "hide buttons mal",
        "links",
    ),
    (
        "App",
        "Update or uninstall Nen",
        "install version",
        "uninstall",
    ),
    (
        "Player",
        "Preferred audio",
        "dub language english japanese default voice",
        "audio",
    ),
    (
        "Player",
        "Choose sources manually",
        "automatic manual best picker",
        "choose",
    ),
    (
        "Player",
        "Preferred quality",
        "resolution 360p 480p 720p 1080p 1440p 2160p 4k",
        "quality",
    ),
    ("Player", "Autoplay next episode", "auto play", "auto"),
    (
        "Player",
        "Prepare next episode",
        "preload prefetch source",
        "prepare",
    ),
    (
        "Player",
        "Suggest the next season",
        "story order sequel offer",
        "story",
    ),
    (
        "Player",
        "Show extras after playback",
        "cast interview discussion",
        "extras",
    ),
    ("Player", "Skip intros", "opening op themes", "intro"),
    ("Player", "Skip outros", "ending ed credits themes", "outro"),
    ("Player", "Skip recaps", "summary", "recap"),
    (
        "Player",
        "Hide videos with 0 seeders",
        "sources torrents",
        "seeds",
    ),
    ("Player", "Show speed slider", "playback hide rate", "speed"),
    (
        "Player",
        "Night mode",
        "volume loud audio compression",
        "night",
    ),
    (
        "Player",
        "Audio description",
        "prefer audio description accessibility descriptive narration",
        "description",
    ),
    (
        "Player",
        "Maximum volume",
        "audio loud quiet limit gain boost percent",
        "volume",
    ),
    (
        "Player",
        "Arrow key seek",
        "interval skip seconds forward back",
        "seek",
    ),
    (
        "Player",
        "Rewind on resume",
        "seconds position start playback",
        "rewind",
    ),
    (
        "Player",
        "Remember settings per anime",
        "global playback preferences overrides",
        "scope",
    ),
    (
        "Player",
        "Recover stalled streams",
        "retry recovery buffering automatic sources",
        "recover",
    ),
    (
        "Player",
        "Source provider",
        "release filter tracker torrent",
        "provider",
    ),
    (
        "Player",
        "Release groups",
        "preferred excluded blocked sources",
        "groups",
    ),
    (
        "Player",
        "Wrong episode reports",
        "restore blocked source",
        "reports",
    ),
    (
        "Subtitles",
        "Preferred subtitle language",
        "subs default captions",
        "subtitle",
    ),
    (
        "Subtitles",
        "Remember subtitles by audio language",
        "dub pair tracks",
        "pair",
    ),
    (
        "Subtitles",
        "Prefer descriptive captions",
        "sdh hearing accessible",
        "sdh",
    ),
    ("Subtitles", "Show captions when muted", "silent", "mute"),
    ("Subtitles", "Show captions on replay", "rewind", "replay"),
    (
        "Subtitles",
        "Size and position",
        "font scale height vertical",
        "subsize",
    ),
    ("Subtitles", "Subtitle delay", "timing offset sync", "delay"),
    ("Subtitles", "Drop shadow", "style", "shadow"),
    ("Subtitles", "Colour and outline", "text border", "subcolor"),
    (
        "Subtitles",
        "Override file style",
        "ass custom typeface fonts embedded styles",
        "style",
    ),
    (
        "Account",
        "Profiles",
        "new rename create delete change user manage switch import avatar picture photo pfp",
        "profiles",
    ),
    (
        "Account",
        "Profile lock and guest session",
        "pin password private shared",
        "pin",
    ),
    (
        "Account",
        "End guest session",
        "leave exit close log out",
        "guest",
    ),
    (
        "Account",
        "Sync across devices",
        "profile sync import account anilist myanimelist link cloud",
        "profile_sync",
    ),
    (
        "Account",
        "Sync preview",
        "review changes compare conflict linked lists",
        "sync",
    ),
    (
        "Account",
        "AniList",
        "anime lists tracking connect sign in login sync disconnect",
        "anilist",
    ),
    (
        "Account",
        "MyAnimeList",
        "mal anime lists tracking connect sign in login sync disconnect",
        "mal",
    ),
    (
        "Account",
        "Data and backups",
        "local export import restore clear watch history cache",
        "backup",
    ),
    (
        "Local files",
        "Local files",
        "folder video directory add source path",
        "local",
    ),
    (
        "Storage",
        "Download folder",
        "location default path save videos disk",
        "downloads",
    ),
    (
        "Storage",
        "Minimize to tray",
        "close background downloads",
        "tray",
    ),
    (
        "Storage",
        "Quit after downloads",
        "exit finish close",
        "quit",
    ),
    (
        "Storage",
        "Download queue",
        "downloads progress missing retry pause cancel",
        "queue",
    ),
    (
        "Storage",
        "Offline check",
        "downloads saved videos missing files",
        "offline",
    ),
    (
        "Storage",
        "Smart downloads",
        "episodes ahead offline storage",
        "smart",
    ),
    (
        "Storage",
        "Temporary stream limit",
        "space cache disk usage clear",
        "cache",
    ),
    (
        "Shortcuts",
        "Keyboard shortcuts",
        "keys hotkeys keybinds controls reset",
        "shortcuts",
    ),
    (
        "Changelog",
        "Changelog",
        "release notes versions changes",
        "changes",
    ),
];

#[derive(Default)]
pub(super) struct Search {
    pub(super) query: String,
    cursor: usize,
    moved: bool,
    enter: bool,
    step: i8,
}

fn hits(text: &str) -> Vec<Hit> {
    let lower = text.to_lowercase().replace("color", "colour");
    let words = lower.split_whitespace().collect::<Vec<_>>();
    let mut rows: Vec<_> = INDEX
        .iter()
        .copied()
        .filter(|(tab, label, terms, _)| {
            let field = format!("{label} {tab} {terms}").to_lowercase();
            words.iter().all(|q| field.contains(q))
        })
        .collect();
    let query = lower.trim();
    rows.sort_by_key(|(_, label, _, _)| {
        let label = label.to_lowercase();
        (label != query, !label.contains(query))
    });
    rows
}

fn target_id() -> egui::Id {
    egui::Id::new("settings destination")
}
pub(super) fn reset(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<&'static str>(target_id()))
}

pub(in crate::app) fn anchor(ui: &mut Ui, key: &str) {
    if ui.data(|d| d.get_temp::<&'static str>(target_id())) == Some(key) {
        reset(ui.ctx());
        ui.scroll_to_rect(
            Rect::from_min_size(ui.cursor().min, vec2(1., 40.)),
            Some(egui::Align::Center),
        );
    }
}

impl App {
    pub(super) fn settings_input(&mut self, ui: &mut Ui, x: Rect) {
        let width = (x.left() - ui.min_rect().left() - 151.).clamp(75., 255.);
        let rect = Rect::from_min_size(
            egui::pos2(x.left() - width - 12., x.center().y - 16.),
            vec2(width, 32.),
        );
        let id = egui::Id::new("find settings");
        let state = &mut self.find_setting;
        state.enter = false;
        state.step = 0;
        if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::F)) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        if !state.query.is_empty() {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                *state = Default::default();
            }
            if ui.memory(|m| m.has_focus(id)) {
                for key in [Key::ArrowUp, Key::ArrowDown] {
                    if ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                        state.step = if key == Key::ArrowUp { -1 } else { 1 };
                        state.moved = true;
                    }
                }
                state.enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            }
        }
        let show_icon = width >= 126.;
        let clear = !state.query.is_empty() && width >= 150.;
        let field = ui.put(
            rect,
            chrome::input(
                egui::TextEdit::singleline(&mut state.query)
                    .id(id)
                    .char_limit(60)
                    .hint_text(
                        RichText::new(if width > 137. {
                            "Search settings"
                        } else {
                            "Search"
                        })
                        .weak(),
                    )
                    .margin(egui::Margin {
                        left: if show_icon { 32 } else { 10 },
                        right: if clear { 50 } else { 10 },
                        top: 7,
                        bottom: 7,
                    })
                    .desired_width(width),
            ),
        );
        field.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search settings")
        });
        if show_icon {
            chrome::icon(
                ui,
                "Search",
                rect.left_center() + vec2(16., 0.),
                ui.visuals().weak_text_color(),
            );
        }
        if clear {
            let button = ui
                .interact(
                    Rect::from_center_size(rect.right_center() - vec2(26., 0.), vec2(44., 28.)),
                    id.with("clear"),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let color = if button.hovered() || button.has_focus() {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            ui.painter().text(
                button.rect.center(),
                egui::Align2::CENTER_CENTER,
                "Clear",
                chrome::bold(11.5),
                color,
            );
            button.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear search")
            });
            if button.clicked() {
                *state = Default::default();
                field.request_focus();
            }
        }
        if field.changed() {
            state.cursor = 0;
            state.moved = true;
            reset(ui.ctx());
        }
    }
    fn scope_label(&self, key: &str) -> &'static str {
        if key == "network" || key == "update" || key == "uninstall" || key == "changes" {
            return "This PC";
        }
        if matches!(key, "phone" | "private" | "guest") {
            return "This session";
        }
        if let Some(a) = self.selected.as_ref() {
            let choice = self.lib.anime_choices(a.id);
            let overridden = match key {
                "audio" => {
                    self.lib.anime_audio(a.id).is_some()
                        || choice.is_some_and(|c| c.audio.is_some())
                }
                "subtitle" => {
                    choice.is_some_and(|c| c.subtitle_language.is_some() || c.subtitle.is_some())
                }
                "subsize" => choice.is_some_and(|c| c.size.is_some() || c.position.is_some()),
                "subcolor" => choice.is_some_and(|c| c.colour.is_some() || c.outline.is_some()),
                "shadow" => choice.is_some_and(|c| c.shadow.is_some()),
                "delay" => choice.is_some_and(|c| c.delay.is_some()),
                "style" => choice.is_some_and(|c| c.custom_style.is_some()),
                "intro" => choice.and_then(Choices::intros).is_some(),
                "outro" => choice.and_then(Choices::outros).is_some(),
                "recap" => choice.is_some_and(|c| c.skip_recaps.is_some()),
                "comments" => self.lib.hide_comments_by_anime.contains_key(&a.id),
                "provider" => choice.is_some_and(|c| c.provider.is_some()),
                "groups" => choice.is_some_and(|c| !c.groups.is_empty()),
                "pair" => choice.is_some_and(|c| !c.audio_pairs.is_empty()),
                _ => false,
            };
            if overridden {
                return "Overridden for this anime";
            }
        }
        "This profile"
    }
    pub(super) fn settings_results(&mut self, ui: &mut Ui) {
        let mut rows = hits(&self.find_setting.query);
        rows.retain(|&(tab, _, _, key)| {
            if key == "guest" {
                return self.gate.is_guest();
            }
            if self.gate.is_guest()
                && (tab == "Account"
                    || matches!(
                        key,
                        "appearance" | "network" | "update" | "uninstall" | "private"
                    ))
            {
                return false;
            }
            match key {
                "reports" => !self.lib.player.reported.is_empty(),
                "sync" => !self.lib.private && self.accounts.has_connections(),
                "phone" => !self.lib.private,
                "smart" => self.show_smart_settings(),
                "queue" => self.unfinished_downloads(),
                "offline" => self.offline_check_available(),
                _ => true,
            }
        });
        ui.spacing_mut().item_spacing.y = 2.;
        if rows.is_empty() {
            panels::heading(ui, "No matching settings");
            return;
        }
        let state = &mut self.find_setting;
        state.cursor = (state.cursor as isize + isize::from(state.step))
            .rem_euclid(rows.len() as isize) as usize;
        for (i, (tab, label, _, key)) in rows.into_iter().enumerate() {
            let focused = i == self.find_setting.cursor;
            let subtitle = format!("{tab} · {}", self.scope_label(key));
            let mark = focused && ui.memory(|m| m.has_focus(egui::Id::new("find settings")));
            let r = panels::row(ui, label, &subtitle, 25., mark);
            if ui.is_rect_visible(r.rect) {
                chrome::icon(
                    ui,
                    tab,
                    r.rect.left_center() + vec2(18., 0.),
                    ui.visuals().weak_text_color(),
                );
            }
            if focused && self.find_setting.moved {
                r.scroll_to_me(None);
                self.find_setting.moved = false;
            }
            if r.clicked() || focused && self.find_setting.enter {
                self.tab = tab;
                if tab == "Account" {
                    self.open_account_section(key);
                }
                self.shortcuts = Default::default();
                self.find_setting = Default::default();
                // Appearance and Network share the first row of App settings.
                let key = if key == "appearance" { "network" } else { key };
                ui.ctx().data_mut(|d| d.insert_temp(target_id(), key));
                ui.ctx().request_repaint();
                return;
            }
        }
    }
}
