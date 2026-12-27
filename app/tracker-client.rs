// Nen modification to rqbit 9.1.0 (Apache-2.0). Keep the upstream wire
// protocol. Connect to a single tracker before sending or reading any data.
// The optional SOCKS connection covers TCP only. Bind UDP and look up
// tracker names on exactly the same adapter, with no system fallback.
#[path = "nen_adapter.rs"]
mod adapter;

fn selected_route() -> std::io::Result<adapter::Route> {
    let id = std::env::var("NEN_ADAPTER_ID").map_err(|_| adapter::unavailable())?;
    let pin = std::env::var_os("NEN_ADAPTER_IP")
        .map(|s| {
            s.to_string_lossy()
                .parse()
                .map_err(|_| adapter::unavailable())
        })
        .transpose()?;
    adapter::enumerate()?
        .iter()
        .find(|a| a.id == id)
        .and_then(|a| a.route(pin))
        .ok_or_else(adapter::unavailable)
}

pub(crate) async fn tracker_addresses(name: &str, port: u16) -> anyhow::Result<Vec<SocketAddr>> {
    if std::env::var_os("NEN_ADAPTER_ID").is_none() {
        return Ok(tokio::net::lookup_host((name, port)).await?.collect());
    }
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || {
        let route = selected_route()?;
        Ok(route
            .0
            .into_iter()
            .flatten()
            .flat_map(|source| source.lookup(&name, port).unwrap_or_default())
            .collect())
    })
    .await?
}

#[derive(Clone)]
pub struct UdpTrackerClient(CancellationToken);

impl UdpTrackerClient {
    pub async fn new(
        token: CancellationToken,
        device: Option<&BindDevice>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(device.is_none(), "Device binding is unavailable");
        Ok(Self(token))
    }

    async fn exchange(
        socket: &tokio::net::UdpSocket,
        request: Request,
        v6: bool,
    ) -> anyhow::Result<Response> {
        let tid = new_transaction_id();
        let mut packet = [0; 1024];
        let len = request.serialize(tid, &mut packet)?;
        socket.send(&packet[..len]).await?;
        let mut buf = vec![0; 16384];
        loop {
            let len = socket.recv(&mut buf).await?;
            let (id, response) = Response::parse(&buf[..len], v6)?;
            if id == tid {
                if let Response::Error(e) = response {
                    bail!("tracker error: {e}");
                }
                return Ok(response);
            }
        }
    }

    pub async fn announce(
        &self,
        tracker: SocketAddr,
        fields: AnnounceFields,
    ) -> anyhow::Result<AnnounceResponse> {
        use socket2::{Domain, Socket, Type};
        let tracker = SocketAddr::new(tracker.ip().to_canonical(), tracker.port());
        let socket = if std::env::var_os("NEN_ADAPTER_ID").is_some() {
            tokio::task::spawn_blocking(move || {
                selected_route()?.source(tracker.ip())?.socket(Type::DGRAM)
            })
            .await??
        } else {
            Socket::new(Domain::for_address(tracker), Type::DGRAM, None)?
        };
        socket.connect(&tracker.into())?;
        socket.set_nonblocking(true)?;
        let socket = tokio::net::UdpSocket::from_std(socket.into())?;
        let v6 = tracker.is_ipv6();
        let announce = async {
            let Response::Connect(id) = Self::exchange(&socket, Request::Connect, v6).await? else {
                bail!("unexpected tracker connection response");
            };
            match Self::exchange(&socket, Request::Announce(id, fields), v6).await? {
                Response::Announce(reply) => Ok(reply),
                _ => bail!("unexpected tracker announcement response"),
            }
        };
        tokio::select! {
            _ = self.0.cancelled() => bail!("session closed"),
            reply = tokio::time::timeout(Duration::from_secs(10), announce) => reply?,
        }
    }
}
