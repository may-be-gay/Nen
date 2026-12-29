//! Wire format shared with service/together/server.mjs and installed clients.
use crate::catalog::{Result, valid_hash};
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::TcpStream,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tungstenite::{Message, client_tls_with_config, http::Uri, protocol::WebSocketConfig};

pub const CLOSED: &str = "The session connection closed. Join again to reconnect.";
pub const TIMEOUT: &str = "The session server did not respond.";

#[derive(Debug, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub ready: bool,
    pub error: String,
    #[serde(default)]
    pub buffering: bool,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default, rename = "roomTools")]
    pub room_tools: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueEntry {
    pub media_id: u64,
    pub episode: u32,
    pub title: String,
    pub owner: String,
    pub name: String,
    pub approved: bool,
    pub votes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchPoint {
    pub media_id: u64,
    pub episode: u32,
    pub title: String,
    pub position: f64,
    #[serde(default)]
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<String>,
}

fn valid_episode(id: u64, episode: u32, title: &str) -> bool {
    (1..=i32::MAX as u64).contains(&id)
        && (1..=10_000).contains(&episode)
        && !title.trim().is_empty()
        && title.encode_utf16().count() <= 200
        && !title.chars().any(char::is_control)
}

fn edit_key(id: u64, key: &str) -> bool {
    matches!(id, 21 | 269)
        && (1..=80).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
}
impl WatchPoint {
    fn well_formed(&self) -> bool {
        valid_episode(self.media_id, self.episode, &self.title)
            && (0.0..=86400.).contains(&self.position)
            && self
                .edit
                .as_ref()
                .is_none_or(|k| edit_key(self.media_id, k))
    }
    // The catalog can gain earlier edits. Keep saved positions tied to the release ID.
    pub fn episode_number(&self) -> Option<u32> {
        match self.edit.as_deref() {
            Some(key) => {
                Some(crate::edits::lookup(self.media_id, key)?.index(self.media_id)? as u32 + 1)
            }
            None => Some(self.episode),
        }
    }
    pub fn valid(&self) -> bool {
        self.well_formed() && self.episode_number().is_some()
    }
}

#[derive(Debug, Deserialize)]
pub struct Chat {
    pub name: String,
    pub text: String,
    pub system: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub media_id: u64,
    pub episode: u32,
    pub hash: Option<String>,
    #[serde(default)]
    pub edit: Option<String>,
}
impl Selection {
    pub fn matches_edit(&self, id: u64, edit: &crate::edits::Edit) -> bool {
        self.media_id == id
            && self.edit.as_ref() == Some(&edit.id)
            && edit.index(id).is_some_and(|i| i as u32 + 1 == self.episode)
    }
}
#[derive(Debug, Deserialize)]
pub struct Poll {
    pub id: String,
    pub ids: Vec<u64>,
    pub count: usize,
    pub answered: bool,
    pub fresh: Option<Vec<u64>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub code: String,
    pub members: Vec<Member>,
    #[serde(rename = "self")]
    pub me: String,
    pub host: bool,
    pub selection: Option<Selection>,
    pub revision: u64,
    pub paused: bool,
    pub waiting: bool,
    pub allow_pause: bool,
    pub chat_enabled: bool,
    pub playback_rate: f64,
    pub position: f64,
    pub at: i64,
    // None means the server predates the optional room tools.
    pub queue: Option<Vec<QueueEntry>>,
    #[serde(default)]
    pub watch_history: Vec<WatchPoint>,
    #[serde(default)]
    pub ready_check: bool,
    #[serde(default)]
    pub buffering_protection: bool,
    #[serde(default)]
    pub room_plus: bool,
    #[serde(default)]
    pub manual_order: bool,
    #[serde(default)]
    pub all_updated: bool,
    #[serde(default)]
    pub cut_status: String,
    pub poll: Option<Poll>,
}

pub fn valid_code(code: &str) -> bool {
    code.len() == 24
        && code
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

impl Room {
    fn valid(&self) -> bool {
        valid_code(&self.code)
            && (1..=10).contains(&self.members.len())
            && self.members.iter().any(|m| m.id == self.me)
            && (0.25..=4.).contains(&self.playback_rate)
            && (0.0..=260_000.).contains(&self.position)
            && self.at > 0
            && self.queue.as_ref().is_none_or(|q| {
                q.len() <= 20
                    && q.iter().all(|item| {
                        valid_episode(item.media_id, item.episode, &item.title)
                            && item.votes.len() <= 10
                            && item.name.len() <= 40
                    })
            })
            && self.poll.as_ref().is_none_or(|p| {
                p.id.len() <= 40
                    && p.ids.len() <= 6
                    && p.count <= self.members.len()
                    && p.ids.iter().all(|id| {
                        self.queue
                            .as_ref()
                            .is_some_and(|q| q.iter().any(|item| item.media_id == *id))
                    })
                    && p.fresh.as_ref().is_none_or(|list| {
                        list.len() <= 6 && list.iter().all(|id| p.ids.contains(id))
                    })
            })
            && self.watch_history.len() <= 20
            && self.watch_history.iter().all(WatchPoint::well_formed)
            && self.selection.as_ref().is_none_or(|s| {
                (1..=i32::MAX as u64).contains(&s.media_id)
                    && (1..=10_000).contains(&s.episode)
                    && s.hash.as_deref().is_none_or(valid_hash)
                    && s.edit.as_ref().is_none_or(|e| {
                        self.room_plus && s.hash.is_none() && edit_key(s.media_id, e)
                    })
            })
    }

    pub(super) fn needs_resync(&self, drift: f64, player_paused: bool) -> bool {
        // Players can stop on different frames while the pause crosses the
        // network. Align them while the room clock is frozen. Keep a wider
        // tolerance during playback so normal jitter does not trigger seeks.
        let stalled = player_paused
            && self.paused
            && self.waiting
            && self.buffering_protection
            && self.members.iter().any(|m| m.buffering);
        drift.abs() > if stalled { 0.12 } else { 1.5 }
    }

    pub fn target(&self, now: i64) -> (bool, f64) {
        let paused = self.paused || now < self.at;
        let elapsed = if paused {
            0.
        } else {
            (now - self.at) as f64 / 1000.
        };
        (paused, self.position + elapsed * self.playback_rate)
    }

    pub fn action(&self, action: &str) -> Result<Option<Value>> {
        if action == "pause" {
            if !self.host && !self.allow_pause {
                return Err("Only the host can pause or resume.".into());
            }
            return Ok(Some(json!({"type":"pause","value":!self.paused})));
        }
        if let Some(s) = action.strip_prefix("seek:") {
            if !self.host {
                return Err("Only the host can seek.".into());
            }
            let n = s.parse::<f64>().map_err(|_| "Invalid playback time.")?;
            if !n.is_finite() {
                return Err("Invalid playback time.".into());
            }
            return Ok(Some(json!({"type":"seek","position":n.clamp(0.,86400.)})));
        }
        if let Some(s) = action.strip_prefix("speed:") {
            if !self.host {
                return Err("Only the host can change playback speed.".into());
            }
            let n = s.parse::<f64>().map_err(|_| "Invalid playback speed.")?;
            if !(0.25..=4.).contains(&n) {
                return Err("Invalid playback speed.".into());
            }
            return Ok(Some(json!({"type":"speed","value":n})));
        }
        if action == "next" && !self.host {
            return Err("Only the host can choose an episode.".into());
        }
        Ok(None)
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    State(Box<Room>),
    Companion { data: Value },
    History { messages: Vec<Chat> },
    Chat { message: Chat },
    Error { message: String },
    Ended { message: String },
    Pong { sent: i64, now: i64 },
}

pub fn millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub struct Connection {
    pub rx: mpsc::Receiver<Event>,
    tx: mpsc::SyncSender<Value>,
}

impl Connection {
    pub fn open(ctx: Context, url: String, code: Option<String>) -> Self {
        let hello = json!({"type": if code.is_some() {"join"} else {"create"},
            "version":env!("NEN_WIRE_VERSION"),"protocol":1,"roomTools":true,"roomPlus":true,"code":code});
        Self::start(ctx, url, hello)
    }
    pub(in crate::app) fn companion(ctx: &Context, hello: Value) -> Self {
        let url = super::server_url();
        let root = url.strip_suffix("/session").unwrap_or(&url);
        Self::start(ctx.clone(), format!("{root}/companion"), hello)
    }
    fn start(ctx: Context, url: String, hello: Value) -> Self {
        let (tx, commands) = mpsc::sync_channel(64);
        let (send, rx) = mpsc::sync_channel(64);
        thread::spawn(move || {
            let post = |event| {
                send.send(event).map_err(|_| "Session closed.")?;
                ctx.request_repaint();
                Ok(())
            };
            if let Err(message) = run(&url, hello, commands, post) {
                let _ = post(Event::Ended { message });
            }
        });
        Self { tx, rx }
    }

    pub fn send(&self, value: Value) -> Result<()> {
        self.tx
            .try_send(value)
            .map_err(|_| "Could not send session request.".into())
    }
}

fn run(
    url: &str,
    hello: Value,
    commands: mpsc::Receiver<Value>,
    post: impl Fn(Event) -> Result<()>,
) -> Result<()> {
    const OFFLINE: &str = "Could not connect to Watch together.";
    const INVALID: &str = "The session server sent an invalid response.";
    let start = Instant::now();
    let timeout = Duration::from_secs(10);
    let uri = url.parse::<Uri>().map_err(|_| OFFLINE)?;
    let host = uri.host().ok_or(OFFLINE)?;
    let default_port = match uri.scheme_str() {
        Some("wss") => 443,
        Some("ws") if matches!(host, "127.0.0.1" | "localhost") => 80,
        _ => return Err(OFFLINE.into()),
    };
    let port = uri.port_u16().unwrap_or(default_port);
    let local = matches!(host, "127.0.0.1" | "localhost");
    let access = (!local).then(crate::network::access).transpose()?;
    let initial_route = crate::network::status();
    let socket = match &access {
        Some(network) => network.connect(host, port, timeout),
        None => TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), timeout),
    }
    .map_err(|_| OFFLINE)?;
    let _ = socket.set_nodelay(true);
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|_| OFFLINE)?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|_| OFFLINE)?;
    let config = WebSocketConfig::default()
        .max_frame_size(Some(100_000))
        .max_message_size(Some(100_000));
    let (mut ws, _) =
        client_tls_with_config(url, socket, Some(config), None).map_err(|_| OFFLINE)?;
    // Set the timeout on the handle used by read(). A cloned handle can keep its
    // own timeout on Windows and leave outbound controls waiting for a heartbeat.
    use tungstenite::stream::MaybeTlsStream;
    let socket = match ws.get_ref() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::NativeTls(tls) => tls.get_ref(),
        _ => return Err(OFFLINE.into()),
    };
    socket
        .set_read_timeout(Some(Duration::from_millis(55)))
        .map_err(|_| OFFLINE)?;
    ws.send(Message::text(hello.to_string()))
        .map_err(|_| OFFLINE)?;
    let mut ping = None::<Instant>;
    let mut last = start;
    loop {
        if access.is_some() && crate::network::status() != initial_route {
            return Err(CLOSED.into());
        }
        loop {
            match commands.try_recv() {
                Ok(msg) => ws
                    .send(Message::text(msg.to_string()))
                    .map_err(|_| CLOSED)?,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return Ok(());
                }
            }
        }
        if ping.is_none() && start.elapsed() > timeout || last.elapsed() > Duration::from_secs(20) {
            return Err(TIMEOUT.into());
        }
        if ping.is_some_and(|t| t.elapsed() >= timeout) {
            ws.send(Message::text(
                json!({"type":"ping","sent":millis()}).to_string(),
            ))
            .map_err(|_| CLOSED)?;
            ping = Some(Instant::now());
        }
        match ws.read() {
            Ok(Message::Text(text)) => {
                let mut event: Event = serde_json::from_str(&text).map_err(|_| INVALID)?;
                if let Event::State(room) = &mut event {
                    if !room.valid() {
                        return Err(INVALID.into());
                    }
                    // A peer may have a newer edit catalog. Only offer known history.
                    room.watch_history.retain(WatchPoint::valid);
                }
                if matches!(&event, Event::State(_) | Event::Companion { .. }) && ping.is_none() {
                    ws.send(Message::text(
                        json!({"type":"ping","sent":millis()}).to_string(),
                    ))
                    .map_err(|_| CLOSED)?;
                    ping = Some(Instant::now());
                }
                last = Instant::now();
                post(event)?;
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Err(tungstenite::Error::Io(ref e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            _ => return Err(CLOSED.into()),
        }
    }
}
