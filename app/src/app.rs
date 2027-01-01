#[path = "availability.rs"]
pub(crate) mod availability;
#[path = "credits.rs"]
pub(crate) mod credits;
#[path = "panels.rs"]
mod panels;
#[path = "picks.rs"]
pub(crate) mod picks;
use panels::Panel;
pub(crate) fn mal_client_id() -> &'static str {
    accounts::CLIENT
}
#[path = "accounts.rs"]
mod accounts;
#[path = "companion.rs"]
mod companion;
#[path = "remote.rs"]
mod remote;
pub(crate) use accounts::AccountUpgrade;
#[path = "action_menu.rs"]
mod action_menu;
use action_menu::Menu;
#[path = "changelog.rs"]
mod changelog;
#[path = "comments.rs"]
mod comments;
#[path = "detail.rs"]
mod detail;
#[path = "dialogs.rs"]
mod dialogs;
#[path = "discover.rs"]
mod discover;
#[path = "edition.rs"]
mod edition;
#[path = "episode_search.rs"]
mod episode_search;
#[path = "local.rs"]
mod local;
#[path = "markers.rs"]
mod markers;
#[path = "navigation.rs"]
mod navigation;
#[path = "network_settings.rs"]
mod network_settings;
#[path = "preferences.rs"]
mod preferences;
#[path = "preparation.rs"]
mod preparation;
#[path = "profile_access.rs"]
mod profile_access;
#[path = "profile_sync.rs"]
mod profile_sync;
#[path = "schedule.rs"]
pub(crate) mod schedule;
#[path = "settings_search.rs"]
mod settings_search;
#[path = "shelves.rs"]
mod shelves;
#[path = "source_switch.rs"]
mod source_switch;
#[path = "updates.rs"]
mod updates;
#[path = "video_save.rs"]
mod video_save;
#[path = "watch.rs"]
mod watch;
#[path = "watch_order.rs"]
mod watch_order;
use dialogs::Dialog;
#[path = "chrome.rs"]
mod chrome;
#[path = "scroll.rs"]
mod scroll;
pub(crate) fn reduced_motion() -> bool {
    chrome::reduced_motion()
}
#[path = "discord.rs"]
mod discord;
#[path = "library_tools.rs"]
mod library_tools;
#[path = "personal.rs"]
pub(crate) mod personal;
#[path = "play_plan.rs"]
mod play_plan;
#[path = "player_tools.rs"]
mod player_tools;
#[path = "recovery.rs"]
mod recovery;
#[path = "together.rs"]
pub(crate) mod together;
use crate::{
    catalog::{self, Release, Result},
    edits::{self, Edit},
    library::{Anime, Library},
    playback::{PlaybackOptions, Player, Torrent, Update},
};
use eframe::egui::{self, Color32, Context, TextureHandle, Ui, Vec2};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
type Files = Vec<(usize, String)>;
enum Msg {
    Discussion(u64, u32, Result<Option<u64>>),
    Recommendation(u64, Option<Anime>),
    EpisodeMatches(u64, Vec<episode_search::Hit>),
    Credits(credits::Reply),
    Picks(u64, picks::Reply),
    CacheCleared(Result<()>),
    StreamCleanup(Option<&'static str>),
    Account(&'static str, Result<accounts::AccountsResult>),
    DiscordInvite(String),
    SessionMedia(u64, Result<Anime>),
    Friends(String, Result<crate::social::Friends>),
    Home(u64, Result<Vec<Anime>>),
    Shelf(u64, String, u32, Result<Vec<Anime>>),
    Suggestions(u64, Result<Vec<Anime>>),
    FilterOptions(Result<(Vec<String>, Vec<String>)>),
    Changes(Result<(Vec<catalog::Change>, bool)>),
    Catalog(u64, Result<catalog::Page>),
    Releases(u64, Result<Vec<Release>>),
    Files(u64, Result<Files>),
    Ready(u64, Result<String>),
    EditSource(u64, usize, Result<String>),
    EditFile(u64, Result<usize>),
    Prepared(u64, Option<preparation::Step>),
    Stats(u64, Result<serde_json::Value>),
    Details(
        u64,
        Option<u64>,
        Result<(Anime, Vec<crate::episodes::Episode>)>,
    ),
    Labels(u64, crate::episodes::Labels),
    Episodes(
        u64,
        Arc<crate::episodes::metadata::Lookup>,
        crate::episodes::metadata::Data,
    ),
    CachedTitle(u64, u32, Option<String>),
    Cover(u64, Option<egui::ColorImage>),
    EpisodeStill(PathBuf, u64, bool),
    Portrait(PathBuf, u64, bool),
    Local(u64, local::Snapshot),
}
#[derive(Clone)]
enum Item {
    Series(Anime, u32),
    Edit(Anime, &'static Edit, usize),
    Local(PathBuf),
}
impl Item {
    fn has_next(&self) -> bool {
        match self {
            Self::Edit(a, edit, _) => edit.next(a.id).is_some(),
            _ => next_item(self).is_some(),
        }
    }
    fn series_id(&self) -> Option<u64> {
        match self {
            Self::Series(a, _) | Self::Edit(a, ..) => Some(a.id),
            Self::Local(_) => None,
        }
    }
}
fn next_item(item: &Item) -> Option<(&Anime, u32)> {
    let Item::Series(a, n) = item else {
        return None;
    };
    if *n < a.episodes && !a.upcoming(n + 1, now()) {
        return Some((a, n + 1));
    }
    if *n == a.episodes && a.airing_status == "FINISHED" {
        return a
            .related
            .iter()
            .find(|(kind, b)| {
                kind == "SEQUEL"
                    && !b.adult
                    && b.episodes > 0
                    && matches!(b.format.as_str(), "TV" | "TV_SHORT" | "ONA")
                    && !b.upcoming(1, now())
            })
            .map(|(_, b)| (b, 1));
    }
    None
}
struct Playing {
    player: Player,
    // Keep the exact edit alive through a source switch, separate from
    // TV prefetch, downloads and recovery. Drop it when its player stops.
    edit_stream: Option<Box<Torrent>>,
    edit_url: Option<String>,
    local_stamp: Option<crate::library::FileStamp>,
    item: Item,
    private: bool,
    position: f64,
    duration: f64,
    end: bool,
    markers_requested: bool,
    stats_open: bool,
    stats_due: Instant,
    download_complete: bool,
    cursor: egui::CursorIcon,
    window_ready: bool,
    video_ready: bool,
    episode_panel_start: Option<u32>,
    panel_open: bool,
    control_label: String,
    temporary_replay: bool,
    defer_progress: Option<Instant>,
    shared: bool,
    phone: bool,
    phone_skip: Option<&'static str>,
    previews: player_tools::Previews,
    started: Instant,
    paused: bool,
    speed: f64,
    buffering: bool,
}
pub struct App {
    picks: picks::State,
    access: availability::Controls,
    credits: credits::State,
    comments: comments::State,
    feedback: comments::Feedback,
    log: crate::diagnostics::Log,
    discord: discord::Discord,
    together: together::Together,
    group: companion::Group,
    share: personal::recommend::Share,
    phone: remote::Phone,
    root: PathBuf,
    parent: isize,
    repaint: Context,
    normal_window: Option<crate::window::Placement>,
    player_open: bool,
    mini: bool,
    fullscreen: bool,
    playback: crate::playback::Session,
    _lock: File,
    lib: Library,
    profiles: crate::library::Profiles,
    gate: profile_access::Gate,
    profile_sync: profile_sync::State,
    accounts: accounts::Accounts,
    offline: catalog::offline::Store,
    next_catalog_check: Instant,
    updates: updates::Updates,
    network: network_settings::Settings,
    profile_name: Option<String>,
    delete_profile: Option<u32>,
    data_action: Option<&'static str>,
    page: String,
    query: String,
    search: String,
    pageno: u32,
    results: Arc<Vec<Anime>>,
    history: navigation::History,
    selected: Option<Arc<Anime>>,
    from_shelf: bool,
    ep: u32,
    source_query: String,
    source_language: String,
    source_view: dialogs::SourceView,
    description_open: bool,
    episodes_open: bool,
    show_all_episodes: bool,
    episode_data: crate::episodes::State,
    edition: edition::View,
    checked_titles: HashSet<(u64, u32, bool)>,
    title_jobs: usize,
    hide_filler: bool,
    descending: bool,
    results_rel: Vec<Release>,
    matched_releases: usize,
    auto_source: bool,
    attempted: HashSet<String>,
    torrent: Option<Torrent>,
    preparation: preparation::Preparation,
    files: Files,
    waiting: Option<Instant>,
    polling: bool,
    playing: Option<Playing>,
    source_switch: Option<Box<source_switch::SourceSwitch>>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    generation: u64,
    transfer: Option<video_save::Transfer>,
    file_choice: Option<usize>,
    local_generation: u64,
    catalog_id: u64,
    local: local::Browser,
    covers: HashMap<u64, (TextureHandle, u64)>,
    local_shelves: HashMap<String, Arc<Vec<Anime>>>,
    pending: HashSet<u64>,
    failed: HashSet<u64>,
    loading: bool,
    notice: String,
    dialog: Option<Dialog>,
    return_focus: Option<egui::Id>,
    tab: &'static str,
    find_setting: settings_search::Search,
    changes: changelog::History,
    discover: discover::Discover,
    trending: Arc<Vec<Anime>>,
    shelves: HashMap<String, Arc<Vec<Anime>>>,
    shelf_pending: HashSet<String>,
    shelf_end: HashSet<String>,
    shelf_revision: u64,
    reload_shelves: bool,
    expanded_lists: HashSet<String>,
    toast: Option<(String, f64)>,
    startup_time: Option<f64>,
    last_light: Option<bool>,
    expanded: Option<String>,
    offsets: HashMap<(String, String), usize>,
    new_list: String,
    rename_list: Option<String>,
    watch: watch::Action,
    library_tools: library_tools::State,
    schedule: schedule::State,
    watch_order: watch_order::View,
    downloads: video_save::Downloads,
    closing: video_save::Closing,
    shortcuts: player_tools::ShortcutEditor,
    sleep: play_plan::Sleep,
    clock_mode: u8,
    personal: personal::State,
    recovery: recovery::Recovery,
    friends: crate::social::Friends,
    friend_busy: bool,
    dirty: bool,
    save_at: Instant,
}
fn next_request_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl App {
    fn initial(
        root: PathBuf,
        lock: File,
        lib: Library,
        profiles: crate::library::Profiles,
        parent: isize,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            discord: Default::default(),
            credits: Default::default(),
            comments: Default::default(),
            feedback: Default::default(),
            log: Default::default(),
            access: Default::default(),
            picks: Default::default(),
            together: Default::default(),
            group: Default::default(),
            share: Default::default(),
            phone: Default::default(),
            offline: catalog::offline::Store::new(&root),
            next_catalog_check: Instant::now(),
            gate: profile_access::Gate::load(&root, &profiles),
            profile_sync: Default::default(),
            root,
            parent,
            repaint: Context::default(),
            normal_window: None,
            player_open: false,
            mini: false,
            fullscreen: false,
            playback: Default::default(),
            _lock: lock,
            lib,
            profiles,
            accounts: Default::default(),
            updates: updates::Updates::new(),
            network: Default::default(),
            profile_name: None,
            delete_profile: None,
            data_action: None,
            page: "Home".into(),
            query: String::new(),
            search: String::new(),
            pageno: 1,
            results: Arc::default(),
            history: Default::default(),
            selected: None,
            from_shelf: false,
            ep: 1,
            source_query: String::new(),
            source_language: String::new(),
            source_view: Default::default(),
            description_open: false,
            episodes_open: true,
            show_all_episodes: false,
            episode_data: Default::default(),
            edition: Default::default(),
            checked_titles: Default::default(),
            title_jobs: 0,
            hide_filler: false,
            descending: false,
            results_rel: vec![],
            matched_releases: 0,
            auto_source: false,
            attempted: HashSet::new(),
            torrent: None,
            preparation: Default::default(),
            files: vec![],
            waiting: None,
            polling: false,
            playing: None,
            source_switch: None,
            tx,
            rx,
            generation: 0,
            transfer: None,
            file_choice: None,
            local_generation: 0,
            catalog_id: 0,
            local: Default::default(),
            covers: HashMap::new(),
            local_shelves: Default::default(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            loading: false,
            notice: String::new(),
            dialog: None,
            return_focus: None,
            tab: "App",
            find_setting: Default::default(),
            changes: Default::default(),
            discover: Default::default(),
            trending: Default::default(),
            shelves: Default::default(),
            shelf_pending: Default::default(),
            shelf_end: Default::default(),
            shelf_revision: 0,
            reload_shelves: false,
            expanded_lists: Default::default(),
            toast: None,
            startup_time: None,
            last_light: None,
            expanded: None,
            offsets: Default::default(),
            new_list: String::new(),
            rename_list: None,
            watch: Default::default(),
            library_tools: Default::default(),
            schedule: Default::default(),
            watch_order: Default::default(),
            downloads: Default::default(),
            closing: Default::default(),
            shortcuts: Default::default(),
            sleep: Default::default(),
            clock_mode: 0,
            personal: Default::default(),
            recovery: Default::default(),
            friends: Default::default(),
            friend_busy: false,
            dirty: false,
            save_at: Instant::now(),
        }
    }
    pub fn new(
        ctx: &Context,
        root: PathBuf,
        previous: Option<(PathBuf, PathBuf)>,
        lock: File,
        lib: Library,
        profiles: crate::library::Profiles,
        parent: isize,
    ) -> Self {
        chrome::fonts(ctx);
        ctx.add_plugin(scroll::AutoScroll::default());
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.set_zoom_factor(chrome::scale(profiles.zoom_steps));
        let mut a = Self::initial(root, lock, lib, profiles, parent);
        a.repaint = ctx.clone();
        let root = a.root.clone();
        let cleanup = crate::stream_cache::Cleanup::startup(&root);
        a.work(ctx, move || {
            Msg::StreamCleanup(cleanup.run(&root, previous))
        });
        if !a.gate.locked() {
            a.start_profile(ctx, true);
        }
        a
    }
    fn start_profile(&mut self, ctx: &Context, initial: bool) {
        self.reset_diagnostics();
        self.dirty |= self.lib.restore_pending_progress(&self.root);
        if initial
            && let Some(path) = std::env::args_os()
                .nth(1)
                .filter(|arg| arg != "--updated")
                .map(PathBuf::from)
        {
            if path.is_file() && crate::library::is_video(&path) {
                self.page = "Local files".into();
                self.play(Item::Local(path.clone()), path.as_os_str());
            } else {
                self.notice = "Select an existing video file.".into();
            }
        }
        if let Ok(bytes) = fs::read(self.root.join("friends.json"))
            && let Ok((user, friends)) =
                serde_json::from_slice::<(String, crate::social::Friends)>(&bytes)
            && user == self.lib.public_user
        {
            self.friends = friends;
        }
        if !self.lib.public_user.is_empty() && !self.lib.private && crate::network::status().is_ok()
        {
            self.refresh_friends(ctx);
        }
        if self.playing.is_none() && !chrome::reduced_motion() {
            self.startup_time = Some(ctx.input(|i| i.time));
        }
        self.refresh_home(ctx);
        self.scan(ctx);
    }
    fn work(&self, ctx: &Context, f: impl FnOnce() -> Msg + Send + 'static) {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        // A guest can leave while an image or metadata request is still writing.
        let guest_data = self.gate.guest_data();
        thread::spawn(move || {
            let _data = guest_data;
            let msg = f();
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }
    fn refresh_home(&mut self, ctx: &Context) {
        self.load_home(ctx, false);
    }
    fn refresh_index(&mut self) {
        self.next_catalog_check = Instant::now() + Duration::from_secs(6 * 3600);
        let store = self.offline.clone();
        thread::spawn(move || store.refresh());
    }
    fn load_home(&mut self, ctx: &Context, force: bool) {
        self.refresh_index();
        let adult = self.lib.show_adult;
        self.shelf_revision += 1;
        self.reload_shelves = force;
        let revision = self.shelf_revision;
        self.shelves.clear();
        self.shelf_pending.clear();
        self.shelf_pending.insert("Trending".into());
        self.shelf_end.clear();
        if !force {
            self.trending = Arc::new(
                fs::read(self.root.join(if adult {
                    "trending-all.json"
                } else {
                    "trending.json"
                }))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            );
        }
        let root = self.root.clone();
        let offline = self.offline.clone();
        self.work(ctx, move || {
            Msg::Home(
                revision,
                catalog::cached(
                    &root,
                    &format!("home-{adult}"),
                    if force { 0 } else { 300 },
                    || catalog::shelf("Trending", 1, adult),
                )
                .or_else(|_| offline.shelf("Trending", 1, adult)),
            )
        });
    }
    fn refresh_friends(&mut self, ctx: &Context) {
        let user = self.lib.public_user.trim().to_owned();
        if user.is_empty() || self.friend_busy {
            return;
        }
        self.friend_busy = true;
        self.work(ctx, move || {
            let r = crate::social::friends(&user);
            Msg::Friends(user, r)
        });
    }
    fn refresh_catalog(&mut self, ctx: &Context) {
        self.discover.refresh = true;
        self.load_catalog(ctx);
        self.load_filter_options(ctx);
    }
    // Reload data in place. Keep the window, filters, unsaved changes and video session.
    fn reload(&mut self, ctx: &Context) {
        self.invalidate_lists();
        self.checked_titles.clear();
        self.failed.clear();
        if self.playing.is_none() && self.source_switch.is_none() && !chrome::reduced_motion() {
            self.startup_time = Some(ctx.input(|i| i.time));
        }
        self.dismiss_search();
        self.scan(ctx);
        if !self.lib.private {
            self.refresh_friends(ctx);
        }
        if self.page == "Browse" {
            self.refresh_catalog(ctx);
        } else {
            self.load_home(ctx, true);
        }
        if let Some(id) = self.selected.as_ref().map(|a| a.id)
            && self.dialog.is_none()
            && self.playing.is_none()
        {
            self.episode_data.pages.clear();
            self.episode_data.lookup = Default::default();
            self.load_details(ctx, id, None, true);
        }
        ctx.request_repaint();
    }
    fn load_catalog(&mut self, ctx: &Context) {
        self.catalog_id += 1;
        let id = self.catalog_id;
        let q = discover::parse_query(&self.search).0;
        self.find_episodes(ctx, &q);
        self.discover.has_title = !q.is_empty();
        let p = self.pageno;
        self.loading = true;
        self.notice.clear();
        self.results = Arc::default();
        self.discover.failed = false;
        let mut filters = self.discover.filters.clone();
        filters.adult = self.lib.show_adult;
        let root = self.root.clone();
        let public = q.is_empty()
            && p <= 5
            && filters
                == catalog::Filters {
                    adult: filters.adult,
                    ..Default::default()
                };
        let refresh = std::mem::take(&mut self.discover.refresh);
        let offline = self.offline.clone();
        let library = self.search_library(&q);
        self.work(ctx, move || {
            let load = || catalog::page_data(&filters, &q, p, catalog::BROWSE_SIZE);
            let result = if public {
                catalog::cached(
                    &root,
                    &format!("browse-{}-{}-{p}", filters.adult, catalog::BROWSE_SIZE),
                    if refresh { 0 } else { 300 },
                    load,
                )
                .or_else(|error| {
                    // Only use the old 24-title pages as an offline fallback.
                    catalog::cached(&root, &format!("browse-{}-{p}", filters.adult), 0, || {
                        Err(error)
                    })
                })
            } else {
                load()
            };
            Msg::Catalog(
                id,
                result.or_else(|_| offline.page(filters, &q, p, catalog::BROWSE_SIZE, &library)),
            )
        });
    }
    fn visible_series(&self) -> Option<&Arc<Anime>> {
        self.selected.as_ref().filter(|_| !self.from_shelf)
    }
    fn continue_card(&mut self, ctx: &Context, a: Anime) {
        let Some(entry) = self.lib.entries.get(&a.id) else {
            return;
        };
        if let Some(edit) = entry.resume_edit(self.pace_cuts()) {
            self.select(a);
            self.from_shelf = true;
            self.start_edit(ctx, edit);
        } else {
            self.start_from_shelf(ctx, a, entry.continue_episode());
        }
    }
    fn start_from_shelf(&mut self, ctx: &Context, a: Anime, ep: u32) {
        let saved = self
            .lib
            .entries
            .get(&a.id)
            .is_some_and(|entry| entry.sources.contains_key(&ep));
        let id = a.id;
        self.select(a);
        self.from_shelf = true;
        self.ep = ep;
        self.set_query();
        if id > 0
            && !self.has_smart_episode()
            && (!saved
                || self
                    .selected
                    .as_ref()
                    .is_some_and(|a| a.format.is_empty() || a.aliases.is_empty()))
        {
            self.dialog = Some(Dialog::Continuing);
            self.request_details(ctx, id, Some(self.generation));
        } else {
            self.play_episode(ctx);
        }
    }
    fn select(&mut self, mut a: Anime) {
        if let Some(known) = self.lib.entries.get(&a.id).map(|e| &e.anime)
            && !known.catalog_only
            && !known.title.is_empty()
            && (self.lib.show_adult || !known.adult && !known.genres.iter().any(|g| g == "Ecchi"))
            && (a.catalog_only
                || a.description.is_empty()
                    && !known.description.is_empty()
                    && known.episodes >= a.episodes
                    && known.next_episode >= a.next_episode)
        {
            a = known.clone();
        }
        self.cancel_source();
        self.edition = edition::View::new(&self.lib, a.id);
        self.ep = self
            .lib
            .entries
            .get(&a.id)
            .map(|e| e.episode.max(e.progress.saturating_add(1)))
            .unwrap_or(1)
            .clamp(1, if a.episodes == 0 { 10000 } else { a.episodes });
        let last_played = self.lib.entries.get(&a.id).and_then(|e| e.last_played());
        self.show_all_episodes = last_played.is_some_and(|n| n > 50);
        let same_show = self
            .selected
            .as_ref()
            .is_some_and(|s| s.id == a.id && s.mal == a.mal && a.id != 0);
        self.episode_data = crate::episodes::State {
            scroll_to: last_played,
            offset: self
                .lib
                .episode_offsets
                .get(&a.id)
                .copied()
                .unwrap_or_default(),
            ..if same_show {
                std::mem::take(&mut self.episode_data)
            } else {
                Default::default()
            }
        };
        self.hide_filler = false;
        self.watch_order.reset();
        self.descending = false;
        self.description_open = false;
        self.episodes_open = true;
        let selected = Arc::new(a);
        if !self.lib.private && !selected.adult {
            self.discover.visited.retain(|a| a.id != selected.id);
            self.discover.visited.insert(0, selected.clone());
            self.discover.visited.truncate(24);
        }
        self.selected = Some(selected);
        self.set_query();
        self.notice.clear();
    }
    fn set_query(&mut self) {
        if let Some(a) = &self.selected {
            self.source_query = catalog::sources::query(a, self.ep);
        }
    }
    fn cancel_source(&mut self) {
        self.edition.pending = None;
        self.edition.stream = None;
        self.preparation = Default::default();
        self.generation += 1;
        self.file_choice = None;
        self.waiting = None;
        self.polling = false;
        self.files.clear();
        self.results_rel.clear();
        self.source_language.clear();
        self.access.source = 0;
        self.source_view = Default::default();
        self.matched_releases = 0;
        self.auto_source = false;
        self.attempted.clear();
        if self.playing.is_none() {
            self.torrent = None;
        }
    }
    fn play_episode(&mut self, ctx: &Context) {
        if let Err(message) = crate::network::status()
            && !self.has_smart_episode()
        {
            self.notice = message.into();
            return;
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|a| a.upcoming(self.ep, now()))
        {
            self.notice = "This episode has not aired yet.".into();
            return;
        }
        if !self.lib.private
            && self.together.can_advance()
            && !self
                .selected
                .as_ref()
                .is_some_and(|a| self.personal.replaying_episode(a.id, self.ep))
            && self
                .selected
                .as_ref()
                .and_then(|a| self.lib.entries.get(&a.id))
                .is_some_and(|e| e.status == "COMPLETED")
        {
            self.watch = watch::Action::Rewatch;
            self.open_dialog(Dialog::Watch);
            return;
        }
        self.open_episode(ctx);
    }
    fn open_episode(&mut self, ctx: &Context) {
        self.recovery = Default::default();
        // The room owns its selection. Each member reviews content notes
        // only after receiving the new title and episode from the server.
        if self.together_select() || self.check_advisory(ctx, None) {
            return;
        }
        self.request_filler(ctx);
        if self.play_smart_episode() {
            return;
        }
        self.request_playing_title(ctx);
        if self.promote_prepared(ctx) {
            return;
        }
        let source = self
            .selected
            .as_ref()
            .and_then(|a| self.lib.entries.get(&a.id))
            .and_then(|e| e.sources.get(&self.ep))
            .filter(|(hash, _, _)| {
                self.selected.as_ref().is_some_and(|a| {
                    self.lib.source_policy(a.id, self.ep).allows(hash)
                        && self.lib.saved_audio_matches(a.id, hash)
                })
            })
            .cloned();
        if self.lib.manual_source {
            self.sources(ctx);
        } else if let Some((hash, download, index)) = source {
            self.cancel_source();
            self.dialog = Some(Dialog::Resuming);
            self.prepare(&hash, download, Some(index));
        } else {
            self.cancel_source();
            if !self.try_saved_pack() {
                self.search_sources(ctx, Dialog::Finding);
            }
        }
    }
    // Reuse a pack from this series only after verifying both its original
    // episode and the requested episode. Never increment a saved file index.
    fn try_saved_pack(&mut self) -> bool {
        if self.together.connected() {
            return false;
        }
        let Some(entry) = self
            .selected
            .as_ref()
            .and_then(|a| self.lib.entries.get(&a.id))
        else {
            return false;
        };
        let policy = self.lib.source_policy(entry.anime.id, self.ep);
        let Some((hash, download)) = entry
            .sources
            .iter()
            .filter(|(n, (hash, _, i))| {
                **n != self.ep
                    && policy.allows(hash)
                    && !self.attempted.contains(&hash.to_ascii_lowercase())
                    && (*i > 0 || !self.attempted.is_empty())
            })
            .min_by_key(|(n, _)| (n.abs_diff(self.ep), **n))
            .filter(|(_, (hash, _, _))| self.lib.saved_audio_matches(entry.anime.id, hash))
            .map(|(_, (hash, download, _))| (hash.clone(), *download))
        else {
            return false;
        };
        self.dialog = Some(Dialog::Finding);
        self.prepare(&hash, download, None);
        true
    }
    // The language picked for this source overrides a remembered track for
    // this playback only. "All languages" and "Not specified" keep the default.
    fn source_audio_choice(&self) -> Option<String> {
        if self.dialog != Some(Dialog::Sources) {
            return None;
        }
        catalog::sources::LANGUAGES
            .iter()
            .find(|(_, name)| *name == self.source_language)
            .map(|(_, name)| serde_json::json!({"lang": name}).to_string())
    }
    fn prepare(&mut self, hash: &str, download_id: Option<u64>, index: Option<usize>) {
        if self
            .switching_hash()
            .is_some_and(|current| current.eq_ignore_ascii_case(hash))
        {
            if let Some(audio) = self.source_audio_choice()
                && let Some(previous) = &self.source_switch
            {
                let _ = previous.original.player.control(serde_json::json!([
                    "script-message",
                    "nen-source-audio",
                    audio
                ]));
            }
            self.return_to_source();
            return;
        }
        self.stop();
        self.file_choice = index;
        self.auto_source = matches!(self.dialog, Some(Dialog::Finding | Dialog::Resuming));
        if self.auto_source {
            self.attempted.insert(hash.to_ascii_lowercase());
        }
        self.torrent = None;
        self.generation += 1;
        self.files.clear();
        self.polling = false;
        match Torrent::start(&self.root, hash, download_id) {
            Ok(t) => {
                self.torrent = Some(t);
                self.waiting = Some(Instant::now());
                self.notice = if self.attempted.len() > 1 {
                    "Connecting to another source…"
                } else {
                    "Connecting to the source…"
                }
                .into()
            }
            Err(e) => self.source_error(e),
        }
    }
    fn match_source_file(&mut self, files: &Files) -> Option<usize> {
        let a = self.selected.as_ref()?;
        if let Some(saved) = self.file_choice {
            let (matched, invalid) = catalog::sources::saved_file(a, self.ep, files, saved);
            if invalid
                && !self.lib.private
                && let Some(entry) = self.lib.entries.get_mut(&a.id)
                && let Some(source) = entry.sources.get_mut(&self.ep)
                && source.2 == saved
                && self
                    .torrent
                    .as_ref()
                    .is_some_and(|t| t.hash.eq_ignore_ascii_case(&source.0))
            {
                // The old playhead belongs to a different file. Keep manual
                // watched flags, list progress and all other episodes intact.
                if let Some(index) = matched {
                    source.2 = index;
                } else {
                    entry.sources.remove(&self.ep);
                }
                entry.positions.remove(&self.ep);
                entry.durations.remove(&self.ep);
                self.dirty = true;
            }
            return matched;
        }
        let t = self.torrent.as_ref()?;
        if self.results_rel.is_empty() {
            if !self.together.connected() {
                let entry = self.lib.entries.get(&a.id)?;
                let (&n, (_, _, index)) = entry
                    .sources
                    .iter()
                    .filter(|(n, (hash, _, _))| {
                        **n != self.ep && hash.eq_ignore_ascii_case(&t.hash)
                    })
                    .min_by_key(|(n, _)| n.abs_diff(self.ep))?;
                if catalog::sources::room_file(a, n, files) != Some(*index) {
                    return None;
                }
            }
            return catalog::sources::room_file(a, self.ep, files);
        }
        self.results_rel
            .iter()
            .find(|r| r.hash == t.hash)?
            .target
            .as_ref()?
            .file(files)
    }
    fn stream(&mut self, ctx: &Context, i: usize) {
        if let Some(s) = &self.torrent {
            self.files.clear();
            self.notice = "Preparing playback…".into();
            self.file_choice = Some(i);
            let req = s.select_file(i, self.lib.cache_limit_gb);
            let g = self.generation;
            self.work(ctx, move || Msg::Ready(g, req()));
        }
    }
    fn source_error(&mut self, message: String) {
        if self.playing.is_none() {
            self.torrent = None;
            self.waiting = None;
            self.preparation = Default::default();
        }
        if matches!(self.dialog, Some(Dialog::Finding | Dialog::Resuming)) {
            self.dialog = Some(Dialog::SourceError);
        } else if self.dialog == Some(Dialog::Sources) {
            self.source_view.fail();
            self.files.clear();
        }
        self.notice = message;
    }
    fn sources(&mut self, ctx: &Context) {
        let language = std::mem::take(&mut self.source_language);
        self.search_sources(ctx, Dialog::Sources);
        self.source_language = language;
    }
    fn search_sources(&mut self, ctx: &Context, dialog: Dialog) {
        self.cancel_source();
        let Some(a) = self.selected.as_deref().cloned() else {
            return;
        };
        let id = self.generation;
        let q = self.source_query.clone();
        let audio = self.lib.audio_for(a.id).to_owned();
        let provider = self.lib.source_policy(a.id, self.ep).provider;
        let adult = self.lib.show_adult;
        let ep = self.ep;
        self.dialog = Some(dialog);
        self.notice = "Finding a source…".into();
        self.work(ctx, move || {
            Msg::Releases(
                id,
                catalog::sources::search(a, ep, &q, &audio, adult, &provider),
            )
        });
    }
    fn next_source(&mut self, failure: String) {
        if !self.recovery.failed.is_empty()
            && self
                .attempted
                .difference(&self.recovery.failed)
                .take(3)
                .count()
                >= 3
        {
            self.source_error("The stream stopped. Three other sources failed. Choose a source or try again later.".into());
            return;
        }
        let next = self.results_rel[..self.matched_releases]
            .iter()
            .find(|r| {
                r.usable(&self.lib.qualities)
                    && !self.attempted.contains(&r.hash.to_ascii_lowercase())
            })
            .map(|r| (r.hash.clone(), r.download_id));
        if let Some((hash, download)) = next {
            self.prepare(&hash, download, None);
        } else {
            self.source_error(failure);
        }
    }
    fn retry_source(&mut self, ctx: &Context, failure: String) {
        self.generation += 1;
        self.waiting = None;
        self.polling = false;
        self.torrent = None;
        if let Err(message) = crate::network::status() {
            self.source_error(message.into());
            return;
        }
        if !self.auto_source {
            self.dialog = Some(Dialog::Sources);
            self.source_error(failure);
            return;
        }
        self.dialog = Some(Dialog::Finding);
        if self.together.connected() && self.results_rel.is_empty() {
            self.source_error(failure);
            return;
        }
        if self.results_rel.is_empty() {
            if self.file_choice.is_some() && self.try_saved_pack() {
                return;
            }
            // A saved source failed. Keep the failed hash out of the fresh search.
            let attempted = std::mem::take(&mut self.attempted);
            self.set_query();
            self.search_sources(ctx, Dialog::Finding);
            self.attempted = attempted;
        } else {
            self.next_source(failure);
        }
    }
    fn cover(&mut self, ui: &mut Ui, a: &Anime, size: Vec2) -> egui::Response {
        let (rect, res) = ui.allocate_exact_size(size, egui::Sense::click());
        ui.painter().rect_filled(rect, 4., ui.visuals().window_fill);
        self.poster(ui, a, rect, 1.);
        res
    }
    fn picture(&mut self, ui: &Ui, id: u64, url: &str, rect: egui::Rect, radius: u8) {
        self.picture_zoom(ui, id, url, rect, radius, 1.);
    }
    fn picture_zoom(
        &mut self,
        ui: &Ui,
        id: u64,
        url: &str,
        rect: egui::Rect,
        radius: u8,
        zoom: f32,
    ) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        if let Some((t, frame)) = self.covers.get_mut(&id) {
            *frame = ui.ctx().cumulative_frame_nr();
            let ratio = t.aspect_ratio() / (rect.width() / rect.height());
            // The original preview grid clips tall episode stills from the
            // bottom. Poster covers use an ordinary centre crop.
            let center_y = if id & (1u64 << 63) != 0 {
                ratio.min(1.) * 0.5
            } else {
                0.5
            };
            let uv = egui::Rect::from_center_size(
                egui::pos2(0.5, center_y),
                egui::vec2((1. / ratio).min(1.), ratio.min(1.)) / zoom,
            );
            egui::Image::new((t.id(), rect.size()))
                .uv(uv)
                .corner_radius(radius)
                .paint_at(ui, rect);
            return;
        }
        if self.pending.len() < 4
            && !self.failed.contains(&id)
            && !self.pending.contains(&id)
            && Self::picture_url(url)
        {
            let url = url.to_owned();
            let dir = self.root.join("covers");
            let offline = self.offline.clone();
            let adult = self.lib.show_adult;
            self.pending.insert(id);
            self.work(ui.ctx(), move || {
                let img = Self::read_picture(&dir, id, &url)
                    .or_else(|| {
                        if id > i32::MAX as u64
                            || !(url.starts_with("https://s4.anilist.co/")
                                || url.starts_with("https://s5.anilist.co/"))
                        {
                            return None;
                        }
                        let fallback = offline.title(id, adult)?.cover;
                        if !Self::picture_url(&fallback) || fallback == url {
                            return None;
                        }
                        Self::read_picture(&dir, id, &fallback)
                    })
                    .map(|img| {
                        egui::ColorImage::from_rgba_unmultiplied(
                            [img.width() as usize, img.height() as usize],
                            img.as_raw(),
                        )
                    });
                Msg::Cover(id, img)
            });
        }
    }
    fn picture_url(url: &str) -> bool {
        [
            "https://cdn.myanimelist.net/images/anime/",
            "https://cdn.anime-planet.com/anime/",
            "https://cdn.anisearch.com/",
            "https://images.metahub.space/",
            "https://episodes.metahub.space/",
            "https://s4.anilist.co/",
            "https://s5.anilist.co/",
            "https://i.ytimg.com/vi/",
            "https://media.kitsu.io/",
            "https://media.kitsu.app/",
            "https://img1.ak.crunchyroll.com/",
            "https://imgsrv.crunchyroll.com/",
            "https://onepace.net/_next/image?url=%2F_next%2Fstatic%2Fmedia%2F",
            "https://static.tvmaze.com/uploads/images/medium_landscape/",
            "https://artworks.thetvdb.com/banners/",
        ]
        .iter()
        .any(|prefix| url.starts_with(prefix))
    }
    fn decode_image(b: &[u8]) -> Option<image::DynamicImage> {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(b))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        reader.limits(limits);
        reader.decode().ok()
    }
    fn read_picture(dir: &std::path::Path, id: u64, url: &str) -> Option<image::RgbaImage> {
        let path = dir.join(format!("{}.jpg", id & !(1u64 << 62)));
        let decode = |b: &[u8]| {
            let img = Self::decode_image(b)?;
            let img = if id & (1u64 << 62) != 0 {
                img.thumbnail(28, 16).blur(2.6)
            } else if id & (1u64 << 63) != 0 {
                img.thumbnail(204, 306)
            } else {
                img.thumbnail(480, 720)
            }
            .to_rgba8();
            Some(img)
        };
        fs::read(&path).ok().and_then(|b| decode(&b)).or_else(|| {
            let b = catalog::fetch(url, None, &[]).ok()?;
            let img = decode(&b)?;
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(path, b);
            Some(img)
        })
    }
    fn fetch_shelf(&mut self, ctx: &Context, name: &str, page: u32) {
        if self.shelf_pending.len() >= 3
            || self.shelf_end.contains(name)
            || !self.shelf_pending.insert(name.to_owned())
        {
            return;
        }
        let name = name.to_owned();
        let revision = self.shelf_revision;
        let ttl = if self.reload_shelves && page == 1 {
            0
        } else {
            900
        };
        let adult = self.lib.show_adult;
        let root = self.root.clone();
        let offline = self.offline.clone();
        self.work(ctx, move || {
            let result =
                catalog::cached(&root, &format!("shelf-{name}-{adult}-{page}"), ttl, || {
                    catalog::shelf(&name, page, adult)
                })
                .or_else(|_| offline.shelf(&name, page, adult));
            Msg::Shelf(revision, name, page, result)
        });
    }
    fn shelf_items(&mut self, name: &str) -> Arc<Vec<Anime>> {
        if name == "New episodes" && self.page == "Home" {
            return self.new_episodes();
        }
        if name == "Friends watching" {
            return Arc::new(
                self.friends
                    .titles
                    .iter()
                    .filter(|a| self.lib.show_adult || !a.adult)
                    .cloned()
                    .collect(),
            );
        }
        if self.page == "Lists" || name == "Continue watching" {
            if let Some(rows) = self.local_shelves.get(name) {
                return rows.clone();
            }
            let mut rows: Vec<_> = self
                .lib
                .entries
                .values()
                .filter(|e| self.lib.show_adult || !e.anime.adult)
                .filter(|e| match name {
                    "Favorites" => e.favorite,
                    "Continue watching" => e.recent(),
                    n => {
                        STATUSES
                            .iter()
                            .any(|(s, label)| *label == n && e.status == *s)
                            || e.lists.iter().any(|l| l == n)
                    }
                })
                .collect();
            if name == "Continue watching" {
                rows.sort_by_cached_key(|e| {
                    if let Some(edit) = e.last_edit() {
                        return (false, std::cmp::Reverse(e.edits.records[&edit.id].updated));
                    }
                    let played = e.last_played();
                    let when = played
                        .and_then(|n| e.episode_updated.get(&n).copied())
                        .unwrap_or(e.updated.saturating_mul(1000));
                    (played.is_none(), std::cmp::Reverse(when))
                });
            } else {
                rows.sort_by_key(|e| std::cmp::Reverse(e.updated));
            }
            let rows = Arc::new(
                rows.into_iter()
                    .map(|e| e.anime.clone())
                    .collect::<Vec<_>>(),
            );
            self.local_shelves.insert(name.to_owned(), rows.clone());
            return rows;
        }
        if let Some(rows) = self.shelves.get(name) {
            return rows.clone();
        }
        if name == "Trending" {
            return self.trending.clone();
        }
        Arc::new(
            self.trending
                .iter()
                .filter(|a| self.lib.show_adult || !a.adult)
                .filter(|a| name == "Trending" || a.genres.iter().any(|g| g == name))
                .cloned()
                .collect(),
        )
    }
    fn home_shelves(&mut self, ui: &mut Ui) {
        let mut personal = false;
        let mut populated = false;
        for name in self.lib.home_order() {
            if !personal && name != "Continue watching" {
                populated |= self.personal_shelves(ui);
                personal = true;
            }
            if self.lib.hidden.contains(&name) {
                continue;
            }
            let items = self.shelf_items(&name);
            if !items.is_empty() {
                self.cards(ui, &items, &name, false);
                populated = true;
            } else if !matches!(
                name.as_str(),
                "Continue watching" | "New episodes" | "Friends watching" | "Trending"
            ) && !self.shelves.contains_key(&name)
                && ui.next_widget_position().y < ui.clip_rect().bottom() + 180.
            {
                // Empty genres still need their first page. Keep the same
                // visibility and concurrency limits as the populated shelves.
                self.fetch_shelf(ui.ctx(), &name, 1);
            }
        }
        if !populated {
            if !self.shelf_pending.is_empty() {
                ui.weak(format!("{}  Loading", dialogs::loading_marker(ui.ctx())));
            } else {
                library_tools::empty(
                    ui,
                    "Home",
                    "No titles to show",
                    "Browse for a title or choose more shelves.",
                );
            }
        }
    }

    fn cards(&mut self, ui: &mut Ui, items: &[Anime], shelf: &str, grid: bool) {
        let popup_open = egui::Popup::is_any_open(ui.ctx());
        let available = ui.available_width();
        let (cols, width, gap) = chrome::poster_grid(ui.ctx().content_rect().width(), available);
        let key = (self.page.clone(), shelf.to_owned());
        // Keep the first visible title on screen if zoom or resize changes the row size.
        let page_size = cols;
        let offset = self.offsets.get(&key).copied().unwrap_or(0);
        let mut start = offset.min(items.len().saturating_sub(1)) / page_size * page_size;
        let regular_list = self.page == "Lists"
            && shelf != "Friends watching"
            && !self.lib.lists.iter().any(|l| l == shelf);
        let shelf_rect = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(available, width * 1.5 + 134.),
        );
        let special = self.page == "Home" && self.picks.special(shelf);
        let genre = self.page == "Home"
            && !special
            && !matches!(
                shelf,
                "Trending" | "Continue watching" | "Friends watching" | "New episodes"
            );
        let remote = genre || (self.page == "Home" && shelf == "Trending");
        if remote && ui.is_rect_visible(shelf_rect.expand(180.)) {
            if genre && !self.shelves.contains_key(shelf) {
                self.fetch_shelf(ui.ctx(), shelf, 1);
            } else if items.len() >= 45 && start + page_size >= items.len() {
                self.fetch_shelf(ui.ctx(), shelf, (items.len() / 45 + 1) as u32);
            }
        }
        let hovered = ui.rect_contains_pointer(shelf_rect);
        let list = self.page == "Lists";
        let all = list && items.len() > page_size && self.expanded_lists.contains(shelf);
        if !shelf.is_empty() {
            let dice_visible = !grid && !items.is_empty() && (shelf != "New episodes" || list);
            let custom = list && self.lib.lists.iter().any(|l| l == shelf);
            let page_controls = !list || items.len() > page_size;
            let actions_width = if grid {
                0.
            } else if list {
                (if page_controls { 161. } else { 0. }) + if custom { 41. } else { 0. }
            } else {
                170.
            };
            let count = (list && !items.is_empty()).then(|| {
                ui.painter().layout_no_wrap(
                    items.len().to_string(),
                    egui::FontId::proportional(13.),
                    ui.visuals().weak_text_color(),
                )
            });
            let count_width = count.as_ref().map_or(0., |n| n.size().x + 9.);
            let mut job = egui::text::LayoutJob::simple_singleline(
                if shelf == "Trending" && items.first().is_some_and(|a| a.catalog_only) {
                    "Top rated"
                } else {
                    shelf
                }
                .into(),
                chrome::bold(19.),
                ui.visuals().text_color(),
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(
                (available - count_width - if dice_visible { 32. } else { 0. }).max(1.),
            );
            let label = ui.fonts_mut(|f| f.layout_job(job));
            let stack =
                label.size().x + count_width + actions_width + if dice_visible { 36. } else { 8. }
                    > available;
            let (mut header, _) = ui.allocate_exact_size(
                egui::vec2(available, if list { 38. } else { 34. }),
                egui::Sense::hover(),
            );
            let title = egui::Rect::from_min_size(
                header.left_center() - egui::vec2(0., label.size().y * 0.5),
                label.size(),
            );
            if label.elided {
                ui.interact(
                    title,
                    ui.id().with(("shelf title", shelf)),
                    egui::Sense::hover(),
                )
                .on_hover_text(shelf);
            }
            ui.painter()
                .galley(title.min, label, ui.visuals().text_color());
            if let Some(n) = count {
                ui.painter().galley(
                    title.right_center() + egui::vec2(9., -n.size().y / 2.),
                    n,
                    ui.visuals().weak_text_color(),
                );
            }
            if stack && !grid {
                header = ui
                    .allocate_exact_size(egui::vec2(available, 38.), egui::Sense::hover())
                    .0;
            }
            if dice_visible {
                let dice_rect = egui::Rect::from_center_size(
                    title.right_center() + egui::vec2(16. + count_width, 0.),
                    egui::vec2(26., 30.),
                );
                let dice = ui
                    .interact(
                        dice_rect,
                        ui.id().with(("dice", shelf)),
                        egui::Sense::click(),
                    )
                    .on_hover_text("Play a random title");
                let opacity = chrome::transition(
                    ui.ctx(),
                    dice.id.with("fade"),
                    hovered || dice.has_focus(),
                    0.12,
                );
                let dice_hover = chrome::transition(
                    ui.ctx(),
                    dice.id.with("accent"),
                    dice.hovered() || dice.has_focus(),
                    0.12,
                );
                chrome::icon(
                    ui,
                    "Dice",
                    dice_rect.center(),
                    ui.visuals()
                        .text_color()
                        .lerp_to_gamma(ui.visuals().hyperlink_color, dice_hover)
                        .gamma_multiply(opacity),
                );
                if dice.clicked() {
                    let mut bytes = [0; 4];
                    if getrandom::fill(&mut bytes).is_ok() {
                        let anime = items[u32::from_le_bytes(bytes) as usize % items.len()].clone();
                        if shelf == "Continue watching"
                            || self
                                .lib
                                .entries
                                .get(&anime.id)
                                .is_some_and(|e| e.last_edit().is_some())
                        {
                            self.continue_card(ui.ctx(), anime);
                        } else {
                            let ep = self
                                .lib
                                .entries
                                .get(&anime.id)
                                .map_or(1, |e| e.shuffle_episode());
                            self.start_from_shelf(ui.ctx(), anime, ep);
                        }
                    }
                }
            }
            if !grid {
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("actions", shelf))
                        .max_rect(header)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    |ui| {
                        let step = |ui: &mut Ui, next: bool, enabled: bool| {
                            let label = if next {
                                "Next titles"
                            } else {
                                "Previous titles"
                            };
                            chrome::square(
                                ui,
                                if next { "Next" } else { "Previous" },
                                label,
                                enabled,
                            )
                        };
                        if page_controls
                            && !all
                            && step(ui, true, start + page_size < items.len()).clicked()
                        {
                            start = (start + page_size)
                                .min(items.len().saturating_sub(1) / page_size * page_size);
                        }
                        if page_controls && !all && step(ui, false, start > 0).clicked() {
                            start = start.saturating_sub(page_size);
                        }
                        if list {
                            if page_controls
                                && chrome::quiet_button(
                                    ui,
                                    if all { "Show less" } else { "View all" },
                                    false,
                                )
                            {
                                if all {
                                    self.expanded_lists.remove(shelf);
                                } else {
                                    self.expanded_lists.insert(shelf.into());
                                }
                            }
                            if custom {
                                self.list_actions(ui, shelf);
                            }
                        } else if shelf == "New episodes" {
                            if chrome::quiet_button(ui, "Calendar", true) {
                                self.open_calendar();
                            }
                        } else if special {
                            if chrome::quiet_button(
                                ui,
                                if shelf.starts_with("Pinned · ") {
                                    "View more"
                                } else {
                                    "Manage"
                                },
                                true,
                            ) {
                                self.manage_shelf(ui.ctx(), shelf);
                            }
                        } else if chrome::quiet_button(ui, "View more", true) {
                            if remote {
                                self.page = "Browse".into();
                                self.query.clear();
                                self.search.clear();
                                self.pageno = 1;
                                self.discover.filters = Default::default();
                                if genre {
                                    self.discover.filters.genre = shelf.to_owned();
                                    self.search = self.discover.filters.query("");
                                    self.query.clone_from(&self.search);
                                }
                                self.load_catalog(ui.ctx());
                            } else {
                                self.page = "Lists".into();
                                self.expanded = Some(shelf.into());
                                self.expanded_lists.insert(shelf.into());
                            }
                        }
                    },
                );
                self.offsets.insert(key, start);
            }
            ui.add_space(10.);
            if !list {
                ui.separator();
                ui.add_space(11.);
            }
        }
        if items.is_empty() {
            if self.shelf_pending.contains(shelf) {
                ui.weak("Loading…");
            } else if self.page == "Lists" {
                ui.add_space(14.);
                ui.add_sized(
                    [width, 40.],
                    egui::Label::new(egui::RichText::new("No anime here.").weak()).wrap(),
                );
                ui.add_space(12.);
            } else if !shelf.is_empty() || !self.loading {
                ui.weak("No anime here.");
            }
            ui.add_space(32.);
            return;
        }
        let mut chosen = None;
        let mut resume = false;
        let mut draw = |ui: &mut Ui, a: &Anime| {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 4.;
                let (rect, cover) =
                    ui.allocate_exact_size(egui::vec2(width, width * 1.5), egui::Sense::click());
                let card = egui::Rect::from_min_max(rect.min, rect.max + egui::vec2(0., 62.));
                let hover = ui.rect_contains_pointer(card)
                    || cover.has_focus()
                    || ui.memory(|m| m.has_focus(cover.id.with("edit")));
                let t = chrome::transition(ui.ctx(), cover.id.with(a.id), hover, 0.18);
                ui.painter().rect_filled(rect, 4., ui.visuals().window_fill);
                self.poster(ui, a, rect, 1. + 0.025 * t);
                cover.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        if shelf == "Continue watching" {
                            format!("Resume {}", a.title)
                        } else {
                            a.title.clone()
                        },
                    )
                });
                if cover.gained_focus() {
                    cover.scroll_to_me(None);
                }
                let cover = cover.on_hover_cursor(egui::CursorIcon::PointingHand);
                if (shelf == "Continue watching"
                    || (list && !self.lib.lists.iter().any(|l| l == shelf))
                        && self
                            .lib
                            .entries
                            .get(&a.id)
                            .is_some_and(|e| !e.status.is_empty()))
                    && !popup_open
                    && !self.lib.private
                    && chrome::poster_edit(ui, &cover, t)
                {
                    self.edit_watch(a);
                }
                let mut right = cover.rect.right() - 6.;
                if (!list || shelf == "Friends watching")
                    && shelf != "Continue watching"
                    && a.score > 0
                {
                    let galley = ui.painter().layout_no_wrap(
                        format!("{}%", a.score),
                        egui::FontId::proportional(10.),
                        Color32::WHITE,
                    );
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(right - galley.size().x - 10., cover.rect.bottom() - 23.),
                        egui::vec2(galley.size().x + 10., 17.),
                    );
                    ui.painter().rect_filled(
                        rect,
                        3.,
                        Color32::from_rgba_unmultiplied(16, 21, 16, 219),
                    );
                    ui.painter()
                        .galley(rect.min + egui::vec2(5., 1.), galley, Color32::WHITE);
                    right = rect.left() - 5.;
                }
                let mut avatar = None;
                if ui.is_rect_visible(rect)
                    && let Some(names) = self.friends.users.get(&a.id).cloned()
                {
                    let step = if names.len() > 4 { 16. } else { 28. };
                    for (i, name) in names.into_iter().enumerate() {
                        let r = egui::Rect::from_min_size(
                            cover.rect.left_bottom() + egui::vec2(7. + i as f32 * step, -32.),
                            egui::vec2(25., 25.),
                        );
                        if r.right() > right {
                            break;
                        }
                        ui.painter()
                            .circle_filled(r.center(), 12.5, Color32::from_rgb(53, 51, 69));
                        ui.painter().text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            name.chars().next().unwrap_or('?'),
                            egui::FontId::proportional(12.),
                            Color32::WHITE,
                        );
                        if let Some((uid, url)) = self.friends.avatars.get(&name).cloned() {
                            self.picture(ui, uid | (1 << 63), &url, r.shrink(1.), 12);
                        }
                        if ui.rect_contains_pointer(r) {
                            // The last avatar drawn owns the overlapping pixels.
                            avatar = Some((r, name));
                        }
                    }
                }
                if let Some((r, name)) = avatar {
                    if !popup_open && !cover.secondary_clicked() {
                        chrome::friend_label(ui, r, &name);
                    }
                } else if !popup_open && cover.hovered() {
                    cover.clone().on_hover_text(&a.title);
                }
                ui.add_space(4.);
                let mut job = egui::text::LayoutJob::simple(
                    a.title.clone(),
                    chrome::bold(12.5),
                    Color32::PLACEHOLDER,
                    width,
                );
                job.wrap.max_rows = 2;
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let height = if shelf == "Continue watching" {
                    36.
                } else {
                    galley.size().y
                };
                let (r, label) =
                    ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
                ui.painter().galley(
                    r.left_center() - egui::vec2(0., galley.size().y / 2.),
                    galley,
                    if shelf == "Continue watching" && label.hovered() {
                        ui.visuals().hyperlink_color
                    } else {
                        ui.visuals().text_color()
                    },
                );
                label.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &a.title)
                });
                let label = label.on_hover_cursor(egui::CursorIcon::PointingHand);
                let mut card_response = cover.clone().union(label.clone());
                if !popup_open && (cover.clicked() || label.clicked()) {
                    resume = cover.clicked() && shelf == "Continue watching";
                    chosen = Some(a.clone());
                }
                if (list || shelf == "Continue watching") && ui.is_rect_visible(card) {
                    self.request_cached_title(ui.ctx(), a, shelf == "Continue watching");
                }
                let meta = if list && self.lib.lists.iter().any(|l| l == shelf) {
                    String::new()
                } else if special && let Some(s) = self.picks.caption(shelf, a.id) {
                    s
                } else if list && !matches!(shelf, "Friends watching" | "Continue watching") {
                    self.lib.entries.get(&a.id).map_or_else(String::new, |e| {
                        shelves::list_caption(e, self.lib.spoiler_protection, self.pace_cuts())
                    })
                } else if shelf == "Continue watching" {
                    self.lib
                        .entries
                        .get(&a.id)
                        .map(|e| {
                            shelves::continue_caption(
                                e,
                                self.lib.spoiler_protection,
                                self.pace_cuts(),
                            )
                        })
                        .unwrap_or_default()
                } else {
                    let format = discover::format_name(&a.format);
                    [
                        format.to_owned(),
                        if a.year > 0 {
                            a.year.to_string()
                        } else {
                            String::new()
                        },
                    ]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join("   ·   ")
                };
                if !meta.is_empty() {
                    let mut job = egui::text::LayoutJob::simple(
                        meta,
                        egui::FontId::proportional(11.),
                        ui.visuals().weak_text_color(),
                        width,
                    );
                    job.wrap.max_rows = if regular_list || special || shelf == "Continue watching" {
                        2
                    } else {
                        1
                    };
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let (area, info) = ui.allocate_exact_size(
                        egui::vec2(width, galley.size().y),
                        egui::Sense::click(),
                    );
                    info.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, galley.text())
                    });
                    ui.painter()
                        .galley(area.min, galley, ui.visuals().weak_text_color());
                    let info = info.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if !popup_open && info.clicked() {
                        resume = shelf == "Continue watching";
                        chosen = Some(a.clone());
                    }
                    card_response = card_response.union(info);
                }
                self.card_menu(&card_response, a, shelf);
            });
        };
        let shown = if grid || all {
            items
        } else {
            &items[start..items.len().min(start + page_size)]
        };
        for (i, row) in shown.chunks(cols).enumerate() {
            if i > 0 {
                ui.add_space(27.);
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for a in row {
                    draw(ui, a)
                }
            });
        }
        if let Some(a) = chosen {
            if resume {
                self.continue_card(ui.ctx(), a);
            } else {
                self.select(a);
            }
        }
        ui.add_space(if list {
            28.
        } else if shelf == "Continue watching" {
            62.
        } else {
            35.
        });
    }
    fn play(&mut self, item: Item, source: &std::ffi::OsStr) {
        if !self.session_allows(&item) {
            self.source_error("Leave Watch together before playing a different video.".into());
            return;
        }
        self.stop();
        let local_stamp = match &item {
            Item::Local(path) => {
                self.cancel_source();
                self.recovery = Default::default();
                crate::library::FileStamp::read(path)
            }
            _ => None,
        };
        let (title, pos) = match &item {
            Item::Edit(a, edit, _) => (
                format!("{} · {}", edits::name(a.id).unwrap(), edit.label(false)),
                self.lib
                    .entries
                    .get(&a.id)
                    .and_then(|e| e.edits.records.get(&edit.id))
                    .map_or(0., |r| r.position),
            ),
            Item::Series(a, ep) => (
                format!("{} · Episode {ep}", a.title),
                self.lib
                    .entries
                    .get(&a.id)
                    .filter(|e| {
                        !e.sources.get(ep).is_some_and(|(hash, _, old)| {
                            self.torrent
                                .as_ref()
                                .is_some_and(|t| t.hash.eq_ignore_ascii_case(hash))
                                && self.file_choice != Some(*old)
                        })
                    })
                    .and_then(|e| e.positions.get(ep))
                    .copied()
                    .unwrap_or(0.),
            ),
            Item::Local(p) => (
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                self.lib.local_resume(p, local_stamp),
            ),
        };
        let offer_catchup = pos >= 30.
            && !self.lib.private
            && self.source_switch.is_none()
            && self.recovery.position.is_none()
            && self.moment_start(&item, local_stamp).is_none()
            && !self.together.connected()
            && match &item {
                Item::Series(a, n) => self
                    .lib
                    .entries
                    .get(&a.id)
                    .and_then(|e| e.episode_updated.get(n).copied()),
                Item::Edit(a, edit, _) => self
                    .lib
                    .entries
                    .get(&a.id)
                    .and_then(|e| e.edits.records.get(&edit.id).map(|r| r.updated)),
                Item::Local(_) => None,
            }
            .is_some_and(|ms| ms > 0 && now().saturating_sub(ms / 1000) >= 48 * 3600);
        let pos = self.source_switch.as_ref().map_or_else(
            || {
                self.together
                    .position()
                    .or_else(|| self.moment_start(&item, local_stamp))
                    .or(self.recovery.position)
                    .unwrap_or_else(|| self.lib.player.resume(pos))
            },
            |s| if s.wrong { 0. } else { s.original.position },
        );
        // Start a replacement paused until both the video and its window are ready.
        let paused = self.together.connected() || self.source_switch.is_some();
        if !self.lib.private {
            self.playback.restore(&self.lib, item.series_id());
        }
        let speed = self.together.rate().unwrap_or(self.playback.speed);
        let source_audio = self.source_audio_choice();
        let episodes = match &item {
            Item::Edit(..) => true,
            Item::Series(a, _) => a.row_count() > 1,
            Item::Local(path) => {
                self.local.files().take(2).count() > 1 && self.local.files().any(|p| p == path)
            }
        };
        match Player::start(
            source,
            &title,
            &self.lib,
            PlaybackOptions {
                start: pos,
                offer_catchup,
                speed,
                subtitle: self.playback.subtitle.as_deref(),
                audio: source_audio.as_deref().or(self.playback.audio.as_deref()),
                adjustments: self.lib.private.then_some(&self.playback.adjustments),
                episodes: episodes || self.can_use_queue(),
                series_id: item.series_id(),
                edited: matches!(item, Item::Edit(..)),
                next: self.has_next_video(&item),
                together: self.together.connected(),
                paused,
            },
            self.parent,
            self.repaint.clone(),
        ) {
            Ok(player) => {
                self.recovery.reset_clock();
                self.source_language.clear();
                self.dialog = None;
                self.playing = Some(Playing {
                    shared: self.together.connected(),
                    phone: false,
                    phone_skip: None,
                    player,
                    edit_stream: None,
                    edit_url: None,
                    local_stamp,
                    item,
                    private: self.lib.private,
                    position: pos,
                    duration: 0.,
                    end: false,
                    markers_requested: false,
                    stats_open: false,
                    stats_due: Instant::now(),
                    download_complete: false,
                    cursor: egui::CursorIcon::Default,
                    window_ready: false,
                    video_ready: false,
                    episode_panel_start: None,
                    panel_open: false,
                    control_label: String::new(),
                    temporary_replay: false,
                    defer_progress: None,
                    previews: Default::default(),
                    started: Instant::now(),
                    paused,
                    speed,
                    buffering: false,
                });
                self.send_window_state();
                self.notice = format!("Playing {title}");
            }
            Err(e) => self.source_error(e),
        }
    }
    fn record(&mut self) {
        self.record_together_history();
        let Some(p) = &self.playing else { return };
        if self.source_switch.is_some()
            || p.private
            || self.lib.private
            || self.personal.replaying(p)
            || !p.video_ready
            || p.duration <= 0.
        {
            return;
        }
        if p.shared && !self.can_record_shared(&p.item, p.position, p.end) {
            return;
        }
        let pos = if p.end { 0. } else { p.position };
        match &p.item {
            Item::Edit(a, edit, _) => {
                self.lib
                    .entry(a)
                    .record_edit(edit, p.position, p.duration, p.end);
            }
            Item::Local(path) => {
                self.lib.record_local(path, p.local_stamp, pos, p.duration);
            }
            Item::Series(a, ep) => {
                if let Some(t) = &self.torrent {
                    if self.lib.reported(a.id, *ep, &t.hash) {
                        return;
                    }
                    if let Some(row) = self
                        .results_rel
                        .iter()
                        .find(|r| r.hash.eq_ignore_ascii_case(&t.hash))
                    {
                        self.lib.player.save_release(row);
                    }
                }
                let e = self.lib.entry(a);
                if let (Some(t), Some(i)) = (&self.torrent, self.file_choice) {
                    e.sources.insert(*ep, (t.hash.clone(), t.download_id, i));
                }
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|selected| selected.id == a.id)
                    && let Some(row) = self.episode_data.rows.get(ep)
                    && crate::episodes::valid_title(&row.title).is_some()
                    && e.episode_titles.get(ep) != Some(&row.title)
                {
                    e.set_episode_title(*ep, row.title.clone());
                }
                e.record_episode(*ep, pos, p.duration, p.end);
                if (p.end || crate::library::past_watch_threshold(pos, p.duration))
                    && e.is_watched(*ep)
                {
                    self.check_filler_gap(a.id);
                }
            }
        }
        self.dirty = true;
        self.smart_recorded();
    }
    fn stop(&mut self) {
        self.preparation = Default::default();
        self.record();
        self.group.end_video();
        self.playing = None;
    }
    fn reset_diagnostics(&mut self) {
        self.feedback = Default::default();
        self.log = Default::default();
        if !self.lib.private && !self.gate.is_guest() {
            self.log = crate::diagnostics::Log::open(&self.root, self.profiles.active);
        }
    }
    fn log_result(&self, msg: &Msg) {
        use crate::diagnostics::Event;
        // Only record the result category. Errors can contain URLs, tokens and local paths.
        self.log.record(match msg {
            Msg::Home(_, Ok(_)) => Event::HomeReady,
            Msg::Home(_, Err(_)) => Event::HomeFailed,
            Msg::Catalog(_, Err(_)) => Event::CatalogFailed,
            Msg::Details(_, _, Err(_)) => Event::DetailsFailed,
            Msg::Releases(_, Ok(items)) if items.is_empty() => Event::NoSources,
            Msg::Releases(_, Ok(_)) => Event::SourceReady,
            Msg::Releases(_, Err(_)) => Event::SourceFailed,
            Msg::Files(_, Err(_)) => Event::FilesFailed,
            Msg::Ready(_, Ok(_)) => Event::StreamReady,
            Msg::Ready(_, Err(_)) => Event::StreamFailed,
            Msg::EditSource(_, _, Err(_)) => Event::EditSourceFailed,
            Msg::EditFile(_, Err(_)) => Event::EditFileFailed,
            Msg::Account(_, Ok(_)) => Event::SyncFinished,
            Msg::Account(_, Err(_)) => Event::SyncFailed,
            Msg::CacheCleared(Ok(_)) => Event::CacheCleared,
            Msg::CacheCleared(Err(_)) => Event::CacheFailed,
            _ => return,
        });
    }
    fn tick(&mut self, ctx: &Context) {
        use crate::diagnostics::Event;
        if Instant::now() >= self.next_catalog_check {
            self.refresh_index();
        }
        self.transfer_tick(ctx);
        while let Ok(msg) = self.rx.try_recv() {
            if !self.gate.locked() {
                self.log_result(&msg);
            }
            match msg {
                Msg::StreamCleanup(Some(message))
                    if self.dialog.is_none() && self.notice.is_empty() =>
                {
                    self.notice = message.into();
                }
                Msg::Discussion(id, n, result) => self.receive_discussion(id, n, result),
                Msg::Recommendation(id, a) => self.accept_recommendation(id, a),
                Msg::Picks(request, data) => self.receive_picks(request, data),
                Msg::Credits(data) => self.receive_credits(data),
                Msg::Portrait(dir, id, ok) => self.receive_portrait(ctx, dir, id, ok),
                Msg::CacheCleared(result) => {
                    if result.is_ok() {
                        self.offline = catalog::offline::Store::new(&self.root);
                    }
                    self.notice = match result {
                        Ok(()) => "Temporary files cleared.".into(),
                        Err(err) => format!("Could not clear the cache: {err}"),
                    }
                }
                Msg::Account(provider, result) => self.account_result(provider, result),
                Msg::DiscordInvite(code) => self.discord_invite(ctx, code),
                Msg::SessionMedia(g, r) if g == self.generation => self.session_media(ctx, r),
                Msg::Friends(user, res) => {
                    self.friend_busy = false;
                    if self.lib.public_user.trim() == user {
                        match res {
                            Ok(f) => {
                                if let Ok(b) = serde_json::to_vec(&(&user, &f)) {
                                    let _ = fs::write(self.root.join("friends.json"), b);
                                }
                                self.friends = f;
                            }
                            Err(e) => self.notice = e,
                        }
                    }
                }
                Msg::Home(revision, result) if revision == self.shelf_revision => {
                    self.shelf_pending.remove("Trending");
                    match result {
                        Ok(items) => {
                            if items.first().is_none_or(|a| !a.catalog_only)
                                && let Ok(bytes) = serde_json::to_vec(&items)
                            {
                                let _ = fs::write(
                                    self.root.join(if self.lib.show_adult {
                                        "trending-all.json"
                                    } else {
                                        "trending.json"
                                    }),
                                    bytes,
                                );
                            }
                            self.invalidate_lists();
                            self.trending = Arc::new(items);
                        }
                        Err(e) if self.trending.is_empty() && crate::network::status().is_ok() => {
                            self.notice = format!("Could not load trending titles: {e}")
                        }
                        _ => {}
                    }
                }
                Msg::Shelf(rev, name, page, result) if rev == self.shelf_revision => {
                    self.shelf_pending.remove(&name);
                    if let Ok(mut rows) = result {
                        if rows.len() < 45 {
                            self.shelf_end.insert(name.clone());
                        }
                        let dst = if name == "Trending" {
                            self.invalidate_lists();
                            &mut self.trending
                        } else {
                            self.shelves.entry(name).or_default()
                        };
                        if page == 1 {
                            *dst = Arc::new(rows);
                        } else {
                            Arc::make_mut(dst).append(&mut rows);
                        }
                    } else {
                        self.shelf_end.insert(name);
                    }
                }
                Msg::FilterOptions(result) => {
                    self.discover.options_loading = false;
                    match result {
                        Ok(options) => self.discover.options = Some(options),
                        Err(e) => self.notice = format!("Could not load filter options: {e}"),
                    }
                }
                Msg::Changes(result) => self.changes.append(result),
                Msg::Suggestions(id, result) if id == self.discover.revision => {
                    self.discover.matches = Some(result);
                }
                Msg::EpisodeMatches(id, rows) if id == self.catalog_id => {
                    self.discover.receive_episodes(rows)
                }
                Msg::Catalog(id, result) if id == self.catalog_id => {
                    self.loading = false;
                    match result {
                        Ok(data) => {
                            let (items, last, more) = data.into_parts(self.pageno);
                            self.discover.more = more;
                            self.discover.last = last;
                            self.results = Arc::new(items);
                        }
                        Err(e) => {
                            self.discover.failed = true;
                            self.discover.more = false;
                            self.notice = format!("Could not load AniList: {e}");
                        }
                    }
                }
                Msg::Details(id, continuing, result)
                    if self.selected.as_ref().is_some_and(|a| a.id == id) =>
                {
                    if let Some(request) = continuing {
                        if request != self.generation || self.dialog != Some(Dialog::Continuing) {
                            continue;
                        }
                        self.dialog = None;
                    }
                    if let Ok((mut details, episodes)) = result {
                        if !details.catalog_only
                            && !self.lib.private
                            && let Some(entry) = self.lib.entries.get_mut(&id)
                            && entry.anime.matches_official(&details)
                        {
                            // A cached detail page can improve the display during
                            // an outage. Only account sync can clear this flag.
                            let pending = entry.anime.catalog_only;
                            entry.anime = details.clone();
                            entry.anime.catalog_only = pending;
                            self.dirty = true;
                        }
                        if let Some(current) = self.selected.as_ref() {
                            if details.description.is_empty() {
                                details.description.clone_from(&current.description);
                            }
                            if details.cover.is_empty() {
                                details.cover.clone_from(&current.cover);
                            }
                            if current.mal != details.mal {
                                self.episode_data.lookup = Default::default();
                                self.episode_data.pages.clear();
                                self.episode_data.rows.clear();
                            }
                        }
                        let valid = crate::episodes::fits_title(&details, &episodes);
                        self.selected = Some(Arc::new(details));
                        if valid {
                            self.receive_episode_rows(id, episodes, false);
                        }
                        if self.from_shelf && continuing.is_none() {
                            self.request_playing_title(ctx);
                        }
                        if self.dialog.is_none() && self.playing.is_none() {
                            self.set_query();
                        }
                    } else if let Some(a) = self.selected.clone() {
                        self.episode_page(ctx, &a, crate::episodes::metadata::page(self.ep));
                    }
                    if continuing.is_some() {
                        // A cached title can still be played if its metadata request failed.
                        self.play_episode(ctx);
                        continue;
                    }
                    self.request_filler(ctx);
                }
                Msg::Labels(id, labels) => {
                    if self.selected.as_ref().is_some_and(|a| a.id == id) {
                        self.episode_data.labels = labels;
                        self.episode_data.labels_ready = true;
                        self.check_filler_gap(id);
                        self.refresh_batch();
                        self.refresh_play_plan();
                    } else {
                        // The viewer can leave the page before the reply arrives.
                        self.dirty |= self.lib.check_pending_episodes(
                            id,
                            &crate::episodes::State {
                                labels,
                                ..Default::default()
                            },
                        );
                    }
                }
                Msg::Episodes(id, lookup, data)
                    if Arc::ptr_eq(&lookup, &self.episode_data.lookup)
                        && self.selected.as_ref().is_some_and(|a| a.id == id) =>
                {
                    if let Some(a) = self.selected.as_mut() {
                        let a = Arc::make_mut(a);
                        if a.description.is_empty() {
                            a.description = data.description;
                        }
                        if a.cover.is_empty() && Self::picture_url(&data.cover) {
                            a.cover = data.cover;
                        }
                        if a.catalog_only
                            && a.episode_total().is_none()
                            && a.airing_status == "RELEASING"
                        {
                            a.episodes = a.episodes.max(data.aired);
                        }
                    }
                    if !data.rows.is_empty() {
                        self.receive_episode_rows(id, data.rows, true);
                    }
                }
                Msg::CachedTitle(id, ep, title) => {
                    self.title_jobs = self.title_jobs.saturating_sub(1);
                    if let Some(title) = title
                        && !self.lib.private
                        && let Some(entry) = self.lib.entries.get_mut(&id)
                        && crate::episodes::save_title(entry, ep, &title)
                    {
                        self.dirty = true;
                        self.send_video_heading();
                    }
                }
                Msg::EpisodeStill(dir, id, success) => self.receive_still(ctx, dir, id, success),
                Msg::Cover(id, img) => {
                    self.pending.remove(&id);
                    if let Some(i) = img {
                        if self.covers.len() >= 240
                            && let Some(k) = self
                                .covers
                                .iter()
                                .min_by_key(|(_, (_, frame))| *frame)
                                .map(|(&id, _)| id)
                        {
                            self.covers.remove(&k);
                        }
                        self.covers.insert(
                            id,
                            (
                                ctx.load_texture(format!("cover-{id}"), i, Default::default()),
                                ctx.cumulative_frame_nr(),
                            ),
                        );
                    } else {
                        self.failed.insert(id);
                    }
                }
                Msg::Releases(g, r) if g == self.generation => match r {
                    Ok(mut rows) => {
                        rows.retain(|r| !self.lib.hide_zero_seeds || r.seeds > 0);
                        if !self.together.connected()
                            && let Some(a) = &self.selected
                        {
                            self.lib.source_policy(a.id, self.ep).filter(&mut rows);
                        }
                        self.matched_releases = rows.partition_point(|r| r.target.is_some());
                        self.results_rel = rows;
                        self.notice = format!("{} matching releases", self.matched_releases);
                        if self.dialog == Some(Dialog::Sources) {
                            self.show_releases();
                        } else if self.dialog == Some(Dialog::Finding) {
                            self.next_source(format!(
                                "No source matched episode {} and your quality settings.",
                                self.ep
                            ));
                        }
                    }
                    Err(e) => self.source_error(format!("Release search failed: {e}")),
                },
                Msg::Prepared(ticket, step) if ticket == self.preparation.ticket => {
                    self.preparation_step(ctx, step)
                }
                Msg::Stats(g, Ok(stats)) if g == self.generation => {
                    if let (Some(p), Some(t)) = (&mut self.playing, &self.torrent) {
                        if p.stats_open {
                            let name = self
                                .results_rel
                                .iter()
                                .find(|r| r.hash == t.hash)
                                .map(|r| r.title.as_str())
                                .unwrap_or("Saved source");
                            let data = serde_json::json!({
                                "peers":stats["live"]["snapshot"]["peer_stats"]["live"],
                                "speed":stats["live"]["download_speed"]["human_readable"],
                                "name":name,
                                "bytes":stats["progress_bytes"],
                                "total":stats["total_bytes"]
                            });
                            let _ = p.player.control(serde_json::json!([
                                "script-message",
                                "nen-stats",
                                data.to_string()
                            ]));
                        }
                        p.download_complete = stats["finished"] == true;
                        if p.download_complete
                            && self.lib.prepare_next
                            && !self.together.connected()
                        {
                            self.prepare_next(ctx);
                        }
                    }
                }
                Msg::EditSource(g, i, r) if g == self.generation => self.edit_resolved(ctx, i, r),
                Msg::EditFile(g, r) if g == self.generation => self.edit_file(ctx, r),
                Msg::Ready(g, r) if g == self.generation => match r {
                    Ok(url) => {
                        if let Some(a) = self.selected.as_deref().cloned() {
                            self.play(Item::Series(a, self.ep), url.as_ref());
                        }
                    }
                    Err(e) => self.retry_source(ctx, e),
                },
                Msg::Files(g, r) if g == self.generation => {
                    self.polling = false;
                    // Give the local service time to start. A failed manual
                    // inspection should then offer a retry without a 90 s wait.
                    if !self.auto_source
                        && r.as_ref().is_err_and(|e| e != "Waiting for metadata")
                        && self
                            .waiting
                            .is_some_and(|t| t.elapsed() >= Duration::from_secs(3))
                    {
                        self.retry_source(
                            ctx,
                            "Could not read the episode files. Choose another source.".into(),
                        );
                    } else if let Ok(files) = r {
                        self.waiting = None;
                        self.notice = if files.is_empty() {
                            "This release has no video files."
                        } else {
                            "Select a video file."
                        }
                        .into();
                        if let Some(i) = self.match_source_file(&files) {
                            self.stream(ctx, i);
                        } else if self.auto_source {
                            self.retry_source(
                                ctx,
                                "No unique video file matched this episode.".into(),
                            );
                        } else if let Some(a) = &self.selected {
                            match catalog::sources::manual_choices(
                                a,
                                self.ep,
                                files,
                                self.together.connected(),
                            ) {
                                Ok(files) => self.files = files,
                                Err(e) => self.source_error(e),
                            }
                        }
                    }
                }
                Msg::Local(g, view) if g == self.local_generation => {
                    self.local.loaded(view);
                }
                _ => {}
            }
        }
        if let Some(t) = self.waiting {
            if t.elapsed() > Duration::from_secs(if self.auto_source { 15 } else { 90 })
                || self.torrent.as_mut().is_some_and(Torrent::exited)
            {
                self.retry_source(ctx, "Release unavailable. Try another source.".into());
            } else if !self.polling
                && let Some(s) = &self.torrent
            {
                let req = s.files_request();
                let g = self.generation;
                self.polling = true;
                self.work(ctx, move || {
                    thread::sleep(Duration::from_millis(250));
                    Msg::Files(g, req())
                });
            }
        }
        let mut actions = Vec::new();
        let mut completed = None;
        let can_recover = self.recovery_allowed();
        if let Some(p) = &mut self.playing {
            let exit = p.player.exit_status();
            let was_ended = p.end;
            let mut finish_outro = false;
            for event in p.player.events.try_iter() {
                match event {
                    Update::Action(a) if a == "finish-outro" => finish_outro = true,
                    Update::Action(a) if a == "stats" || a == "close-stats" => {
                        p.stats_open = a == "stats";
                        if p.stats_open {
                            p.stats_due = Instant::now();
                        }
                    }
                    Update::Action(a) if a == "show-cursor" => p.cursor = egui::CursorIcon::Default,
                    Update::Action(a) if a == "hide-cursor" => p.cursor = egui::CursorIcon::None,
                    Update::Action(a) if a == "scroll-cursor" => {
                        p.cursor = egui::CursorIcon::ResizeVertical;
                    }
                    Update::Action(a) if a.starts_with("speed-choice:") => {
                        // Only an explicit control can change the saved speed. A held
                        // key or a room rate can also change mpv's observed speed.
                        if !self.together.connected()
                            && let Ok(v) = a[13..].parse::<f64>()
                            && (0.25..=100.).contains(&v)
                        {
                            self.playback.speed = v;
                            if !p.private && !self.lib.private && self.source_switch.is_none() {
                                self.lib.choices_mut(p.item.series_id()).speed = Some(v);
                                self.dirty = true;
                            }
                        }
                    }
                    Update::Action(a) if a.starts_with("focus:") => {
                        p.control_label.clear();
                        p.control_label.extend(a[6..].chars().take(380));
                    }
                    Update::Action(a) if a == "typing:on" || a == "typing:off" => {
                        p.player.host.text_mode(a == "typing:on")
                    }
                    Update::Action(a) if a.starts_with("phone-skip:") => {
                        p.phone_skip = match a.as_str() {
                            "phone-skip:intro" => Some("intro"),
                            "phone-skip:outro" => Some("outro"),
                            "phone-skip:recap" => Some("recap"),
                            _ => None,
                        };
                    }
                    Update::Action(a) if a == "panel:open" || a == "panel:closed" => {
                        p.panel_open = a == "panel:open";
                        if !p.panel_open {
                            p.player.host.text_mode(false);
                        }
                    }
                    Update::Action(a)
                        if matches!(
                            a.as_str(),
                            "catchup:start" | "loop:on" | "catchup:end" | "loop:off"
                        ) =>
                    {
                        p.temporary_replay = matches!(a.as_str(), "catchup:start" | "loop:on");
                    }
                    Update::Action(a) if matches!(a.as_str(), "seek-window" | "seek-undone") => {
                        // Do not mark a title complete during the undo interval.
                        // Give mpv one position update after undoing the seek.
                        let seconds = if a == "seek-window" { 6 } else { 1 };
                        p.defer_progress = Some(Instant::now() + Duration::from_secs(seconds));
                    }
                    Update::Action(a) => actions.push(a),
                    Update::Pause(v) => p.paused = v,
                    Update::Speed(v) => p.speed = v,
                    Update::Subtitle(choice) => {
                        if !p.private && !self.lib.private && self.source_switch.is_none() {
                            self.lib.choices_mut(p.item.series_id()).subtitle =
                                Some(choice.clone());
                            self.dirty = true;
                        }
                        self.playback.subtitle = Some(choice);
                    }
                    Update::Buffering(v) => {
                        if !p.private && p.buffering != v {
                            self.log
                                .record(if v { Event::Buffering } else { Event::Resumed });
                        }
                        p.buffering = v;
                    }
                    Update::Volume(v) => {
                        let v = v.min(self.lib.max_volume);
                        if self.lib.volume != v {
                            self.lib.volume = v;
                            self.dirty = true;
                        }
                    }
                    Update::SourceBackdrop(image) => self.downloads.set_backdrop(ctx, image),
                    Update::WindowReady => p.window_ready = true,
                    Update::VideoReady => {
                        if !p.private && !p.video_ready {
                            self.log.record(Event::PlayerReady);
                        }
                        p.video_ready = true;
                        actions.push("video-ready".into());
                    }
                    Update::Position(n) => p.position = n,
                    Update::Duration(n) => p.duration = n,
                    Update::End => p.end = true,
                    Update::Error(e) => {
                        if !p.private {
                            self.log.record(Event::PlayerFailed);
                        }
                        self.notice = e;
                    }
                }
            }
            p.request_markers();
            let startup_limit = if matches!(p.item, Item::Edit(_, _, edition::RELEASE)) {
                Duration::from_secs(25)
            } else {
                Duration::from_secs(45)
            };
            let timeout = (!p.video_ready
                || !p.window_ready
                || matches!(p.item, Item::Edit(..)) && p.duration <= 0.
                || self.source_switch.is_some() && p.buffering)
                && p.started.elapsed() > startup_limit;
            let mismatched = matches!(p.item,Item::Edit(_,edit,_) if p.duration > 0. && !edit.matches_duration(p.duration));
            // A skip to the end has no remaining frame for mpv to report.
            // Use the normal completion path, including sleep and autoplay.
            let finish_outro = finish_outro
                && !p.shared
                && p.video_ready
                && p.duration > 0.
                && !mismatched
                && !timeout;
            if finish_outro {
                p.position = p.duration;
                p.end = true;
            }
            if p.end && !was_ended && !p.private {
                self.log.record(Event::PlayerEnd);
            }
            if timeout || mismatched || exit.is_some() || finish_outro {
                // Accept a missing end-file only at the last frame of a clean
                // exit. A seek, an interrupted stream or a badge is not enough.
                if !p.end
                    && let Item::Edit(_, edit, _) = p.item
                    && exit.is_some_and(|status| status.success())
                    && !timeout
                    && p.video_ready
                    && !p.paused
                    && !p.buffering
                    && p.defer_progress.is_none_or(|until| Instant::now() >= until)
                    && edit.at_last_frame(p.position, p.duration)
                {
                    p.end = true;
                }
                if let Item::Edit(_, edit, _) = p.item
                    && (mismatched
                        || timeout
                        || !p.video_ready
                        || !p.end
                        || p.position < p.duration - 5.)
                {
                    if p.video_ready && !mismatched {
                        self.recovery.position = Some(p.position);
                    }
                    self.stop();
                    self.edition.pending = Some(edit);
                    self.try_edit_source(ctx, None);
                    return;
                }
                if self.source_switch.is_some() || (!p.video_ready && self.torrent.is_some()) {
                    self.stop();
                    self.retry_source(ctx, "The stream did not start.".into());
                    return;
                }
                if can_recover && !p.end && !p.paused && p.video_ready {
                    self.recover_exit(ctx);
                    return;
                }
                if timeout {
                    self.notice = "The video did not start.".into();
                }
                if p.end {
                    completed = Some(p.item.clone());
                } else {
                    self.stop();
                    self.torrent = None;
                }
            } else if self.save_at.elapsed() > Duration::from_secs(5)
                && p.defer_progress
                    .is_none_or(|deadline| Instant::now() >= deadline)
            {
                self.record();
            }
        }
        self.confirm_source();
        if self
            .playing
            .as_ref()
            .is_some_and(|p| p.window_ready && p.video_ready)
        {
            self.recovery.position = None;
            self.confirm_personal_video();
        }
        self.sleep_tick(ctx);
        self.check_season_alerts();
        if let Some(item) = completed {
            self.playback_finished(ctx, item);
        }
        let preparing = self.lib.prepare_next
            && !self.lib.manual_source
            && self.torrent.is_some()
            && !self.together.connected()
            && self.playing.as_ref().is_some_and(|p| {
                self.before_break(&p.item)
                    && !p.download_complete
                    && p.stats_due <= Instant::now()
                    && self.first_queued().is_none()
                    && self.next_series(&p.item).is_some()
            });
        if let (Some(p), Some(t)) = (&mut self.playing, &self.torrent)
            && self.source_switch.is_none()
            && (p.stats_open || preparing)
            && p.stats_due <= Instant::now()
            && p.video_ready
        {
            p.stats_due = Instant::now() + Duration::from_secs(if p.stats_open { 1 } else { 5 });
            let req = t.stats_request();
            let g = self.generation;
            self.work(ctx, move || Msg::Stats(g, req()));
        }
        for action in actions {
            self.player_action(ctx, &action);
            if self.source_switch.is_some() {
                break;
            }
        }
        self.check_recovery(ctx);
        if self.dirty && self.save_at.elapsed() > Duration::from_millis(500) {
            self.save()
        }
        if !self.in_tray() && (self.waiting.is_some() || self.playing.is_some() || self.dirty) {
            ctx.request_repaint_after(Duration::from_millis(400));
        }
    }
    fn save(&mut self) {
        self.invalidate_lists();
        match self.lib.save(&crate::library::Profiles::path(
            &self.root,
            self.profiles.active,
        )) {
            Ok(()) => self.dirty = false,
            Err(e) => self.notice = format!("Could not save library: {e}"),
        }
        self.save_at = Instant::now();
    }
    fn send_video_heading(&self) {
        let Some(playing) = self.playing.as_ref().filter(|p| p.video_ready) else {
            return;
        };
        let (heading, subtitle) = match &playing.item {
            Item::Edit(anime, edit, _) => (
                edits::name(anime.id).unwrap(),
                edit.label(self.edit_titles(anime.id, edit)),
            ),
            Item::Local(path) => (
                path.parent()
                    .and_then(|p| p.file_name())
                    .and_then(|v| v.to_str())
                    .unwrap_or("Local files"),
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
            Item::Series(anime, ep) => {
                let label = crate::episodes::player_label(
                    *ep,
                    self.episode_title(anime.id, *ep),
                    self.lib.episode_names,
                );
                (anime.title.as_str(), label)
            }
        };
        let _ = playing.player.control(serde_json::json!([
            "script-message",
            "nen-heading",
            heading,
            subtitle
        ]));
    }
    fn send_window_state(&self) {
        if let Some(p) = &self.playing {
            let _ = p.player.control(serde_json::json!([
                "script-message",
                "nen-window",
                self.mini.to_string(),
                self.lib.pin.to_string(),
                self.repaint.pixels_per_point().to_string()
            ]));
        }
    }
    fn remember_window(&mut self) {
        if self.normal_window.is_none() {
            self.normal_window = crate::window::Placement::capture(self.parent);
        }
    }
    fn restore_window(&mut self, ctx: &Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        self.fullscreen = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::Normal,
        ));
        if self.mini {
            self.mini = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(720., 480.)));
            ctx.request_repaint();
            self.send_window_state();
        }
    }
    fn switching_episode(&self) -> bool {
        self.dialog == Some(Dialog::Panel(Panel::Advisory))
            || self.dialog.is_some_and(Dialog::is_source)
            || self.dialog == Some(Dialog::Watch) && matches!(self.watch, watch::Action::Rewatch)
            || self.together.waiting_for_episode()
    }
    fn offer_story(&mut self, item: &Item) -> bool {
        if !self.before_break(item) || !self.story_stop(item) {
            return false;
        }
        let Item::Series(a, n) = item else {
            return false;
        };
        self.stop();
        self.torrent = None;
        if self.selected.as_ref().is_none_or(|s| s.id != a.id) {
            self.select(a.clone())
        }
        self.ep = *n;
        self.from_shelf = false;
        self.open_dialog(Dialog::Panel(Panel::Story));
        true
    }
    fn playback_finished(&mut self, ctx: &Context, item: Item) {
        // Replaying a scene must not complete the episode, replace the saved
        // position or retire a smart download at the end of the file.
        let replay = self
            .playing
            .as_ref()
            .is_some_and(|p| self.personal.replaying(p));
        if self.rerun_next(&item).is_some() {
            if self.sleep.autoplay(true, Instant::now()) && self.before_break(&item) {
                self.sleep.advance();
                self.play_rerun(ctx);
            } else {
                self.stop();
                self.torrent = None;
                self.picks.clear_session();
            }
            return;
        }
        if !replay {
            self.smart_finished(&item);
        }
        self.together.finished();
        self.notice.clear();
        let auto = !replay
            && (self.lib.auto_next || (self.personal.active && self.first_queued().is_some()));
        if !replay && self.offer_story(&item) {
            return;
        }
        if !replay
            && self.has_next_video(&item)
            && self.before_break(&item)
            && self.sleep.autoplay(auto, Instant::now())
            && self.together.can_advance()
        {
            self.next_episode(ctx, item);
        } else {
            if !replay {
                self.offer_extras(&item);
            }
            let offer = !replay
                && self.before_break(&item)
                && self.playing.as_ref().is_some_and(|p| !p.private && p.end);
            self.stop();
            self.torrent = None;
            if offer {
                self.offer_original(&item);
            }
        }
    }
    fn next_episode(&mut self, ctx: &Context, item: Item) {
        if self.rerun_next(&item).is_some() {
            self.play_rerun(ctx);
            return;
        }
        if self.play_from_room_queue() {
            return;
        }
        self.sleep.advance();
        if let Some(index) = self.first_queued() {
            self.play_queued(ctx, index);
            return;
        }
        self.personal.active = false;
        if let Item::Edit(a, edit, _) = &item {
            if let Some(next) = edit.next(a.id) {
                let cut = self.pace_cuts().pick(next);
                if !self.select_room_edit(cut) {
                    self.open_edit(ctx, cut);
                }
            } else {
                self.stop();
            }
            return;
        }
        let prepared = self.stop_for_next();
        if let Item::Local(_) = &item {
            if let Some(path) = self.local.next(&item) {
                self.play_local_entry(path);
            }
            return;
        }
        if let Some((a, next)) = self.next_series(&item) {
            let path = self.watch_order.path;
            let story = self.watch_order.story;
            self.select(a.clone());
            self.watch_order.path = path;
            self.watch_order.story = story;
            self.ep = next;
            self.show_all_episodes = self.ep > 50;
            self.episode_data.scroll_to = Some(self.ep);
            self.set_query();
            self.preparation = prepared;
            self.play_episode(ctx);
        }
    }
    fn player_action(&mut self, ctx: &Context, action: &str) {
        if (action == "focus-video" || self.together.connected()) && self.session_action(action) {
            return;
        }
        match action {
            "bookmark" => self.save_moment(),
            msg if msg.starts_with("share:") => self.share_playing(ctx, &msg[6..]),
            "companion" if !self.lib.private && !self.mini => self.group.panel = !self.group.panel,
            "remote-off" => self.phone = Default::default(),
            msg if msg.starts_with("save-loop:") => self.save_loop(&msg[10..]),
            msg if msg.starts_with("track-info:") => self.receive_tracks(&msg[11..]),
            msg if self.credit_action(ctx, msg) => {}
            msg if self.playback_preference(msg) => {}
            a if a.starts_with("queue:") => self.queue_action(ctx, &a[6..]),
            a if a.starts_with("forecast:") => self.forecast(&a[9..]),
            a if a.starts_with("sleep:") => self.set_sleep(&a[6..]),
            "clock:0" | "clock:1" | "clock:2" => self.clock_mode = action.as_bytes()[6] - b'0',
            msg if msg.starts_with("sub-adjust:") => {
                if let Some((key, number)) = msg[11..].split_once(':')
                    && let Ok(value) = number.parse()
                {
                    if self.lib.private || self.playing.as_ref().is_some_and(|p| p.private) {
                        self.playback.adjustments.adjust(key, value);
                        return;
                    }
                    let series = self.playing.as_ref().and_then(|p| p.item.series_id());
                    if series.is_some_and(|id| self.lib.scoped_for(id)) {
                        self.dirty |= self.lib.choices_mut(series).adjust(key, value);
                    } else {
                        self.dirty |= self.lib.subtitle_adjustment(key, value);
                    }
                }
            }
            "escape" => self.player_action(
                ctx,
                if self.fullscreen {
                    "fullscreen"
                } else {
                    "back"
                },
            ),
            "video-ready" => {
                if let Some(p) = &self.playing {
                    // A local file may have loaded before the IPC pipes connected.
                    let _ = p
                        .player
                        .control(serde_json::json!(["script-message", "nen-track-report"]));
                }
                self.send_window_state();
                self.send_play_plan();
                self.send_video_heading();
                self.restore_markers();
            }
            msg if msg.starts_with("marker:") => self.save_marker(&msg[7..]),
            "subtitle" => {
                if let Some(p) = &self.playing
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter(
                            "Subtitle files",
                            &["srt", "ass", "ssa", "vtt", "sub", "sup"],
                        )
                        .pick_file()
                    && let Err(e) = p
                        .player
                        .control(serde_json::json!(["sub-add", path, "select"]))
                {
                    self.notice = e;
                }
            }
            "back" => {
                self.player_open = false;
                if self.playing.is_none() && self.switching_episode() {
                    // Ignore late results from the episode we just cancelled.
                    self.cancel_source();
                    self.dialog = None;
                }
                self.stop();
                self.torrent = None;
                self.restore_window(ctx);
                self.notice.clear();
            }
            "sources" => self.change_source(ctx),
            "wrong" => self.report_wrong_episode(ctx),
            msg if msg.starts_with("audio-choice:") && msg.len() < 4096 => {
                let choice = msg[13..].to_owned();
                if !self.lib.private
                    && let Some(p) = &self.playing
                    && !p.private
                {
                    self.lib.choices_mut(p.item.series_id()).audio = Some(choice.clone());
                    self.dirty = true;
                }
                self.playback.audio = Some(choice);
            }
            "episodes-closed" => {
                self.personal.close_queue();
                if let Some(p) = &mut self.playing {
                    p.episode_panel_start = None;
                }
            }
            msg if msg.starts_with("episodes:") => {
                if let Some((page, count)) = msg[9..].split_once(':')
                    && let (Ok(page), Ok(count)) = (page.parse(), count.parse::<u32>())
                    && let Some(p) = &mut self.playing
                {
                    p.previews.count = count.clamp(1, 12);
                    self.episode_panel(ctx, page);
                }
            }
            msg if msg.starts_with("episode:") => {
                if let Ok(n) = msg[8..].parse() {
                    self.choose_episode(ctx, n);
                }
            }
            "next" | "story-next" => {
                if let Some(p) = &self.playing
                    && self.has_next_video(&p.item)
                {
                    let item = p.item.clone();
                    if action == "story-next"
                        && self.rerun_next(&item).is_none()
                        && !self.personal.replaying(p)
                        && self.offer_story(&item)
                    {
                        return;
                    }
                    self.next_episode(ctx, item);
                }
            }
            "fullscreen" => {
                self.remember_window();
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            "mini" if self.mini => self.restore_window(ctx),
            "mini" => {
                self.remember_window();
                self.mini = true;
                self.send_window_state();
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                self.fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(460., 285.)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(620., 390.)));
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.lib.pin {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                }));
            }
            "pin" => {
                self.lib.pin = !self.lib.pin;
                self.send_window_state();
                self.dirty = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.lib.pin {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                }));
            }
            msg if msg.starts_with("download:") => self.download_request(&msg[9..]),
            "magnet" => {
                if let Some(t) = &self.torrent {
                    ctx.copy_text(crate::playback::magnet(&t.hash));
                    self.player_notice("Magnet link copied.");
                }
            }
            "copy-screenshot" => {
                if let Some(p) = &self.playing
                    && p.player
                        .control(serde_json::json!(["copy-screenshot"]))
                        .is_err()
                {
                    self.player_notice("Could not copy the screenshot.");
                }
            }
            "screenshot-copied" => self.player_notice("Screenshot copied."),
            "copy-failed" => self.player_notice("Could not copy the screenshot."),
            "screenshot-saved" => self.player_notice("Screenshot saved."),
            "screenshot-failed" => self.player_notice("Could not save the screenshot."),
            "screenshot" => {
                if let Some(p) = &self.playing
                    && let Some(path) = rfd::FileDialog::new()
                        .set_file_name(format!("Nen-screenshot-{}.png", now()))
                        .save_file()
                    && let Err(e) = p.player.control(serde_json::json!([
                        "screenshot-to-file",
                        path,
                        "subtitles"
                    ]))
                {
                    self.notice = e;
                }
            }
            _ => {}
        }
    }
    fn player_screen(&mut self, ctx: &Context) {
        if self.mini && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.player_action(ctx, "back");
            return;
        }
        let screen = egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::BLACK));
        // Keep interactive prompts on the player. Automatic loading uses the
        // same animation before and after the new video process starts.
        if self.playing.is_none()
            && let Some(dialog) = self.dialog
            && !matches!(
                dialog,
                Dialog::Continuing | Dialog::Finding | Dialog::Resuming
            )
        {
            screen.show(ctx, |_| {});
            self.show_dialog(ctx, dialog);
            return;
        }
        // Hidden library controls may still have focus during the first
        // player frame. Only a visible text field should own the arrow keys.
        let keyboard =
            !(self.group.panel || self.together.connected()) || !ctx.wants_keyboard_input();
        if keyboard && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.playing.as_ref().is_none_or(|p| {
                !p.video_ready
                    || p.player
                        .control(serde_json::json!(["script-message", "nen-key", "escape"]))
                        .is_err()
            }) {
                self.player_action(ctx, "escape");
            }
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.player_action(ctx, "fullscreen");
        }
        let back = screen
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                if let Some(p) = &self.playing {
                    if p.cursor != egui::CursorIcon::Default
                        && !ctx.wants_keyboard_input()
                        && (!self.together.connected()
                            || ctx.pointer_hover_pos().is_none_or(|p| rect.contains(p)))
                    {
                        ctx.set_cursor_icon(p.cursor);
                    }
                    let ready = p.window_ready && p.video_ready;
                    if ready {
                        ctx.accesskit_node_builder(ui.id().with("player-controls"), |node| {
                            node.set_role(egui::accesskit::Role::Status);
                            node.set_live(egui::accesskit::Live::Polite);
                            node.set_label("Player");
                            node.set_value(p.control_label.as_str());
                        });
                    }
                    p.player.host.place(
                        rect,
                        ctx.pixels_per_point(),
                        ready,
                        keyboard,
                        p.panel_open || p.episode_panel_start.is_some(),
                    );
                    if ready {
                        return false;
                    }
                }
                if self.playing.is_none() && self.dialog.is_none() {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Waiting for host",
                        egui::FontId::proportional(14.),
                        Color32::WHITE,
                    );
                } else {
                    Self::show_loading(ctx, ui);
                }
                let offset = if self.mini || rect.width() < 640. {
                    egui::vec2(31., 32.)
                } else if rect.width() < 950. {
                    egui::vec2(37., 38.)
                } else {
                    egui::vec2(47., 46.)
                };
                let button = egui::Rect::from_center_size(rect.min + offset, Vec2::splat(40.));
                let back = ui
                    .interact(
                        button,
                        ui.id().with("cancel playback"),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Back");
                chrome::icon(ui, "Previous", button.center(), Color32::WHITE);
                back.clicked()
            })
            .inner;
        if back {
            self.player_action(ctx, "back");
        }
    }

    fn change_profile(&mut self, ctx: &Context, id: u32) -> std::io::Result<()> {
        use crate::library::Profiles;
        if self.profile_sync.block_switch() {
            return Err(std::io::Error::other(
                "Finish account sync before switching profiles.",
            ));
        }
        self.lib
            .save(&Profiles::path(&self.root, self.profiles.active))?;
        self.activate_saved_profile(ctx, id)
    }
    fn activate_saved_profile(&mut self, ctx: &Context, id: u32) -> std::io::Result<()> {
        use crate::library::Profiles;
        let mut profiles = self.profiles.clone();
        let lib = Library::read(&Profiles::path(&self.root, id))?;
        profiles.active = id;
        profiles.save(&self.root)?;
        chrome::clear_profile_data(ctx);
        self.find_setting = Default::default();
        self.new_list.clear();
        self.source_query.clear();
        self.toast = None;
        self.together = Default::default();
        self.return_focus = None;
        self.group = Default::default();
        self.share = Default::default();
        self.phone = Default::default();
        self.discord = Default::default();
        self.profiles = profiles;
        self.accounts = Default::default();
        self.profile_sync = Default::default();
        self.credits = Default::default();
        self.comments = Default::default();
        self.access = Default::default();
        self.picks = Default::default();
        self.lib = lib;
        self.reset_diagnostics();
        self.downloads = Default::default();
        self.closing = Default::default();
        self.library_tools = Default::default();
        self.schedule = Default::default();
        self.watch_order.reset();
        self.shortcuts = Default::default();
        self.sleep = Default::default();
        self.clock_mode = 0;
        self.personal = Default::default();
        self.recovery = Default::default();
        self.playback = Default::default();
        self.edition = Default::default();
        self.profile_name = None;
        self.delete_profile = None;
        self.data_action = None;
        self.dirty = self.lib.restore_pending_progress(&self.root);
        self.cancel_source();
        self.selected = None;
        self.expanded = None;
        self.friends = Default::default();
        // Ignore work that was requested by the previous profile.
        (self.tx, self.rx) = mpsc::channel();
        self.pending.clear();
        self.checked_titles.clear();
        self.title_jobs = 0;
        self.changes = Default::default();
        self.discover = Default::default();
        self.catalog_id = 0;
        self.pageno = 1;
        self.loading = false;
        self.friend_busy = false;
        self.local = Default::default();
        self.watch = Default::default();
        self.rename_list = None;
        self.results = Arc::default();
        self.offsets.clear();
        self.local_shelves.clear();
        self.history = Default::default();
        self.expanded_lists.clear();
        self.page = "Home".into();
        self.query.clear();
        self.search.clear();
        self.scan(ctx);
        self.refresh_home(ctx);
        if !self.lib.private && !self.lib.public_user.trim().is_empty() {
            self.refresh_friends(ctx);
        }
        self.notice.clear();
        Ok(())
    }
}
const STATUSES: [(&str, &str); 6] = [
    ("CURRENT", "Continue watching"),
    ("PLANNING", "Watch Later"),
    ("PAUSED", "Paused"),
    ("DROPPED", "Dropped"),
    ("REPEATING", "Rewatching"),
    ("COMPLETED", "Completed"),
];
fn take_reload(ctx: &Context) -> bool {
    ctx.input_mut(|input| {
        let mut reload = false;
        input.events.retain(|event| {
            if let egui::Event::Key {
                key: egui::Key::R,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
                && modifiers.ctrl
                && !modifiers.alt
                && !modifiers.shift
            {
                reload |= !repeat;
                return false;
            }
            true
        });
        reload
    })
}

fn stamp(s: f64) -> String {
    let s = s.max(0.) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
fn pick_video() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter(
            "Video",
            &["mp4", "mkv", "webm", "avi", "mov", "m4v", "ts", "m2ts"],
        )
        .pick_file()
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        // Wait for the previous frame's fullscreen and min-size commands.
        if !self.fullscreen
            && !self.mini
            && let Some(window) = self.normal_window.take()
        {
            window.apply(self.parent, false);
        }
        if self.lib.system_theme {
            self.lib.light = ctx.input(|i| i.raw.system_theme == Some(egui::Theme::Light));
        }
        if self.last_light != Some(self.lib.light) {
            let mut visual = if self.lib.light {
                egui::Visuals::light()
            } else {
                egui::Visuals::dark()
            };
            if !self.lib.light {
                visual.panel_fill = Color32::from_rgb(32, 37, 48);
                visual.window_fill = Color32::from_rgb(48, 45, 63);
            }
            let (fg, muted, line, hover) = if self.lib.light {
                (
                    Color32::from_rgb(48, 45, 63),
                    Color32::from_rgb(107, 100, 120),
                    Color32::from_rgb(215, 209, 222),
                    Color32::from_rgb(229, 223, 237),
                )
            } else {
                (
                    Color32::from_rgb(238, 235, 242),
                    Color32::from_rgb(187, 177, 200),
                    Color32::from_rgb(69, 64, 82),
                    Color32::from_rgb(59, 53, 76),
                )
            };
            visual.hyperlink_color = if self.lib.light {
                Color32::from_rgb(76, 56, 107)
            } else {
                Color32::from_rgb(181, 162, 200)
            };
            visual.override_text_color = Some(fg);
            visual.weak_text_color = Some(muted);
            visual.widgets.hovered.bg_fill = hover;
            visual.widgets.hovered.weak_bg_fill = hover;
            visual.widgets.active.weak_bg_fill = hover;
            for style in [
                &mut visual.widgets.hovered,
                &mut visual.widgets.inactive,
                &mut visual.widgets.active,
            ] {
                style.corner_radius = egui::CornerRadius::same(4);
                style.expansion = 0.;
            }
            visual.widgets.inactive.bg_stroke = egui::Stroke::new(1_f32, line);
            visual.widgets.noninteractive.bg_stroke = egui::Stroke::new(1_f32, line);
            self.last_light = Some(self.lib.light);
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if self.lib.system_theme {
                egui::SystemTheme::SystemDefault
            } else if self.lib.light {
                egui::SystemTheme::Light
            } else {
                egui::SystemTheme::Dark
            }));
            if self.lib.light {
                visual.panel_fill = Color32::from_rgb(244, 242, 246);
                visual.window_fill = Color32::WHITE;
            }
            visual.extreme_bg_color = visual.panel_fill;
            visual.widgets.inactive.weak_bg_fill = visual.window_fill;
            visual.widgets.active.bg_stroke = visual.widgets.inactive.bg_stroke;
            visual.widgets.hovered.bg_stroke = visual.widgets.inactive.bg_stroke;
            visual.window_stroke = visual.widgets.inactive.bg_stroke;
            visual.selection.stroke = egui::Stroke::new(1_f32, fg);
            visual.selection.bg_fill = if self.lib.light {
                Color32::from_rgb(211, 197, 226)
            } else {
                Color32::from_rgb(6, 59, 168)
            };
            ctx.set_visuals(visual);
        }
        if self.access_screen(ctx) {
            return;
        }
        self.desktop_zoom(ctx);
        self.network_tick(ctx);
        self.schedule_tick(ctx);
        if take_reload(ctx) {
            self.reload(ctx);
        }
        self.accounts.cancel_if_private(self.lib.private);
        self.tick(ctx);
        self.sample_watch_time();
        self.account_tick(ctx);
        self.check_comment_profile();
        self.profile_sync_tick(ctx);
        self.update_tick(ctx);
        self.session_tick(ctx);
        self.companion_tick(ctx);
        self.phone_tick(ctx);
        self.discord_tick(ctx);
        if self.download_window(ctx) {
            return;
        }
        if self.source_switch.is_some() {
            self.source_screen(ctx);
            return;
        }
        if self.player_download_screen(ctx) {
            return;
        }
        // Only carry the player across a source search that started in playback.
        // Initial searches from Home or the episode list keep their normal dialogs.
        self.player_open = self.playing.is_some() || self.player_open && self.switching_episode();
        if self.player_open {
            if !self.mini && !self.together.needs_confirmation() && self.group.panel {
                self.group_side(ctx);
            } else if (!self.fullscreen && !self.mini) || self.together.needs_confirmation() {
                self.session_panel(ctx, true);
            }
            if self.playing.is_some() || self.switching_episode() {
                self.player_screen(ctx);
            }
            return;
        }
        if !self.switching_episode() {
            self.sleep = Default::default();
            self.personal.clear_pending();
            self.picks.clear_session();
        }
        // Keep fullscreen across player restarts. Guests waiting for the
        // host can still leave fullscreen while no player handles their keys.
        if self.mini
            || self.fullscreen
                && (!self.switching_episode()
                    || ctx.input(|i| {
                        i.key_pressed(egui::Key::F11)
                            || self.dialog.is_none() && i.key_pressed(egui::Key::Escape)
                    }))
        {
            self.restore_window(ctx);
        }
        // Keep sorted shelves across hover frames and invalidate on edits or profile switches.
        if self.dirty {
            self.invalidate_lists();
        }
        if self.from_shelf && self.dialog.is_none() {
            self.selected = None;
            self.from_shelf = false;
        }
        self.navigation(ctx);
        self.sidebar(ctx);
        if self.page == "Watch together" && self.selected.is_none() {
            self.session_panel(ctx, false);
        }
        let narrow = ctx.content_rect().width() <= 959.;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(egui::Margin {
                        left: if narrow { 24 } else { 39 },
                        right: 2,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ctx, |ui| {
                let scroll = &mut ui.spacing_mut().scroll;
                scroll.floating = true;
                scroll.floating_width = 6.;
                scroll.bar_width = 6.;
                scroll.floating_allocated_width = 0.;
                scroll.dormant_handle_opacity = 0.82;
                chrome::vertical_scroll()
                    .auto_shrink([false, false])
                    .id_salt((
                        &self.page,
                        &self.expanded,
                        (self.page == "Lists").then(|| self.lists_scroll_id()),
                        (self.page == "Browse").then_some((
                            &self.search,
                            self.pageno,
                            self.discover.filters.this_season,
                        )),
                        (self.page == "Local files").then_some(&self.local.current),
                        self.visible_series().map(|a| a.id),
                    ))
                    .show_page(ui, ctx.content_rect().left(), |ui| {
                        ui.set_width(
                            (ui.available_width() - if narrow { 31. } else { 46. }).max(1.),
                        );
                        ui.add_space(17.);
                        self.header(ui);
                        self.network_alert(ui);
                        ui.add_space(if self.page == "Browse" && self.selected.is_none() {
                            16.
                        } else if self.page == "Lists" && self.visible_series().is_none() {
                            23.
                        } else if narrow && self.visible_series().is_some() {
                            45.
                        } else {
                            52.
                        });
                        if let Some(a) = self.visible_series().cloned() {
                            self.detail(ui, a);
                            return;
                        }
                        ui.set_width(ui.available_width());
                        match self.page.as_str() {
                            "Watch together" => self.session_lobby(ui),
                            "Local files" => {
                                self.local_files(ui);
                            }
                            "Lists" => {
                                if self.library_toolbar(ui) {
                                    return;
                                }
                                let mut any = false;
                                for name in self.list_order() {
                                    if self.lib.hidden_lists.contains(&name)
                                        && self.expanded.as_ref() != Some(&name)
                                    {
                                        continue;
                                    }
                                    let items = self.shelf_items(&name);
                                    if items.is_empty() && !self.lib.lists.contains(&name) {
                                        continue;
                                    }
                                    any = true;
                                    self.cards(ui, &items, &name, false);
                                }
                                if !any {
                                    library_tools::empty(
                                        ui,
                                        "Bookmark",
                                        "No titles here yet",
                                        "Save a title or choose which lists to show.",
                                    );
                                }
                            }
                            "Home" => self.home_shelves(ui),
                            _ => {
                                self.browse_filters(ui);
                                self.catalog_page(ui);
                            }
                        }
                    });
            });
        if let Some(dialog) = self.dialog {
            self.show_dialog(ctx, dialog);
        } else if let Some(id) = self.return_focus {
            // egui still blocks the underlying controls for one frame after
            // dismissing a modal. Restore focus once its layer is gone.
            if ctx.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
                self.return_focus = None;
            } else if ctx.memory(|m| m.top_modal_layer().is_some()) {
                ctx.request_repaint();
            } else {
                self.return_focus = None;
                if let Some(target) = ctx.read_response(id)
                    && target.enabled()
                {
                    target.request_focus();
                    target.scroll_to_me(None);
                }
            }
        }
        self.notifications(ctx);
        self.startup_overlay(ctx);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.closing = Default::default();
        self.remember_window();
        if let Some(window) = self.normal_window {
            let _ = window.save(self.window_data_root());
        }
        self.stop();
        self.torrent = None;
        self.transfer = None;
        self.downloads = Default::default();
        if self.dirty {
            self.save()
        }
    }
}
