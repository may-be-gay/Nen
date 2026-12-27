//! Only started with an explicit binding. curl, mpv and rqbit all support
//! authenticated SOCKS5 with proxy-side DNS. They keep their own TLS sessions.
//! Each new TCP socket and Windows DNS request is scoped to the selected NIC.
use super::{
    Binding,
    adapter::{self, Route, Source},
};
use eframe::egui::Context;
use socket2::Type;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, RwLock},
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::oneshot,
    task::{JoinSet, spawn_blocking},
    time::{self, timeout},
};

const HANDSHAKE: Duration = Duration::from_secs(12);
const MAX_CONNECTIONS: usize = 512;

pub(super) struct Relay {
    pub url: String,
    current: Arc<RwLock<Option<Route>>>,
    // Dropping the sender stops the listener and every in-flight connection.
    _stop: oneshot::Sender<()>,
}

impl Relay {
    pub fn start(binding: Binding, ctx: Context) -> io::Result<Self> {
        Self::with_resolver(ctx, Duration::from_secs(2), move || binding.resolve())
    }

    pub(super) fn with_resolver(
        ctx: Context,
        interval: Duration,
        resolve: impl Fn() -> Option<Route> + Send + Clone + 'static,
    ) -> io::Result<Self> {
        let mut key = [0; 24];
        getrandom::fill(&mut key)
            .map_err(|_| io::Error::other("Cannot initialize network access."))?;
        let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("socks5h://nen:{key}@{}", listener.local_addr()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(12)
            .thread_name("Nen DNS")
            .build()?;
        let (stop, finished) = oneshot::channel();
        let current = Arc::new(RwLock::new(resolve()));
        let state = current.clone();
        thread::Builder::new()
            .name("Nen network".into())
            .spawn(move || {
                let key: Arc<str> = key.into();
                runtime.block_on(async {
                    if let Ok(listener) = TcpListener::from_std(listener) {
                        let mut refresh = time::interval(interval);
                        refresh.tick().await;
                        refresh.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
                        serve(
                            listener,
                            key,
                            state.clone(),
                            ctx.clone(),
                            finished,
                            async || {
                                let check = resolve.clone();
                                refresh.tick().await;
                                spawn_blocking(check).await.unwrap_or_default()
                            },
                        )
                        .await;
                    }
                });
                *state.write().unwrap() = None;
                ctx.request_repaint();
                runtime.shutdown_background();
            })?;
        Ok(Self {
            url,
            current,
            _stop: stop,
        })
    }

    pub fn route(&self) -> Option<Route> {
        *self.current.read().unwrap()
    }

    /// A network read can fail before the next adapter poll. Block requests
    /// until the relay has inspected the new route and closed the old sockets.
    pub fn invalidate(&self, stale: Route) {
        let mut current = self.current.write().unwrap();
        if *current == Some(stale) {
            *current = None;
        }
    }
}

async fn serve(
    listener: TcpListener,
    key: Arc<str>,
    state: Arc<RwLock<Option<Route>>>,
    ctx: Context,
    mut stop: oneshot::Receiver<()>,
    mut refresh: impl AsyncFnMut() -> Option<Route>,
) {
    let mut tasks = JoinSet::new();
    let mut route = *state.read().unwrap();
    loop {
        // Keep a single refresh in flight even under heavy peer churn.
        let next = refresh();
        tokio::pin!(next);
        let updated = loop {
            tokio::select! {
                _ = &mut stop => return,
                ready = &mut next => break ready,
                _ = tasks.join_next(), if !tasks.is_empty() => {},
                result = listener.accept() => {
                    let Ok((stream, _)) = result else { return };
                    if let Some(r) = *state.read().unwrap() && tasks.len() < MAX_CONNECTIONS {
                        tasks.spawn(forward(stream, key.clone(), r));
                    }
                }
            }
        };
        let mut current = state.write().unwrap();
        if updated != route || *current != route {
            tasks.abort_all();
            route = updated;
            *current = route;
            drop(current);
            ctx.request_repaint();
        }
    }
}

async fn forward(mut local: TcpStream, key: Arc<str>, route: Route) -> io::Result<()> {
    local.set_nodelay(true)?;
    let mut remote = timeout(HANDSHAKE, async {
        let (host, port) = destination(&mut local, key.as_bytes()).await?;
        let result = match host {
            Host::Ip(ip) => {
                let ip = ip.to_canonical();
                connect(route.source(ip)?, SocketAddr::new(ip, port)).await
            }
            Host::Name(host) => resolve_connect(route, host, port).await,
        };
        // No payload forwarding until both authentication and connect succeed.
        let status = if result.is_ok() { 0 } else { 4 };
        local
            .write_all(&[5, status, 0, 1, 0, 0, 0, 0, 0, 0])
            .await?;
        result
    })
    .await??;
    remote.set_nodelay(true)?;
    tokio::io::copy_bidirectional_with_sizes(&mut local, &mut remote, 16 * 1024, 32 * 1024).await?;
    Ok(())
}

enum Host {
    Ip(IpAddr),
    Name(String),
}

// RFC 1928 CONNECT and RFC 1929 username/password only. The loopback endpoint
// has a per-session secret. It never listens on a LAN or accepts anonymous use.
async fn destination(stream: &mut TcpStream, key: &[u8]) -> io::Result<(Host, u16)> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    let mut buf = [0; 255];
    if stream.read_u8().await? != 5 {
        return Err(denied());
    }
    let n = stream.read_u8().await? as usize;
    stream.read_exact(&mut buf[..n]).await?;
    if !buf[..n].contains(&2) {
        return Err(denied());
    }
    stream.write_all(&[5, 2]).await?;
    stream.read_exact(&mut buf[..6]).await?;
    if &buf[..5] != b"\x01\x03nen" || buf[5] as usize != key.len() {
        return Err(denied());
    }
    stream.read_exact(&mut buf[..key.len()]).await?;
    if &buf[..key.len()] != key {
        return Err(denied());
    }
    stream.write_all(&[1, 0]).await?;
    stream.read_exact(&mut buf[..4]).await?;
    if buf[..3] != [5, 1, 0] {
        return Err(denied());
    }
    let host = match buf[3] {
        1 => Host::Ip(Ipv4Addr::from(stream.read_u32().await?).into()),
        4 => Host::Ip(Ipv6Addr::from(stream.read_u128().await?).into()),
        3 => {
            let n = stream.read_u8().await? as usize;
            stream.read_exact(&mut buf[..n]).await?;
            let s = std::str::from_utf8(&buf[..n]).map_err(|_| denied())?;
            match s.parse::<IpAddr>() {
                Ok(ip) => Host::Ip(ip),
                Err(_) => Host::Name(s.to_owned()),
            }
        }
        _ => return Err(denied()),
    };
    let port = stream.read_u16().await?;
    if port == 0 {
        return Err(denied());
    }
    Ok((host, port))
}

async fn connect(source: Source, target: SocketAddr) -> io::Result<TcpStream> {
    let socket = source.socket(Type::STREAM)?;
    socket.set_nonblocking(true)?;
    let socket = TcpSocket::from_std_stream(socket.into());
    timeout(Duration::from_secs(5), socket.connect(target)).await?
}

async fn resolve_connect(route: Route, host: String, port: u16) -> io::Result<TcpStream> {
    let mut attempts = JoinSet::new();
    for source in route.0.into_iter().flatten() {
        let name = host.clone();
        attempts.spawn(async move {
            let addrs = spawn_blocking(move || source.lookup(&name, port))
                .await
                .ok()?
                .ok()?;
            for addr in addrs {
                if let Ok(stream) = connect(source, addr).await {
                    return Some(stream);
                }
            }
            None
        });
    }
    while let Some(attempt) = attempts.join_next().await {
        if let Ok(Some(stream)) = attempt {
            return Ok(stream);
        }
    }
    Err(adapter::unavailable())
}
