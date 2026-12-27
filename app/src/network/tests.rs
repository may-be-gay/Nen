use super::*;
use crate::catalog;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, UdpSocket},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

fn fixture() -> (Adapter, Binding) {
    let a = adapter::test_adapter();
    let b = Binding {
        id: a.id.clone(),
        name: a.name.clone(),
        address: None,
    };
    (a, b)
}

#[test]
fn device_identity_and_optional_address_survive_profile_changes() {
    let root = tempfile::tempdir().unwrap();
    let (mut a, mut b) = fixture();
    let mut profiles = crate::library::Profiles::read(root.path()).unwrap();
    assert!(profiles.network.is_none());
    profiles.save(root.path()).unwrap();
    assert!(
        !std::fs::read_to_string(root.path().join("profiles.json"))
            .unwrap()
            .contains("network")
    );
    let ipv4 = a.addresses[0];
    let ipv6 = a.addresses[1];
    a.name = "New name".into();
    assert_eq!(b.find(&[a.clone()]).unwrap().source(ipv6).unwrap().ip, ipv6);
    b.address = Some(ipv4);
    let pinned = b.find(&[a.clone()]).unwrap();
    assert!(pinned.source(ipv6).is_err());
    assert_eq!(pinned.source(ipv4).unwrap().ip, ipv4);
    a.up = false;
    assert_eq!(b.find(&[a.clone()]), None);
    a.up = true;
    a.addresses.remove(0);
    assert_eq!(b.find(&[a.clone()]), None);
    a.addresses.push(ipv4);
    a.id = "unrelated".into();
    a.name = b.name.clone();
    assert_eq!(b.find(&[a]), None);
    assert_eq!(b.find(&[]), None);
    profiles.network = Some(b.clone());
    profiles.names.insert(1, "Other".into());
    profiles.active = 1;
    profiles.save(root.path()).unwrap();
    assert_eq!(
        crate::library::Profiles::read(root.path()).unwrap().network,
        Some(b)
    );
}

#[test]
fn local_api_is_not_a_remote_url_or_a_lookalike() {
    assert!(local("http://nen:secret@127.0.0.1:4825/torrents/id"));
    assert!(local("http://127.0.0.1:4848/torrents?list_only=true"));
    for url in [
        "https://example.com/",
        "http://127.0.0.1:42@elsewhere.invalid/",
        "http://127.0.0.1.example:42/",
        "file:///test",
        "http://127.1:8080/",
        "http://127.0.0.1:80\\@example.org/",
        "http://nen:pw@127.0.0.1:0/",
    ] {
        assert!(!local(url));
    }
}

#[test]
fn winsock_binds_tcp_and_connected_udp_by_family() {
    let route = adapter::test_adapter().route(None).unwrap();
    for source in route.0.into_iter().flatten() {
        let socket = source.socket(socket2::Type::STREAM).unwrap();
        assert_eq!(
            socket.local_addr().unwrap().as_socket().unwrap().ip(),
            source.ip
        );
        let server = UdpSocket::bind((source.ip, 0)).unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let sender: UdpSocket = source.socket(socket2::Type::DGRAM).unwrap().into();
        sender.connect(server.local_addr().unwrap()).unwrap();
        sender.send(b"hello").unwrap();
        let mut buf = [0; 5];
        let (_, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(from.ip(), source.ip);
        assert_eq!(&buf, b"hello");
    }
}

fn until(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "Network state did not update");
        thread::sleep(Duration::from_millis(10));
    }
}

fn get(access: &Access, addr: SocketAddr) -> std::process::Child {
    let mut curl = catalog::command("curl.exe");
    curl.arg("-q").env("NO_PROXY", "*");
    access.curl(&mut curl);
    curl.args(["--silent", "--max-time", "4", "--fail"])
        .arg(format!("http://{addr}/fixture"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

fn accept(listener: &TcpListener) -> TcpStream {
    let mut pending = None;
    until(|| {
        pending = listener.accept().ok();
        pending.is_some()
    });
    let (mut stream, _) = pending.unwrap();
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut buf = [0; 8192];
    let n = stream.read(&mut buf).unwrap();
    assert!(buf[..n].starts_with(b"GET /fixture HTTP/"));
    stream
}

#[test]
fn authenticated_relay_drops_open_sockets_and_waits_for_same_adapter() {
    let online = Arc::new(AtomicBool::new(true));
    let toggle = online.clone();
    let (a, b) = fixture();
    let relay = Relay::with_resolver(Context::default(), Duration::from_millis(25), move || {
        a.route(None).filter(|_| toggle.load(Ordering::SeqCst))
    })
    .unwrap();
    let proxy = url::Url::parse(&relay.url).unwrap();
    let mut anonymous = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port().unwrap())).unwrap();
    anonymous
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    anonymous.write_all(&[5, 1, 0]).unwrap();
    assert!(matches!(anonymous.read(&mut [0; 2]), Ok(0) | Err(_)));
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    server.set_nonblocking(true).unwrap();
    let addr = server.local_addr().unwrap();
    let access = Access(Arc::new(Policy::Bound(b, relay)));
    let mut first = get(&access, addr);
    let mut connected = accept(&server);
    online.store(false, Ordering::SeqCst);
    until(|| access.0.status().is_err());
    assert!(matches!(connected.read(&mut [0; 8]), Ok(0) | Err(_)));
    assert!(!first.wait().unwrap().success());
    // Even a helper that already has the local proxy URL cannot fall back
    // when the route is down or NO_PROXY was set in the parent environment.
    assert!(!get(&access, addr).wait().unwrap().success());
    assert!(server.accept().is_err());
    online.store(true, Ordering::SeqCst);
    until(|| access.0.status().is_ok());
    let final_request = get(&access, addr);
    let mut stream = accept(&server);
    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
        .unwrap();
    let output = final_request.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(&output.stdout, b"ok");
}

#[test]
#[ignore = "Opt-in Windows network check. Set NEN_TEST_ADAPTER to an active adapter name."]
fn check_selected_windows_adapter() {
    let name = std::env::var("NEN_TEST_ADAPTER").expect("Select a test adapter");
    let adapter = adapter::enumerate()
        .unwrap()
        .into_iter()
        .find(|a| a.name == name)
        .unwrap();
    let v4 = adapter
        .addresses
        .iter()
        .copied()
        .find(IpAddr::is_ipv4)
        .unwrap();
    let binding = Binding {
        id: adapter.id,
        name,
        address: Some(v4),
    };
    let ctx = Context::default();
    initialize(&ctx, Some(binding));
    let access = access().unwrap();
    let route = access.0.status().unwrap().unwrap();
    let names = route
        .source(v4)
        .unwrap()
        .lookup("graphql.anilist.co", 443)
        .unwrap();
    assert!(!names.is_empty());
    let stream = access
        .connect("graphql.anilist.co", 443, Duration::from_secs(10))
        .unwrap();
    assert_eq!(stream.local_addr().unwrap().ip(), v4);
    drop(stream);
    assert!(check_anilist());
    drop(access);
    initialize(&ctx, None);
    eprintln!("Scoped Windows DNS, pinned TCP and HTTPS through the selected adapter passed");
}
