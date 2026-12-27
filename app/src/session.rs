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
    pub completed: bool,
}

fn valid_episode(id: u64, episode: u32, title: &str) -> bool {
    (1..=i32::MAX as u64).contains(&id)
        && (1..=10_000).contains(&episode)
        && !title.trim().is_empty()
        && title.encode_utf16().count() <= 200
        && !title.chars().any(char::is_control)
}

impl WatchPoint {
    pub fn valid(&self) -> bool {
        valid_episode(self.media_id, self.episode, &self.title)
            && (0.0..=86400.).contains(&self.position)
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
            && self.watch_history.len() <= 20
            && self.watch_history.iter().all(WatchPoint::valid)
            && self.selection.as_ref().is_none_or(|s| {
                (1..=i32::MAX as u64).contains(&s.media_id)
                    && (1..=10_000).contains(&s.episode)
                    && s.hash.as_deref().is_none_or(valid_hash)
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
    State(Room),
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
    #[cfg(test)]
    pub(super) fn test_pair() -> (Self, mpsc::Sender<Event>, mpsc::Receiver<Value>) {
        let (events, rx) = mpsc::channel();
        let (tx, commands) = mpsc::sync_channel(1);
        (Self { rx, tx }, events, commands)
    }

    pub fn open(ctx: Context, url: String, code: Option<String>) -> Self {
        let (tx, commands) = mpsc::sync_channel(64);
        let (send, rx) = mpsc::sync_channel(64);
        thread::spawn(move || {
            let hello = json!({"type": if code.is_some() {"join"} else {"create"},
                "version":env!("NEN_WIRE_VERSION"),"protocol":1,"roomTools":true,"code":code});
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
                let event: Event = serde_json::from_str(&text).map_err(|_| INVALID)?;
                if let Event::State(room) = &event {
                    if !room.valid() {
                        return Err(INVALID.into());
                    }
                    if ping.is_none() {
                        ws.send(Message::text(
                            json!({"type":"ping","sent":millis()}).to_string(),
                        ))
                        .map_err(|_| CLOSED)?;
                        ping = Some(Instant::now());
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_validation_permissions_and_play_time() {
        let mut room:Room=serde_json::from_value(json!({
            "code":"abcdefghijklmnopqrstuv-_","members":[{"id":"g","name":"Guest","ready":true,"error":""}],
            "self":"g","host":false,"paused":false,"waiting":false,"position":5.5,"at":10000,
            "selection":{"mediaId":21,"episode":1,"hash":null},"revision":2,"allowPause":false,
            "chatEnabled":true,"playbackRate":1.5
        })).unwrap();
        assert!(room.valid());
        assert_eq!(room.target(9800), (true, 5.5));
        assert_eq!(room.target(11000), (false, 7.));
        for action in ["seek:2", "pause", "speed:1.5", "next"] {
            assert!(room.action(action).is_err());
        }
        room.allow_pause = true;
        assert_eq!(
            room.action("pause").unwrap(),
            Some(json!({"type":"pause","value":true}))
        );
        room.host = true;
        assert!(room.action("seek:NaN").is_err());
        assert!(room.action("speed:5").is_err());
        room.selection.as_mut().unwrap().hash = Some("../invalid".into());
        assert!(!room.valid());
        assert!(!valid_code("bad"));
    }

    #[test]
    #[ignore = "requires local service/together with npm ci"]
    fn two_clients_sync_with_local_server() {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        // No public connections. The service picks a free local port and exits with the test.
        let service = std::env::var_os("NEN_TOGETHER_TEST_DIR")
            .unwrap_or_else(|| "../service/together".into());
        let mut server = crate::playback::Process(crate::catalog::command("node")
            .current_dir(service)
            .args(["--input-type=module","-e",
                "import {createTogetherServer} from './server.mjs';const s=createTogetherServer();s.http.listen(0,'127.0.0.1',()=>console.log(s.http.address().port))"])
            .stdout(Stdio::piped()).spawn().unwrap());
        let port = BufReader::new(server.0.stdout.take().unwrap())
            .lines()
            .next()
            .unwrap()
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let url = format!("ws://127.0.0.1:{port}/session");
        let ctx = Context::default();
        let host = Connection::open(ctx.clone(), url.clone(), None);
        fn receive(c: &Connection) -> Event {
            let e =
                c.rx.recv_timeout(Duration::from_secs(5))
                    .expect("session event timeout");
            if let Event::Error { message } = &e {
                panic!("{message}");
            }
            e
        }
        fn state(c: &Connection, when: impl Fn(&Room) -> bool) -> Room {
            for _ in 0..20 {
                if let Event::State(r) = receive(c)
                    && when(&r)
                {
                    return r;
                }
            }
            panic!("No matching state");
        }
        let room = state(&host, |r| r.host);
        assert!(room.queue.as_ref().is_some_and(Vec::is_empty));
        assert!(room.buffering_protection && !room.ready_check);
        let guest = Connection::open(ctx.clone(), url.clone(), Some(room.code.clone()));
        let guest_room = state(&guest, |r| r.members.len() == 2);
        assert!(!guest_room.host);
        guest
            .send(json!({"type":"chat","text":"local test"}))
            .unwrap();
        loop {
            if let Event::Chat { message } = receive(&host) {
                assert_eq!(message.text, "local test");
                break;
            }
        }
        guest
            .send(json!({"type":"queueAdd","mediaId":21,"episode":1,"title":"Series"}))
            .unwrap();
        let r = state(&host, |r| r.queue.as_ref().is_some_and(|q| !q.is_empty()));
        let suggestion = &r.queue.as_ref().unwrap()[0];
        assert_eq!(suggestion.title, "Series");
        assert_eq!(suggestion.votes, [guest_room.me.clone()]);
        assert!(!suggestion.approved);
        host.send(json!({"type":"queueVote","mediaId":21,"episode":1,"value":true}))
            .unwrap();
        host.send(json!({"type":"queueApprove","mediaId":21,"episode":1}))
            .unwrap();
        let r = state(&guest, |r| {
            r.queue
                .as_ref()
                .is_some_and(|q| q.iter().any(|i| i.approved && i.votes.len() == 2))
        });
        host.send(json!({"type":"readyCheck","value":true}))
            .unwrap();
        host.send(json!({"type":"queuePlay","mediaId":21,"episode":1,"revision":r.revision}))
            .unwrap();
        let r = state(&guest, |r| r.selection.is_some());
        assert!(r.waiting && r.paused && r.ready_check);
        assert!(r.queue.unwrap().is_empty());
        host.send(json!({"type":"source","hash":"a".repeat(40),"revision":r.revision}))
            .unwrap();
        let ready = json!({"type":"ready","ready":true,"revision":r.revision});
        host.send(ready.clone()).unwrap();
        let r = state(&guest, |r| r.members[0].ready);
        assert!(r.paused);
        guest.send(ready.clone()).unwrap();
        let loaded = state(&guest, |r| r.members.iter().all(|m| m.ready));
        assert!(loaded.paused && loaded.members.iter().all(|m| !m.confirmed));
        let confirm = json!({"type":"confirmReady","revision":r.revision});
        host.send(confirm.clone()).unwrap();
        guest.send(confirm).unwrap();
        let r = state(&host, |r| !r.paused);
        assert_eq!(r.selection.as_ref().unwrap().episode, 1);
        guest
            .send(json!({"type":"ready","ready":false,"buffering":true,"revision":r.revision}))
            .unwrap();
        state(&host, |r| r.waiting && r.members[1].buffering);
        host.send(json!({"type":"bufferingProtection","value":false}))
            .unwrap();
        state(&guest, |r| {
            !r.paused && !r.buffering_protection && r.members[1].buffering
        });
        guest.send(ready).unwrap();
        host.send(json!({"type":"readyCheck","value":false}))
            .unwrap();
        host.send(r.action("speed:1.5").unwrap().unwrap()).unwrap();
        host.send(json!({"type":"allowPause","value":true}))
            .unwrap();
        let g = state(&guest, |r| r.allow_pause && r.playback_rate == 1.5);
        guest.send(g.action("pause").unwrap().unwrap()).unwrap();
        let r = state(&host, |r| r.allow_pause && r.paused);
        host.send(r.action("seek:56.4").unwrap().unwrap()).unwrap();
        let g = state(&guest, |g| g.revision > r.revision);
        assert_eq!(g.position, 56.4);
        assert!(g.paused && g.members.iter().all(|m| !m.ready));
        host.send(json!({"type":"chatEnabled","value":false}))
            .unwrap();
        state(&guest, |r| !r.chat_enabled);
        guest.send(json!({"type":"chat","text":"blocked"})).unwrap();
        assert!(matches!(guest.rx.recv_timeout(Duration::from_secs(3)),
            Ok(Event::Error{message}) if message.contains("disabled")));
        host.send(json!({"type":"chatEnabled","value":true}))
            .unwrap();
        state(&guest, |r| r.chat_enabled);
        drop(guest);
        state(&host, |r| r.members.len() == 1);
        let guest = Connection::open(ctx, url, Some(room.code));
        let joined = state(&guest, |r| r.members.len() == 2);
        assert_eq!(joined.position, 56.4);
        assert_eq!(joined.playback_rate, 1.5);
        assert_eq!(joined.selection.unwrap().hash, Some("a".repeat(40)));
        let Event::History { messages } = receive(&guest) else {
            panic!("missing chat history")
        };
        assert!(messages.iter().any(|m| m.text == "local test"));
        assert!(messages.iter().all(|m| m.text != "blocked"));
        host.send(json!({"type":"select","mediaId":21,"episode":2}))
            .unwrap();
        let next = state(&guest, |r| r.revision > g.revision);
        assert_eq!(next.selection.unwrap().episode, 2);
        assert!(next.waiting && next.members.iter().all(|m| !m.ready));
        assert_eq!(next.watch_history.len(), 1);
        assert_eq!(next.watch_history[0].position, 56.4);
        assert_eq!(next.watch_history[0].title, "Series");
        drop(host);
        loop {
            if matches!(receive(&guest), Event::Ended { .. }) {
                break;
            }
        }
    }
}
