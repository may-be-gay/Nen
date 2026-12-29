//! Keep desktop navigation in memory. A profile or privacy change clears it.
use super::*;

#[derive(Default)]
pub(super) struct History {
    back: Vec<Visit>,
    here: Option<Visit>,
    forward: Vec<Visit>,
    privacy: (bool, bool),
}

#[derive(Default)]
struct Visit {
    page: String,
    expanded: Option<String>,
    series: Option<Anime>,
    folder: Option<local::Folder>,
    episodes: [bool; 4],
    tv_arc: Option<u32>,
    guide_open: bool,
    story_order: bool,
    story_path: Option<usize>,
    story_target: Option<u32>,
    search: String,
    filters: catalog::Filters,
    rows: Arc<Vec<Anime>>,
    hits: Arc<Vec<episode_search::Hit>>,
    hits_pending: bool,
    tracks: usize,
    language: String,
    limit: u32,
    more: bool,
    last: u32,
    failed: bool,
    loading: bool,
    number: u32,
}

impl History {
    fn enter(&mut self, visit: Visit) {
        if let Some(last) = self.here.replace(visit) {
            if self.back.len() == 64 {
                self.back.remove(0);
            }
            self.back.push(last);
        }
        self.forward.clear();
    }
    fn travel(&mut self, forward: bool) -> Option<&Visit> {
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let next = from.pop()?;
        if let Some(old) = self.here.replace(next) {
            to.push(old);
        }
        self.here.as_ref()
    }
}

impl App {
    pub(super) fn remember_page(&mut self) {
        if self.from_shelf {
            return;
        }
        let privacy = (self.lib.private, self.lib.show_adult);
        let h = &mut self.history;
        if h.privacy != privacy {
            *h = History {
                privacy,
                ..Default::default()
            };
        }
        let folder = if self.page == "Local files" {
            self.local.current.as_ref()
        } else {
            None
        };
        let changed = h.here.as_ref().is_none_or(|v| {
            v.page != self.page
                || self.page == "Browse"
                    && self.selected.is_none()
                    && (v.search != self.search
                        || v.number != self.pageno
                        || v.filters != self.discover.filters)
                || v.expanded != self.expanded
                || v.folder.as_ref() != folder
                || v.series.as_ref().map(|a| a.id) != self.selected.as_ref().map(|a| a.id)
                || self.selected.is_some() && v.story_target != self.watch_order.target
        });
        if changed {
            h.enter(Visit {
                page: self.page.clone(),
                expanded: self.expanded.clone(),
                series: self.selected.as_deref().cloned(),
                folder: folder.cloned(),
                ..Default::default()
            });
        }
        let v = h.here.as_mut().unwrap();
        v.episodes = [
            self.hide_filler,
            self.show_all_episodes,
            self.descending,
            self.episodes_open,
        ];
        v.tv_arc = self.watch_order.arc;
        v.guide_open = self.dialog == Some(Dialog::WatchOrder);
        v.story_order = self.watch_order.story;
        v.story_path = self.watch_order.path;
        v.story_target = self.watch_order.target;
        if self.page == "Browse" {
            v.search.clone_from(&self.search);
            v.filters.clone_from(&self.discover.filters);
            v.rows = Arc::clone(&self.results);
            v.hits = Arc::clone(&self.discover.episodes);
            v.hits_pending = self.discover.episodes_pending;
            v.tracks = self.access.browse;
            v.language.clone_from(&self.access.language);
            v.limit = self.picks.limit;
            v.number = self.pageno;
            v.more = self.discover.more;
            v.last = self.discover.last;
            v.failed = self.discover.failed;
            v.loading = self.loading;
        }
    }
    pub(super) fn visit(&mut self, ctx: &Context, forward: bool) -> bool {
        if self.playing.is_some() || self.dialog.is_some() {
            return false;
        }
        let v = loop {
            let Some(v) = self.history.travel(forward) else {
                return false;
            };
            if v.page != "Local files"
                || (self.lib.local_enabled
                    && v.folder
                        .as_ref()
                        .is_none_or(|f| self.lib.folders.contains(&f.root)))
            {
                break v;
            }
        };
        self.page.clone_from(&v.page);
        self.expanded.clone_from(&v.expanded);
        let series = v.series.clone();
        let flags = v.episodes;
        let guide = (v.tv_arc, v.guide_open, v.story_order);
        let target = v.story_target;
        let path = v.story_path;
        let reload = self.page == "Browse" && v.loading;
        if self.page == "Browse" {
            self.catalog_id += 1;
            self.loading = false;
            self.search.clone_from(&v.search);
            self.discover.has_title = !discover::parse_query(&self.search).0.is_empty();
            self.query.clone_from(&v.search);
            self.discover.filters.clone_from(&v.filters);
            self.results = Arc::clone(&v.rows);
            self.discover.episodes = Arc::clone(&v.hits);
            self.discover.episodes_pending = v.hits_pending;
            self.access.browse = v.tracks;
            self.access.language.clone_from(&v.language);
            self.picks.limit = v.limit;
            self.pageno = v.number;
            self.discover.more = v.more;
            self.discover.last = v.last;
            self.discover.failed = v.failed;
        }
        if self.page == "Local files" {
            self.local.current.clone_from(&v.folder);
            self.scan(ctx);
        }
        self.dismiss_search();
        self.cancel_source();
        self.notice.clear();
        if reload {
            self.load_catalog(ctx);
        } else if self.page == "Browse" && self.discover.episodes_pending {
            // The original reply belongs to another catalog request now.
            let query = discover::parse_query(&self.search).0;
            self.find_episodes(ctx, &query);
        }
        if let Some(a) = series {
            self.select(a);
            self.watch_order.arc = guide.0;
            if guide.1 {
                self.open_dialog(Dialog::WatchOrder);
            }
            self.watch_order.story = guide.2;
            self.watch_order.path = path;
            self.episode_data.scroll_to = None;
            if let Some(n) = target {
                self.jump_to_story(n);
            }
            [
                self.hide_filler,
                self.show_all_episodes,
                self.descending,
                self.episodes_open,
            ] = flags;
        } else {
            self.selected = None;
        }
        true
    }
    pub(super) fn navigation(&mut self, ctx: &Context) {
        self.remember_page();
        if self.dialog.is_some() {
            return;
        }
        use egui::{Key, Modifiers, PointerButton};
        let direction = ctx.input_mut(|i| {
            if i.consume_key(Modifiers::ALT, Key::ArrowLeft)
                || i.pointer.button_pressed(PointerButton::Extra1)
            {
                Some(false)
            } else if i.consume_key(Modifiers::ALT, Key::ArrowRight)
                || i.pointer.button_pressed(PointerButton::Extra2)
            {
                Some(true)
            } else {
                None
            }
        });
        if let Some(f) = direction {
            self.visit(ctx, f);
        }
    }
}
