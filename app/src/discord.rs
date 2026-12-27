//! Optional Discord Rich Presence over the local Discord pipe.
use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::null_mut,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;

const APP_ID: &str = "1553060136417759366";
const PAUSE_IMAGE: &str = "https://raw.githubusercontent.com/google/material-design-icons/master/png/av/pause/materialicons/48dp/2x/baseline_pause_black_48dp.png";
const LIMIT: usize = 1024 * 1024;

#[derive(Default)]
pub(super) struct Discord {
    worker: Option<mpsc::SyncSender<Value>>,
    sampled: Option<Instant>,
    retry: Option<Instant>,
}

fn watching(anime: &Anime, episode: u32, label: &str, paused: bool, position: f64) -> Value {
    let details: String = anime.title.chars().take(128).collect();
    let mut state = format!("Episode {episode}");
    if !label.is_empty() {
        state.push_str(" · ");
        state.push_str(label);
    }
    let state: String = state.chars().take(128).collect();
    let cover = if anime.cover.starts_with("https://") {
        &anime.cover
    } else {
        "nen"
    };
    let times = if paused {
        json!({})
    } else {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        json!({"start": (elapsed.as_secs_f64() - position.max(0.)) as u64})
    };
    json!({
        "type":3,"status_display_type":2,"details":details,"state":state,"timestamps":times,
        "assets":{"large_image":cover,"large_text":details,
            "small_image":if paused{PAUSE_IMAGE}else{"nen"},"small_text":if paused{"Paused"}else{"Nen"}}
    })
}

fn with_room(mut activity: Value, invite: Option<(&str, usize)>) -> Value {
    if let Some((secret, size)) = invite
        && together::valid_code(secret)
        && (1..=10).contains(&size)
    {
        if activity.is_null() {
            activity = json!({"details":"Watch together","state":"In a session",
                "assets":{"large_image":"nen","small_text":"Nen"},"timestamps":{}});
        }
        activity["type"] = json!(0);
        activity["instance"] = json!(true);
        let hash: String = Sha256::digest(secret.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        activity["party"] = json!({"id":hash,"size":[size,10]});
        if size < 10 {
            activity["secrets"] = json!({"join":secret});
        }
    }
    activity
}

impl App {
    fn presence_player(&self) -> Option<&Playing> {
        self.source_switch
            .as_ref()
            .map(|s| &s.original)
            .or(self.playing.as_ref())
    }
    fn discord_enabled(&self) -> bool {
        self.lib.discord_presence
            && !self.lib.private
            && self.presence_player().is_none_or(|p| !p.private)
    }
    fn discord_activity(&self) -> Value {
        let mut activity = Value::Null;
        if let Some(p) = self.presence_player()
            && p.video_ready
            && !p.buffering
            && !p.end
            && let Item::Series(a, n) = &p.item
            && *n > 0
            && !a.title.is_empty()
        {
            let label = self.episode_title(a.id, *n).unwrap_or_default();
            activity = watching(
                a,
                *n,
                label,
                p.paused || self.source_switch.is_some(),
                p.position,
            );
        }
        with_room(activity, self.together.invite())
    }
    pub(super) fn discord_tick(&mut self, ctx: &Context) {
        if !self.discord_enabled() {
            self.discord = Discord::default();
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        if self
            .discord
            .sampled
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        self.discord.sampled = Some(Instant::now());
        if self.discord.worker.is_none() {
            if self
                .discord
                .retry
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
            {
                return;
            }
            self.discord.retry = Some(Instant::now());
            let (tx, rx) = mpsc::sync_channel(1);
            self.discord.worker = Some(tx);
            let events = self.tx.clone();
            let ctx = ctx.clone();
            thread::spawn(move || {
                if let Some(pipe) = (0..10).find_map(|index| {
                    // Restrict impersonation by the local pipe server to identification.
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .security_qos_flags(0x10000)
                        .open(format!(r"\\.\pipe\discord-ipc-{index}"))
                        .ok()
                }) {
                    let _ = run(pipe, rx, |code| {
                        let _ = events.send(Msg::DiscordInvite(code));
                        ctx.request_repaint();
                    });
                }
            });
        }
        if let Some(tx) = &self.discord.worker
            && let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(self.discord_activity())
        {
            self.discord.worker = None;
        }
    }
    pub(super) fn discord_invite(&mut self, ctx: &Context, code: String) {
        if !self.discord_enabled() || self.together.invite().is_some_and(|(s, _)| s == code) {
            return;
        }
        if self.together.connecting() {
            self.notice =
                "Leave your current Watch together session before joining another one.".into();
        } else if self.dialog.is_some() || self.waiting.is_some() || self.source_switch.is_some() {
            self.notice = "Finish the current action before joining the session.".into();
        } else {
            self.stop();
            self.cancel_source();
            self.dismiss_search();
            self.selected = None;
            self.expanded = None;
            self.page = "Watch together".into();
            self.notice.clear();
            self.together.connect(ctx, Some(code));
        }
    }
}

// RPC frames contain little-endian opcode and byte count, followed by the payload.
fn frame(out: &mut impl Write, op: u32, data: &[u8]) -> io::Result<()> {
    let mut packet = Vec::with_capacity(data.len() + 8);
    packet.extend_from_slice(&op.to_le_bytes());
    packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
    packet.extend_from_slice(data);
    out.write_all(&packet)
}

fn command(out: &mut impl Write, mut data: Value) -> io::Result<()> {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| io::ErrorKind::Other)?;
    data["nonce"] = json!(format!("{:032x}", u128::from_le_bytes(nonce)));
    frame(out, 1, data.to_string().as_bytes())
}
fn update(out: &mut impl Write, activity: &Value) -> io::Result<()> {
    command(
        out,
        json!({"cmd":"SET_ACTIVITY","args":{"pid":std::process::id(),"activity":activity}}),
    )
}

#[derive(Default)]
struct Rpc {
    ready: bool,
    activity: Value,
    sent: Option<Instant>,
    buffer: Vec<u8>,
}
impl Rpc {
    fn handle(&mut self, out: &mut impl Write, invite: &impl Fn(String)) -> io::Result<()> {
        while self.buffer.len() >= 8 {
            let op = u32::from_le_bytes(self.buffer[0..4].try_into().unwrap());
            let len = u32::from_le_bytes(self.buffer[4..8].try_into().unwrap()) as usize;
            if len > LIMIT {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if self.buffer.len() < len + 8 {
                break;
            }
            let body = &self.buffer[8..8 + len];
            match op {
                3 => frame(out, 4, body)?,
                2 => return Err(io::ErrorKind::ConnectionAborted.into()),
                1 => {
                    let data: Value = serde_json::from_slice(body)?;
                    match data["evt"].as_str() {
                        Some("READY") if !self.ready => {
                            self.ready = true;
                            command(out, json!({"cmd":"SUBSCRIBE","evt":"ACTIVITY_JOIN"}))?;
                        }
                        Some("ACTIVITY_JOIN") if self.ready && data["cmd"] == "DISPATCH" => {
                            if let Some(code) = data["data"]["secret"]
                                .as_str()
                                .filter(|s| together::valid_code(s))
                            {
                                invite(code.to_owned());
                            }
                        }
                        Some("ERROR") => return Err(io::ErrorKind::InvalidData.into()),
                        _ => {}
                    }
                }
                _ => {}
            }
            self.buffer.drain(..8 + len);
        }
        Ok(())
    }

    fn publish(&mut self, out: &mut impl Write, next: Value) -> io::Result<()> {
        if !self.ready {
            return Ok(());
        }
        // Ignore changing playback time until the next periodic refresh.
        if self
            .sent
            .is_some_and(|t| t.elapsed() < Duration::from_secs(15))
        {
            if let Some(obj) = self.activity.as_object_mut() {
                obj.insert("timestamps".into(), next["timestamps"].clone());
            }
            if self.activity == next {
                return Ok(());
            }
        }
        update(out, &next)?;
        self.activity = next;
        self.sent = Some(Instant::now());
        Ok(())
    }
}

fn run(mut pipe: File, rx: mpsc::Receiver<Value>, invite: impl Fn(String)) -> io::Result<()> {
    frame(
        &mut pipe,
        0,
        json!({"v":1,"client_id":APP_ID}).to_string().as_bytes(),
    )?;
    let start = Instant::now();
    let mut rpc = Rpc::default();
    let mut latest = Value::Null;
    loop {
        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(value) => latest = rx.try_iter().last().unwrap_or(value),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if rpc.ready {
                    update(&mut pipe, &Value::Null)?;
                }
                return Ok(());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if !rpc.ready && start.elapsed() > Duration::from_secs(3) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut available = 0;
        // SAFETY: the handle belongs to this live pipe and only 'available' is written.
        if unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available > 0 {
            let mut chunk = [0u8; 8192];
            let n = pipe.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            rpc.buffer.extend_from_slice(&chunk[..n]);
            rpc.handle(&mut pipe, &invite)?;
        }
        rpc.publish(&mut pipe, latest.clone())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn private_session_blocks_publication_and_invites() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::initial(
            dir.path().into(),
            File::create(dir.path().join("test.lock")).unwrap(),
            Library::default(),
            crate::library::Profiles::read(dir.path()).unwrap(),
            0,
        );
        assert!(!app.discord_enabled());
        app.lib.discord_presence = true;
        assert!(app.discord_enabled());
        app.lib.private = true;
        assert!(!app.discord_enabled());
        app.discord_invite(&Context::default(), "abcdefghijklmnopqrstuv-_".into());
        assert!(!app.together.connecting());
        assert_eq!(app.page, "Home");
    }

    #[test]
    fn profile_requires_opt_in_and_full_rooms_omit_join_secret() {
        assert!(!Library::default().discord_presence);
        let lib =
            crate::backup::profile(json!({"settings":{"discordPresence":true}}), None).unwrap();
        assert!(!lib.discord_presence);
        let a = Anime {
            title: "ONE PIECE".into(),
            cover: r"C:\cover.jpg".into(),
            ..Default::default()
        };
        let paused = watching(&a, 1, "Pilot", true, 30.);
        assert_eq!(paused["state"], "Episode 1 · Pilot");
        assert_eq!(paused["timestamps"], json!({}));
        assert_eq!(paused["assets"]["large_image"], "nen");
        let secret = "abcdefghijklmnopqrstuv-_";
        let full = with_room(paused, Some((secret, 10)));
        assert!(!full.to_string().contains(secret));
        let open = with_room(Value::Null, Some((secret, 1)));
        assert_eq!(open["secrets"]["join"], secret);
        assert_eq!(open["party"]["id"], full["party"]["id"]);
    }

    #[test]
    fn mock_rpc_fragmented_messages_ping_invites_and_clear() {
        let mut wire = Vec::new();
        let mut rpc = Rpc::default();
        let mut output = Vec::new();
        let invites = RefCell::new(vec![]);
        let invite = |s| invites.borrow_mut().push(s);
        frame(&mut wire, 1, br#"{"evt":"READY"}"#).unwrap();
        for byte in wire {
            rpc.buffer.push(byte);
            rpc.handle(&mut output, &invite).unwrap();
        }
        let subscribe: Value = serde_json::from_slice(&output[8..]).unwrap();
        assert_eq!(subscribe["cmd"], "SUBSCRIBE");
        output.clear();
        frame(&mut rpc.buffer, 3, b"ping").unwrap();
        for code in ["not valid", "abcdefghijklmnopqrstuv-_"] {
            let packet = json!({"cmd":"DISPATCH","evt":"ACTIVITY_JOIN","data":{"secret":code}});
            frame(&mut rpc.buffer, 1, packet.to_string().as_bytes()).unwrap();
        }
        rpc.handle(&mut output, &invite).unwrap();
        assert_eq!(output[0], 4);
        assert_eq!(&output[8..], b"ping");
        assert_eq!(invites.into_inner(), vec!["abcdefghijklmnopqrstuv-_"]);
        output.clear();
        rpc.publish(
            &mut output,
            json!({"details":"test","timestamps":{"start":1}}),
        )
        .unwrap();
        let size = output.len();
        assert!(size > 8);
        rpc.publish(
            &mut output,
            json!({"details":"test","timestamps":{"start":2}}),
        )
        .unwrap();
        assert_eq!(size, output.len());
        output.clear();
        rpc.publish(&mut output, Value::Null).unwrap();
        let clear: Value = serde_json::from_slice(&output[8..]).unwrap();
        assert_eq!(clear["cmd"], "SET_ACTIVITY");
        assert_eq!(clear["args"]["activity"], Value::Null);
        rpc.buffer = vec![0xff; 8];
        assert!(rpc.handle(&mut output, &|_| {}).is_err());
    }
}
