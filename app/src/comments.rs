use super::*;
use client::{Comment, Error, Identity, Session, User};
use std::collections::BTreeMap;

#[path = "comments/client.rs"]
mod client;
#[path = "comments/feedback.rs"]
mod feedback;
#[path = "comments/view.rs"]
mod view;
pub(super) use feedback::Feedback;
pub(super) use view::{button_rect, episode_button};

pub(super) enum Scope<'a> {
    Anime,
    Episode(u32),
    Edit(&'a Edit),
}

impl Scope<'_> {
    fn thread(self, anime: &Anime) -> (String, String) {
        let id = anime.id;
        match self {
            Self::Anime => (id.to_string(), anime.title.clone()),
            Self::Episode(n) => (
                format!("{id}:ep:{n}"),
                format!("{} · Episode {n}", anime.title),
            ),
            Self::Edit(edit) => {
                let name = edits::name(id).unwrap_or(&anime.title);
                (edit.note_key(id), format!("{name} · {}", edit.label(false)))
            }
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    identity: Option<Identity>,
    session: Option<SignedIn>,
    discussion: Option<Discussion>,
    private_hidden: BTreeMap<String, String>,
}

// A comments session never enters the library, a backup or profile sync.
// Discarding a late login response also revokes the unused session.
struct SignedIn(Session);
impl Drop for SignedIn {
    fn drop(&mut self) {
        let token = std::mem::take(&mut self.0.session);
        let _ = thread::Builder::new().spawn(move || {
            let _ = client::logout(&token);
        });
    }
}

impl State {
    pub(super) fn fit_contents(&self) -> bool {
        self.discussion
            .as_ref()
            .is_some_and(|view| !matches!(view.screen, Screen::Feed))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    List { older: bool },
    Post,
    Vote(u64, i8),
    Delete(u64),
    Report(u64, &'static str),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Feed,
    Delete(u64),
    Report(u64, &'static str),
    Hidden,
}

enum Reply {
    Joined(SignedIn, Action),
    Listed(client::Page, bool),
    Posted(Comment),
    Voted(Comment),
    Deleted(u64),
    Reported,
}

type Outcome = std::result::Result<Reply, Error>;

#[derive(Clone, Copy)]
enum Request {
    SignIn,
    // Only a request made with a cached session can trigger a retry.
    Cached(Action),
    Final,
}

#[derive(Default)]
struct Discussion {
    key: String,
    title: String,
    items: Vec<Comment>,
    more: bool,
    loaded: bool,
    refresh_votes: bool,
    next_block_check: u64,
    screen: Screen,
    message: String,
    pending: Option<(Request, mpsc::Receiver<Outcome>)>,
    text: String,
    nonce: Option<String>,
    spoiler: bool,
    revealed: HashSet<u64>,
    reason: Option<&'static str>,
    detail: String,
    portraits: view::Portraits,
    scroll_id: usize,
}

impl Discussion {
    fn request(
        &mut self,
        ctx: &Context,
        request: Request,
        task: impl FnOnce() -> Outcome + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.message.clear();
        let (tx, rx) = mpsc::channel();
        self.pending = Some((request, rx));
        let wake = ctx.clone();
        if thread::Builder::new()
            .spawn(move || {
                let _ = tx.send(task());
                wake.request_repaint();
            })
            .is_err()
        {
            self.pending = None;
            self.message = Error::Unavailable.to_string();
        }
    }

    fn list(&mut self, ctx: &Context, token: Option<String>, older: bool, request: Request) {
        if !older {
            self.refresh_votes = false;
        }
        if token.is_none() {
            for item in &mut self.items {
                item.vote = 0;
            }
        }
        let key = self.key.clone();
        let before = if older {
            self.items.last().map(|c| c.id)
        } else {
            None
        };
        self.request(ctx, request, move || {
            client::list(&key, before, token.as_deref()).map(|page| Reply::Listed(page, older))
        });
    }

    fn refresh(&mut self, ctx: &Context, identity: Option<&Identity>, session: Option<&SignedIn>) {
        self.submit(ctx, identity, session, Action::List { older: false });
    }

    fn submit(
        &mut self,
        ctx: &Context,
        identity: Option<&Identity>,
        session: Option<&SignedIn>,
        action: Action,
    ) {
        if self.pending.is_some() {
            return;
        }
        if let Some(signed) = session.filter(|s| s.0.expires > now()) {
            self.send(ctx, signed, action, Request::Cached(action));
        } else if let Some(who) = identity.cloned() {
            // Resume on the UI thread so a profile change cancels the pending action.
            self.request(ctx, Request::SignIn, move || {
                client::login(&who).map(|s| Reply::Joined(SignedIn(s), action))
            });
        } else if let Action::List { older } = action {
            self.list(ctx, None, older, Request::Final);
        }
    }

    fn send(&mut self, ctx: &Context, signed: &SignedIn, action: Action, request: Request) {
        if signed.0.blocked && !matches!(action, Action::List { .. } | Action::Delete(_)) {
            self.screen = Screen::Feed;
            return;
        }
        let token = signed.0.session.clone();
        match action {
            Action::List { older } => self.list(ctx, Some(token), older, request),
            Action::Post => {
                // Keep the same nonce for retries after an interrupted response.
                if self.nonce.is_none() {
                    self.nonce = client::nonce().ok();
                }
                let Some(nonce) = self.nonce.clone() else {
                    self.message = Error::Unavailable.to_string();
                    return;
                };
                let (key, title) = (self.key.clone(), self.title.clone());
                let body = self.text.trim().to_owned();
                let spoiler = self.spoiler;
                self.request(ctx, request, move || {
                    client::post(&token, &key, &title, &body, spoiler, &nonce).map(Reply::Posted)
                });
            }
            Action::Vote(id, vote) => self.request(ctx, request, move || {
                client::vote(&token, id, vote).map(Reply::Voted)
            }),
            Action::Delete(id) => self.request(ctx, request, move || {
                client::delete(&token, id).map(|()| Reply::Deleted(id))
            }),
            Action::Report(id, target) => {
                let Some(reason) = self.reason else { return };
                let detail = self.detail.trim().to_owned();
                self.request(ctx, request, move || {
                    client::report(&token, id, target, reason, &detail).map(|()| Reply::Reported)
                });
            }
        }
    }

    fn poll(
        &mut self,
        ctx: &Context,
        identity: Option<&Identity>,
        session: &mut Option<SignedIn>,
        log: &crate::diagnostics::Log,
    ) {
        let Some((request, rx)) = &self.pending else {
            // Only the server can lift a block. Avoid repeated requests if the device clock is fast.
            if let Some(s) = session.as_ref()
                && s.0.blocked
                && s.0.blocked_until > 0
                && self.screen == Screen::Feed
            {
                let due = s.0.blocked_until.max(self.next_block_check);
                let current = now();
                if current >= due {
                    self.next_block_check = current + 60;
                    self.refresh(ctx, identity, session.as_ref());
                } else {
                    ctx.request_repaint_after(Duration::from_secs((due - current).min(3600)));
                }
            }
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_secs(1));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Unavailable),
        };
        let request = *request;
        self.pending = None;
        ctx.request_repaint();
        let changed = matches!(
            &result,
            Ok(Reply::Voted(_) | Reply::Reported | Reply::Posted(_))
        );
        match result {
            Ok(Reply::Joined(user, action)) => {
                // A public fallback page does not contain this profile's votes.
                self.refresh_votes = session.is_none() && self.loaded && self.items.len() <= 25;
                self.send(ctx, &user, action, Request::Final);
                *session = Some(user);
            }
            Ok(Reply::Listed(page, older)) => {
                if let Some(user) = session {
                    user.0.blocked = page.blocked;
                    user.0.blocked_until = page.blocked_until;
                    if let Some(me) = page.me {
                        user.0.me = me;
                    }
                }
                if !older {
                    self.items.clear();
                    self.scroll_id += 1;
                }
                self.items.extend(page.items);
                self.more = page.more;
                self.loaded = true;
            }
            Ok(Reply::Posted(item)) => {
                self.items.retain(|c| c.id != item.id);
                self.items.insert(0, item);
                self.scroll_id += 1;
                self.text.clear();
                self.spoiler = false;
                self.nonce = None;
                self.screen = Screen::Feed;
            }
            Ok(Reply::Voted(item)) => {
                if let Some(row) = self.items.iter_mut().find(|c| c.id == item.id) {
                    *row = item;
                }
            }
            Ok(Reply::Deleted(id)) => {
                self.items.retain(|c| c.id != id);
                self.screen = Screen::Feed;
            }
            Ok(Reply::Reported) => {
                self.screen = Screen::Feed;
                self.detail.clear();
                self.message = "Report sent".into();
            }
            Err(Error::Blocked(until)) => {
                if let Some(user) = session {
                    user.0.blocked = true;
                    user.0.blocked_until = until;
                }
                self.screen = Screen::Feed;
            }
            Err(error) => {
                if error == Error::Expired
                    && let Request::Cached(action) = request
                {
                    self.submit(ctx, identity, None, action);
                    return;
                }
                if matches!(error, Error::Unavailable | Error::Provider | Error::Auth) {
                    log.record(crate::diagnostics::Event::CommentsFailed);
                }
                if matches!(request, Request::SignIn)
                    || (error == Error::Expired && session.is_some())
                {
                    *session = None;
                    if !self.loaded && identity.is_some() {
                        // Keep public comments readable during a provider outage.
                        self.list(ctx, None, false, Request::Final);
                    }
                } else if error == Error::Missing {
                    self.screen = Screen::Feed;
                    self.refresh(ctx, identity, session.as_ref());
                }
                self.message = match (error, self.screen) {
                    (Error::Duplicate, _) if session.is_none() => {
                        "These accounts belong to different commenters.".into()
                    }
                    (Error::Duplicate, Screen::Report(..)) => "Report already sent".into(),
                    _ => error.to_string(),
                };
            }
        }
        if changed && self.refresh_votes {
            let notice = std::mem::take(&mut self.message);
            self.refresh(ctx, identity, session.as_ref());
            self.message = notice;
        }
    }
}

impl App {
    pub(super) fn check_comment_profile(&mut self) {
        let open = self.dialog == Some(Dialog::Panel(Panel::Comments));
        if !open {
            self.comments.discussion = None;
            if self.comments.session.is_none() {
                self.comments.identity = None;
            }
        }
        if self.comments.identity.is_some() || open {
            let identity = client::identity(self);
            if identity != self.comments.identity {
                self.comments = State {
                    identity,
                    ..Default::default()
                };
                if open {
                    self.dialog = None;
                }
            }
        }
        // Keep the verified author visible in an open thread. The next
        // request will replace an expired session before using it.
        if !open
            && self
                .comments
                .session
                .as_ref()
                .is_some_and(|s| s.0.expires <= now())
        {
            self.comments.session = None;
        }
        if !self.lib.private && !self.gate.is_guest() {
            self.comments.private_hidden.clear();
        }
    }

    pub(super) fn show_comments(&mut self, ctx: &Context, anime: &Anime, scope: Scope<'_>) {
        if !self.lib.show_comments(anime.id) {
            return;
        }
        self.check_comment_profile();
        let (key, title) = scope.thread(anime);
        let mut view = Discussion {
            key,
            title,
            ..Default::default()
        };
        self.comments.identity = client::identity(self);
        view.refresh(
            ctx,
            self.comments.identity.as_ref(),
            self.comments.session.as_ref(),
        );
        self.comments.discussion = Some(view);
        self.open_dialog(Dialog::Panel(Panel::Comments));
    }
}
