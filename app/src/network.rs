//! Network policy for this installation. An absent selection preserves normal
//! Windows routing. An unavailable selection is never equivalent to "Any".
pub mod adapter;
mod relay;
#[cfg(test)]
mod tests;

use adapter::{Adapter, Route};
use eframe::egui::Context;
use relay::Relay;
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    process::Command,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub id: String,
    pub name: String,
    pub address: Option<IpAddr>,
}

impl Binding {
    pub fn find(&self, all: &[Adapter]) -> Option<Route> {
        all.iter().find(|a| a.id == self.id)?.route(self.address)
    }

    fn resolve(&self) -> Option<Route> {
        self.find(&adapter::enumerate().ok()?)
    }
}

#[derive(Default)]
enum Policy {
    #[default]
    System,
    Bound(Binding, Relay),
    Blocked,
}

#[derive(Default)]
struct Gate {
    current: Arc<Policy>,
    changing: bool,
}

static NETWORK: LazyLock<Mutex<Gate>> = LazyLock::new(Default::default);
const WAIT: &str = "Waiting for the selected network. Check Settings > App > Network interface.";
pub const FAILED: &str =
    "Could not start network binding. Check Settings > App > Network interface.";

impl Policy {
    fn start(ctx: &Context, binding: Option<Binding>) -> Result<Self, String> {
        match binding {
            None => Ok(Self::System),
            Some(b) => {
                let relay = Relay::start(b.clone(), ctx.clone()).map_err(|_| FAILED.to_owned())?;
                Ok(Self::Bound(b, relay))
            }
        }
    }
    fn status(&self) -> Result<Option<Route>, &'static str> {
        match self {
            Self::System => Ok(None),
            Self::Bound(_, relay) => relay.route().map(Some).ok_or(WAIT),
            Self::Blocked => Err(FAILED),
        }
    }
}

pub fn initialize(ctx: &Context, binding: Option<Binding>) {
    let policy = Policy::start(ctx, binding).unwrap_or(Policy::Blocked);
    NETWORK.lock().unwrap().current = Arc::new(policy);
}

#[cfg(test)]
pub(crate) fn use_loopback_adapter(ctx: &Context, online: Arc<std::sync::atomic::AtomicBool>) {
    let device = adapter::test_adapter();
    let binding = Binding {
        id: device.id.clone(),
        name: device.name.clone(),
        address: None,
    };
    let relay = Relay::with_resolver(ctx.clone(), Duration::from_millis(25), move || {
        device
            .route(None)
            .filter(|_| online.load(std::sync::atomic::Ordering::SeqCst))
    })
    .unwrap();
    NETWORK.lock().unwrap().current = Arc::new(Policy::Bound(binding, relay));
}

pub fn status() -> Result<Option<Route>, &'static str> {
    let gate = NETWORK.lock().unwrap();
    if gate.changing {
        return Err("Switching network interface…");
    }
    gate.current.status()
}

pub fn check_anilist() -> bool {
    crate::catalog::fetch(
        "https://graphql.anilist.co",
        Some(serde_json::json!({"query":"{__typename}"})),
        &["--max-time", "10"],
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    .is_some_and(|v| v["data"]["__typename"].is_string())
}

/// Stop accepting new requests until outstanding work is done. Switching
/// must not leave a curl transfer or a torrent running under the old policy.
pub struct Change {
    next: Option<Arc<Policy>>,
}

impl Change {
    pub fn start(ctx: &Context, binding: Option<Binding>) -> Result<Self, String> {
        let next = Some(Arc::new(Policy::start(ctx, binding)?));
        let mut gate = NETWORK.lock().unwrap();
        if gate.changing {
            return Err("Network change in progress.".into());
        }
        gate.changing = true;
        Ok(Self { next })
    }
    pub fn ready(&self) -> bool {
        Arc::strong_count(&NETWORK.lock().unwrap().current) == 1
    }
    pub fn apply(mut self) {
        let mut gate = NETWORK.lock().unwrap();
        debug_assert_eq!(Arc::strong_count(&gate.current), 1);
        gate.current = self.next.take().unwrap();
        gate.changing = false;
    }
}
impl Drop for Change {
    fn drop(&mut self) {
        if self.next.is_some() {
            NETWORK.lock().unwrap().changing = false;
        }
    }
}

/// Keep this guard alive as long as the associated connection or child process.
pub struct Access(Arc<Policy>);

pub fn access() -> Result<Access, String> {
    let gate = NETWORK.lock().unwrap();
    if gate.changing {
        return Err("Switching network interface…".into());
    }
    gate.current.status()?;
    Ok(Access(gate.current.clone()))
}

/// Do this only on a download error. A disconnect can make the writer exit
/// before the background watcher observes the missing interface.
pub fn check_disconnect() {
    if let Ok(access) = access()
        && let Policy::Bound(binding, relay) = &*access.0
        && let Some(previous) = relay.route()
        && binding.resolve() != Some(previous)
    {
        relay.invalidate(previous);
    }
}

// These are local IPC requests to the authenticated torrent server. Never
// allow redirects or let a system proxy receive the local credentials.
pub fn local(url: &str) -> bool {
    // Match only the literal authority we generate. curl and URL parsers can
    // disagree on backslashes, alternate IPv4 notation and embedded user info.
    let Some((authority, _)) = url.strip_prefix("http://").and_then(|s| s.split_once('/')) else {
        return false;
    };
    let host = match authority.split_once('@') {
        Some((user, host))
            if user.strip_prefix("nen:").is_some_and(|pw| {
                !pw.is_empty() && pw.bytes().all(|b| b.is_ascii_alphanumeric())
            }) =>
        {
            host
        }
        Some(_) => return false,
        None => authority,
    };
    host.strip_prefix("127.0.0.1:").is_some_and(|s| {
        s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u16>().is_ok_and(|port| port > 0)
    })
}

pub fn curl(command: &mut Command, url: &str) -> Result<Option<Access>, String> {
    command.arg("-q");
    if local(url) {
        command.args(["--noproxy", "*", "--max-redirs", "0"]);
        return Ok(None);
    }
    let guard = access()?;
    guard.curl(command);
    Ok(Some(guard))
}

pub fn media(command: &mut Command, source: &std::ffi::OsStr) -> Result<Option<Access>, String> {
    command.env_remove("NEN_MEDIA_PROXY");
    let url = source.to_str().unwrap_or_default();
    if local(url) {
        // A torrent stream is served by our authenticated local worker.
        // Its external traffic already goes through the selected network.
        clear_proxies(command);
        command.env("NO_PROXY", "127.0.0.1");
    } else if url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    }) {
        let access = access()?;
        access.player(command);
        return Ok(Some(access));
    }
    // Local files remain playable when offline. Prevent embedded references
    // from starting an unrestricted request in the player or preview process.
    if !matches!(&*NETWORK.lock().unwrap().current, Policy::System) {
        command.arg("--access-references=no");
    }
    Ok(None)
}

fn clear_proxies(command: &mut Command) {
    // Windows environment names are case insensitive. In particular, an
    // inherited NO_PROXY=* must not bypass the selected network.
    for name in ["NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        command.env_remove(name);
    }
}

impl Access {
    fn curl(&self, command: &mut Command) {
        if let Policy::Bound(_, relay) = &*self.0 {
            clear_proxies(command);
            command.args([
                "--proxy",
                &relay.url,
                "--noproxy",
                "",
                "--proto",
                "=http,https",
            ]);
        }
    }

    pub fn engine(&self, command: &mut Command) {
        command
            .env_remove("NEN_ADAPTER_ID")
            .env_remove("NEN_ADAPTER_IP");
        if let Policy::Bound(binding, relay) = &*self.0 {
            clear_proxies(command);
            command
                .env_remove("RQBIT_BIND_DEVICE")
                .env("NEN_ADAPTER_ID", &binding.id)
                .env("RQBIT_SOCKS_PROXY_URL", &relay.url)
                .arg("--nen-bound");
            if let Some(pin) = binding.address {
                command.env("NEN_ADAPTER_IP", pin.to_string());
            }
        }
    }

    fn player(&self, command: &mut Command) {
        if let Policy::Bound(_, relay) = &*self.0 {
            clear_proxies(command);
            command
                .arg(format!("--http-proxy={}", relay.url))
                .args(["--curl-enabled=yes", "--access-references=no"])
                .env("ALL_PROXY", &relay.url)
                .env("NEN_MEDIA_PROXY", &relay.url);
        }
    }

    pub fn connect(&self, host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
        let start = Instant::now();
        let remaining = || timeout.saturating_sub(start.elapsed());
        let route = self.0.status().map_err(io::Error::other)?;
        let Some(route) = route else {
            return (host, port)
                .to_socket_addrs()?
                .find_map(|addr| TcpStream::connect_timeout(&addr, remaining()).ok())
                .ok_or_else(adapter::unavailable);
        };
        let literal = host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .ok()
            .map(|ip| ip.to_canonical());
        for source in route.0.into_iter().flatten() {
            let targets = if let Some(ip) = literal {
                if source.ip.is_ipv6() != ip.is_ipv6() {
                    continue;
                }
                vec![SocketAddr::new(ip, port)]
            } else {
                source.lookup(host, port).unwrap_or_default()
            };
            for target in targets {
                let Ok(socket) = source.socket(socket2::Type::STREAM) else {
                    continue;
                };
                if socket
                    .connect_timeout(&target.into(), remaining().min(Duration::from_secs(4)))
                    .is_ok()
                {
                    return Ok(socket.into());
                }
            }
        }
        Err(adapter::unavailable())
    }
}
