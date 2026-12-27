"""Check the Windows helpers with a private SOCKS endpoint and a local clip.
No tracker, media service, user library or VPN is needed.
"""
import base64
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess as sp
import sys
import tempfile
import threading
import time
import urllib.request as http

target = Path(__file__).resolve().parents[1] / "target"
helpers = target / "installer-project" / "payload"
engine = helpers / "rqbit.exe"
mpv = helpers / "mpv.exe"
if len(sys.argv) != 2 or not 1024 < Path(sys.argv[1]).stat().st_size < 16 * 1024 * 1024:
    raise SystemExit("Supply a local test clip under 16 MiB.")
data = Path(sys.argv[1]).read_bytes()
user = "nen"
secret = secrets.token_hex(24)
env = {k: v for k, v in os.environ.items() if not k.startswith("RQBIT_") and not k.upper().endswith("_PROXY")}
flags = sp.CREATE_NO_WINDOW
loop = "127.0.0.1"
api = http.build_opener(http.ProxyHandler({}))
accepted = []
errors = []
pieces = b"".join(hashlib.sha1(data[n:n + 16384]).digest() for n in range(0, len(data), 16384))
info = b"d6:lengthi%de4:name8:test.mkv12:piece lengthi16384e6:pieces%d:" % (len(data), len(pieces)) + pieces + b"e"
digest = hashlib.sha1(info).digest()


def server():
    return socket.create_server((loop, 0))


def port(s):
    return s.getsockname()[1]


def read(s, size):
    block = b""
    while len(block) < size:
        more = s.recv(size - len(block))
        assert more, "Connection ended early"
        block += more
    return block


def field(s):
    return read(s, read(s, 1)[0])


def handle(s):
    try:
        with s:
            s.settimeout(5)
            assert read(s, 1) == b"\x05" and 2 in field(s), "Missing SOCKS authentication"
            s.sendall(b"\x05\x02")
            assert read(s, 1) == b"\x01"
            assert field(s).decode() == user and field(s).decode() == secret
            s.sendall(b"\x01\x00")
            assert read(s, 3) == b"\x05\x01\x00"
            family = read(s, 1)[0]
            name = field(s).decode() if family == 3 else socket.inet_ntoa(read(s, 4))
            remote = int.from_bytes(read(s, 2), "big")
            assert remote == port(bypass)
            s.sendall(b"\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x01")
            first = read(s, 1)
            if first == b"\x13":
                assert name == loop and read(s, 19) == b"BitTorrent protocol"
                assert read(s, 28)[8:] == digest
                accepted.append("peer")
                return
            request = first
            while b"\r\n\r\n" not in request and len(request) < 16384:
                request += read(s, 1)
            path = request.split(b" ")[1].split(b"?")[0].decode()
            assert name == "localhost", f"Expected proxy-side DNS, saw {name}"
            if path == "/announce":
                body = b"d8:intervali600e5:peers6:" + socket.inet_aton(loop) + struct.pack("!H", remote) + b"e"
                kind = "text/plain"
            elif path == "/media.torrent":
                body, kind = torrent, "application/x-bittorrent"
            else:
                assert path == "/clip.mkv", path
                body, kind = data, "video/x-matroska"
            accepted.append(path)
            reply = f"HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
            s.sendall(reply + body)
    except Exception as exc:
        errors.append(repr(exc))


def serve():
    while True:
        try:
            s, _ = proxy.accept()
        except OSError:
            return
        threading.Thread(target=handle, args=(s,), daemon=True).start()


def assert_no_bypass(s):
    s.setblocking(False)
    try:
        if s.type == socket.SOCK_STREAM:
            s.accept()
        else:
            s.recvfrom(500)
    except BlockingIOError:
        return
    raise AssertionError("Helper bypassed the network selection")


with server() as proxy, server() as bypass, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp, tempfile.TemporaryDirectory(dir=target) as work:
    udp.bind((loop, 0))
    base = f"http://localhost:{port(bypass)}"
    web = (base + "/announce").encode()
    tracker = f"udp://{loop}:{port(udp)}/announce".encode()
    torrent = b"d8:announce%d:" % len(web) + web + b"13:announce-listll%d:" % len(web) + web + b"el%d:" % len(tracker) + tracker + b"ee4:info" + info + b"e"
    url = f"socks5h://{user}:{secret}@{loop}:{port(proxy)}"
    threading.Thread(target=serve, daemon=True).start()
    env["ALL_PROXY"] = url
    proc = sp.run([mpv, f"--http-proxy={url}", "--curl-enabled=yes", "--access-references=no",
                   "--no-config", "--idle=no", "--keep-open=no", "--force-window=no",
                   "--vo=null", "--ao=null", "--no-terminal", "--load-scripts=no",
                   "--frames=1", "--ytdl=no", "--network-timeout=3", "--curl-max-retries=0", "--",
                   base + "/clip.mkv"], timeout=12, env=env, creationflags=flags)
    assert not errors and "/clip.mkv" in accepted and proc.returncode == 0, (errors, accepted, proc.returncode)
    print("PASS mpv decoded a local video through authenticated SOCKS with proxy DNS")
    del env["ALL_PROXY"]
    with server() as tmp:
        addr = f"{loop}:{port(tmp)}"
    auth = "nen:" + secrets.token_hex(24)
    env.update(RQBIT_HTTP_BASIC_AUTH_USERPASS=auth, RQBIT_SOCKS_PROXY_URL=url, NEN_ADAPTER_ID="nonexistent-test-interface")
    cmd = [engine, "--nen-bound", "--disable-tcp-listen", "--worker-threads", "2",
           "--listen-ip", loop, "--disable-upnp-port-forward", "--disable-dht",
           "--disable-lsd", "--disable-dht-persistence", "--http-api-listen-addr", addr,
           "server", "start", "--disable-persistence", work]
    def call(path, body=None):
        req = http.Request(f"http://{addr}/torrents" + path, data=body)
        req.add_header("Authorization", "Basic " + base64.b64encode(auth.encode()).decode())
        return json.loads(api.open(req, timeout=6).read())
    c = sp.Popen(cmd, stdout=sp.DEVNULL, stderr=sp.DEVNULL, env=env, creationflags=flags)
    try:
        for _ in range(50):
            assert c.poll() is None, "The helper rejected --nen-bound"
            try:
                call("")
                break
            except OSError:
                time.sleep(.1)
        else:
            raise AssertionError("Engine did not start")
        result = call("?overwrite=true&only_files=0", (base + "/media.torrent").encode())
        assert result["details"]["info_hash"] == digest.hex()
        for _ in range(50):
            if "peer" in accepted or errors:
                break
            time.sleep(.1)
        assert not errors and {"/media.torrent", "/announce", "peer"} <= set(accepted), (errors, accepted)
        # Give the UDP task time to run in parallel with its HTTP counterpart.
        time.sleep(.5)
        assert_no_bypass(bypass)
        assert_no_bypass(udp)
        print("PASS engine metadata, HTTP tracker and peer handshake used authenticated SOCKS")
        print("PASS no direct TCP connection or UDP tracker packet on missing adapter")
    finally:
        c.terminate()
        c.wait(5)
