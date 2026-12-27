"""Windows playback checks for the packaged player, run after build.ps1.
--local, --continuity and --live drive the app window on a private desktop.
--capture shows only the local test window and records its center pixels with
Windows Graphics Capture. Set NEN_CAPTURE_FFMPEG to a build with gfxcapture.
--clipboard uses a separate noninteractive window station and sends pointer
events directly to the overlay because Windows does not display its windows.
--sources also requires cargo build --locked --features player-fixture. Set
NEN_SOURCE_FIXTURE to override target/debug/nen-desktop.exe. This test uses
two local files without launching a torrent engine.
All cases use temporary, muted libraries. Only --live needs a stream.
"""

import ctypes as c
import ctypes.wintypes as w
import json
import msvcrt
import os
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import ExitStack
from pathlib import Path

u = c.windll.user32
k = c.windll.kernel32
H = w.HANDLE


def fn(d, n, ret, *args):
    f = getattr(d, n)
    f.argtypes = args
    f.restype = ret
    return f


class SI(c.Structure):
    _fields_ = [
        ("cb", w.DWORD),
        ("reserved", w.LPWSTR),
        ("desktop", w.LPWSTR),
        ("title", w.LPWSTR),
        ("values", w.DWORD * 8),
        ("show", w.WORD),
        ("cb2", w.WORD),
        ("reserved2", c.c_void_p),
        ("stdin", H),
        ("stdout", H),
        ("stderr", H),
    ]


class PI(c.Structure):
    _fields_ = [("process", H), ("thread", H), ("pid", w.DWORD), ("tid", w.DWORD)]


# IDs are AniList entries. Duration limits reject trailers, split shorts
# and series files selected in place of the film.
cases = {
    "one": (21, 1, "ONE PIECE", 1300, 1650),
    "slime": (101280, 1, "That Time I Got Reincarnated as a Slime", 1200, 1550),
    "slime2": (101280, 2, "That Time I Got Reincarnated as a Slime", 1200, 1550),
    "long": (21, 948, "ONE PIECE", 1300, 1650),
    "series": (1535, 2, "Death Note", 1250, 1650),
    "season": (16498, 3, "Attack on Titan", 1250, 1650),
    "part": (131681, 1, "Attack on Titan Final Season Part 2", 1250, 1650),
    "stage": (
        210482,
        1,
        "STEEL BALL RUN JoJo’s Bizarre Adventure 2nd - 3rd STAGE",
        1250,
        1800,
    ),
    "alias": (
        114745,
        1,
        "Made in Abyss: The Golden City of the Scorching Sun",
        1250,
        1650,
    ),
    "film": (21519, 1, "Your Name.", 6000, 6700),
    "movie": (199, 1, "Spirited Away", 7000, 7700),
    "short": (127690, 3, "PUI PUI MOLCAR", 140, 190),
}
clipboard = sys.argv[1:] == ["--clipboard"]
tools_test = sys.argv[1:] == ["--tools"]
continuity = tools_test or sys.argv[1:] == ["--continuity"]
capture = sys.argv[1:] == ["--capture"]
sources = sys.argv[1:] == ["--sources"]
local = capture or clipboard or continuity or sources or sys.argv[1:] == ["--local"]
if not local and (sys.argv[1:2] != ["--live"] or len(sys.argv) > 3):
    raise SystemExit(
        "Use --local, --capture, --continuity, --tools, --clipboard, --sources, --live [case] or --live all."
    )
case = sys.argv[2] if len(sys.argv) == 3 else "one"
if case == "all":
    failed = []
    for key in cases:
        if subprocess.run(
            [sys.executable, "-X", "utf8", __file__, "--live", key],
            check=False,
            timeout=270,
        ).returncode:
            failed.append(key)
    if failed:
        raise SystemExit("Failed: " + ", ".join(failed))
    raise SystemExit(0)
if local:
    title, shortest, longest = "Nen playback test", 89, 91
else:
    aid, episode, title, shortest, longest = cases[case]
print("Testing", title, flush=True)
base = Path(__file__).resolve().parents[1] / "target"
stack = ExitStack()
tmp = tempfile.TemporaryDirectory(dir=base)
data = Path(tmp.name)
package = base / "installer-project" / "payload"
output_prefix = "live-package-"
if local:
    output_prefix = "local-package-"
    # Catalog traffic must not change the layout while the test selects a local file.
    os.environ.update(HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1", NO_PROXY="")
    profile = {"version": 1, "volume": 0, "entries": {}, "private": True, "seek_seconds": 8}
    (data / "catalog").mkdir()
    (data / "catalog/home-false.json").write_text("[]")
    for filename in ["mpv.exe", "installed.txt"]:
        shutil.copyfile(package / filename, data / filename)
    binary = (os.getenv("NEN_SOURCE_FIXTURE", base / "debug/nen-desktop.exe")
              if sources else os.getenv("NEN_TEST_PLAYER", package / "Nen.exe"))
    shutil.copyfile(binary, data / "Nen.exe")
    clip = data / (title + ".mkv")
    # Let mpv read real chapter boundaries from the container. No test
    # messages or marker service are needed to trigger the skip controls.
    # In the continuity test the ending begins inside the Next window.
    ending_start = 78 if continuity else 70
    chapters = data / "chapters.txt"
    chapters.write_text(
        ";FFMETADATA1\n"
        + "".join(
            f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={start*1000}\nEND={end*1000}\ntitle={name}\n"
            for start, end, name in [
                (0, 18, "Opening"),
                (18, 28, "Recap"),
                (28, ending_start, "Episode"),
                (ending_start, 82, "Ending"),
                (82, 90, "Preview"),
            ]
        ),
        encoding="utf8",
    )
    # Two alternating colours distinguish real video from a frozen or black window.
    flash = "0xd8c5a0:t=fill:enable='lt(mod(t,2),1)'" if capture else "white:t=fill:enable='between(t,0,1)'"
    subprocess.run(
        [
            "ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
            "color=c=0x63768a:s=640x360:r=24:d=90,"
            f"drawbox=color={flash}",
            "-f", "ffmetadata", "-i", str(chapters), "-map_chapters", "1",
            "-c:v", "mpeg4",
            "-g", "12", str(clip),
        ],
        check=True,
        creationflags=subprocess.CREATE_NO_WINDOW,
        timeout=30,
    )
    launch = [str(data / "Nen.exe"), str(clip)]
    if sources:
        # Do not launch an ordinary debug build if a later build replaced
        # the fixture. The fixture loads the first local file as a series.
        import mmap
        with (data / "Nen.exe").open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as exe:
            if exe.find(b"NEN_TEST_SERIES") < 0:
                raise SystemExit("Build the player with cargo build --locked --features player-fixture")
        launch.pop()
        profile.update(system_theme=False, light=False, private=False,
                       player={"recovery": True}, qualities=[1080, 720])
        alternate = data / "Other source.mkv"
        shutil.copyfile(clip, alternate)
        os.environ["NEN_TEST_SERIES"] = "1"
        assert not (data / "rqbit.exe").exists()
    if continuity:
        shows = data / "Shows"
        shows.mkdir()
        profile.update(local_enabled=True, folders=[str(shows)], auto_next=True, speed_slider=False)
        episodes = []
        # Keep the same two English subtitle types, changing the track order
        # and adding a different language with the same track name.
        for episode_number, tracks in enumerate([
            [("eng", "Signs"), ("eng", "Dialogue")],
            [("eng", "Dialogue"), ("spa", "Dialogue"), ("eng", "Signs")],
            [("eng", "Signs"), ("eng", "Dialogue")],
        ], 1):
            number = f"{episode_number:02}" if tools_test else str(episode_number)
            movie = shows / f"{title} {number}.mkv"
            args = ["ffmpeg", "-nostdin", "-v", "error", "-i", str(clip)]
            mapping = ["-map", "0:v", "-map_chapters", "0", "-c", "copy"]
            for i, (lang, track) in enumerate(tracks):
                captions = data / f"captions{i}.srt"
                captions.write_text(f"1\n00:00:00,000 --> 00:01:29,900\n{lang} {track}\n")
                if tools_test:
                    captions.write_text(
                        "1\n00:00:15,000 --> 00:00:16,800\nFirst line\n\n"
                        "2\n00:00:26,000 --> 00:00:29,000\nSecond line\n\n"
                        "3\n00:00:31,000 --> 00:00:39,000\nThird line\n")
                args.extend(["-i", str(captions)])
                mapping.extend([
                    "-map", f"{i+1}:s", f"-metadata:s:s:{i}", f"language={lang}",
                    f"-metadata:s:s:{i}", f"title={track}", f"-disposition:s:{i}",
                    "default" if i == 0 else "0",
                ])
            subprocess.run(args + mapping + [str(movie)], check=True,
                           creationflags=subprocess.CREATE_NO_WINDOW, timeout=30)
            episodes.append(movie)
        clip = episodes[0]
        if tools_test:
            for n in range(4, 19):
                movie = shows / f"{title} {n:02}.mkv"
                shutil.copyfile(clip, movie)
                episodes.append(movie)
            profile.update(private=False, local_positions={str(clip): 40.0},
                           solo_queue=[
                               {"key":{"Episode":[21, 14]},"title":"ONE PIECE","format":"TV"},
                               {"key":{"Edit":[269, "cb-0"]},"title":"BLEACH","format":"TV"},
                           ],
                           player={"resume_seconds": 8, "shortcuts": {"pause": 74}})
        launch.pop()
else:
    launch = [str(package / "Nen.exe")]
    anime = {"id": aid, "title": title, "episodes": episode}
    if case == "one":
        anime.update(mal=21, episodes=1180, format="TV")
    profile = {
        "version": 1,
        "volume": 0,
        "entries": {
            str(aid): {
                "anime": anime,
                "status": "CURRENT",
                "episode": episode,
                "updated": 1,
            }
        },
    }
    if case in ("slime", "slime2"):
        # Simulate an imported source pointing at Scarlet Bond. This pack
        # also contains S01E01 of The Slime Diaries, a different series.
        release = "d795b2eb922106ab146e00b5104f3ea47da85529"
        # Use verified metadata IDs so a slow peer lookup cannot redirect
        # this specific saved-index test to a different valid release.
        pack_id = 2150602
        anime.update(episodes=24, format="TV", aliases=["Tensei Shitara Slime Datta Ken"])
        profile["entries"][str(aid)].update(
            sources={"1": [release, pack_id, 0]}, positions={"1": 2647.812},
            durations={"1": 6532.526}, manual=[1], progress=1,
        )
        if case == "slime2":
            # The OAD tag occurs only in the root. File 1 looks like a regular 02.
            special = "2403a425af0f05c78307a16144c9a0a65bbf0bd7"
            profile["entries"][str(aid)].update(
                sources={"1": [release, pack_id, 2], "2": [special, 1807755, 1]},
                positions={"1": 1403.152, "2": 100.976},
                durations={"1": 1423.09, "2": 1396.216},
            )
(data / "library.json").write_text(json.dumps(profile))
(data / "profiles.json").write_text(
    json.dumps({"zoom_steps": -1, "names": {"0": "Test"}, "active": 0})
)
os.environ["NEN_RUST_DATA"] = str(data)
pipes_before = {x for x in os.listdir(r"\\.\pipe\\") if x.startswith("nen-rust-")}
name = "NenLayout" + uuid.uuid4().hex
if clipboard:
    # A separate desktop alone shares the user's clipboard. Create a new
    # window station for both the app and test before clicking Copy.
    private = c.WinDLL("user32", use_last_error=True)
    create = fn(private, "CreateWindowStationW", H, w.LPCWSTR, w.DWORD, w.DWORD, c.c_void_p)
    def station_label(handle):
        label = c.create_unicode_buffer(256)
        if not fn(u, "GetUserObjectInformationW", w.BOOL, H, c.c_int, c.c_void_p, w.DWORD, c.c_void_p)(
            handle, 2, label, c.sizeof(label), None
        ):
            raise OSError("Cannot read the window station name")
        return label.value
    original = station_label(fn(u, "GetProcessWindowStation", H)())
    c.set_last_error(0)
    station = create(None, 0, 0x37F, None)
    if not station or c.get_last_error() == 183:  # ERROR_ALREADY_EXISTS
        raise OSError("Expected a new window station")
    station_name = station_label(station)
    if not station_name.startswith("Service-") or station_name.lower() == original.lower():
        raise OSError("Cannot isolate the clipboard")
    if not fn(u, "SetProcessWindowStation", w.BOOL, H)(station):
        raise OSError("Cannot create a private clipboard")
    if fn(u, "GetProcessWindowStation", H)() != station:
        raise OSError("Clipboard isolation failed")
if capture:
    # Windows Graphics Capture must run on the interactive desktop.
    name = None
else:
    desk = fn(
        u,
        "CreateDesktopW",
        H,
        w.LPCWSTR,
        w.LPCWSTR,
        c.c_void_p,
        w.DWORD,
        w.DWORD,
        c.c_void_p,
    )(name, None, None, 0, 0x1FF, None)
    assert desk and fn(u, "SetThreadDesktop", w.BOOL, H)(desk), (
        "Could not use private desktop"
    )
si = SI()
si.cb = c.sizeof(si)
si.desktop = station_name + "\\" + name if clipboard else name
pi = PI()
exe = launch[0]
assert fn(
    k,
    "CreateProcessW",
    w.BOOL,
    w.LPCWSTR,
    w.LPWSTR,
    c.c_void_p,
    c.c_void_p,
    w.BOOL,
    w.DWORD,
    c.c_void_p,
    w.LPCWSTR,
    c.POINTER(SI),
    c.POINTER(PI),
)(
    exe,
    c.create_unicode_buffer(subprocess.list2cmdline(launch)),
    None,
    None,
    False,
    0,
    None,
    None,
    c.byref(si),
    c.byref(pi),
), k.GetLastError()
try:
    def test_window():
        find = fn(u, "FindWindowExW", H, H, H, w.LPCWSTR, w.LPCWSTR)
        candidate = None
        while candidate := find(None, candidate, None, "Nen"):
            pid = w.DWORD()
            u.GetWindowThreadProcessId(H(candidate), c.byref(pid))
            if pid.value == pi.pid:
                return candidate

    for _ in range(80):
        hwnd = test_window()
        if hwnd:
            break
        time.sleep(0.15)
    assert hwnd, "Window did not start"
    fn(u, "SetWindowPos", w.BOOL, H, H, c.c_int, c.c_int, c.c_int, c.c_int, w.UINT)(
        hwnd,
        None,
        0,
        0,
        int(os.getenv("NEN_CHECK_WIDTH", "1070" if capture else "2576")),
        int(os.getenv("NEN_CHECK_HEIGHT", "700" if capture else "1408")),
        0x14,
    )

    enum_cb = c.WINFUNCTYPE(w.BOOL, H, w.LPARAM)

    def videos():
        found = []

        @enum_cb
        def collect(child, param):
            buf = c.create_unicode_buffer(128)
            u.GetClassNameW(H(child), buf, 128)
            if buf.value.lower() == "mpv":
                found.append(child)
            return True

        fn(u, "EnumChildWindows", w.BOOL, H, enum_cb, w.LPARAM)(hwnd, collect, 0)
        return found

    r = w.RECT()
    u.GetClientRect(H(hwnd), c.byref(r))
    width, height = r.right, r.bottom
    post = fn(u, "PostMessageW", w.BOOL, H, w.UINT, w.WPARAM, w.LPARAM)

    def ui_click(x, y):
        for m in (512, 513, 514):
            post(hwnd, m, 1 if m == 513 else 0, (y << 16) | x)

    time.sleep(2.4)
    # Select the title, then episode 1. No source picker interaction.
    if continuity:
        ui_click(62, 224)  # Local files
        time.sleep(0.7)
        ui_click(320, 176)  # Shows
        time.sleep(0.7)
        ui_click(320, 235)  # First episode
    elif not local and case == "one":
        ui_click(323, 561)
        time.sleep(1.5)
        ui_click(510, 616)
    elif not local:
        # Follow the Continue watching poster with only a title and ID.
        ui_click(320, 310)
    for _ in range(100 if local else 900):
        if videos() and (clipboard or u.IsWindowVisible(H(videos()[0]))):
            break
        time.sleep(0.15)
    else:
        raise RuntimeError("The player did not open automatically.")
    # GetParent also returns owners for popups. Check the capture root explicitly.
    video = videos()[0]
    holder = fn(u, "GetParent", H, H)(video)
    assert fn(u, "GetAncestor", H, H, w.UINT)(video, 2) == hwnd  # GA_ROOT
    assert not u.IsWindowEnabled(H(holder))
    assert u.GetWindowLongW(H(hwnd), -16) & 0x02000000  # WS_CLIPCHILDREN
    print("Video belongs to Nen's main window and routes input to Nen", flush=True)

    # A second test desktop may be running. Only use a pipe owned by
    # this window's mpv process. Do not issue commands on any other pipe.
    def connect():
        expected = w.DWORD()
        server = w.DWORD()
        for _ in range(240):
            windows = videos()
            if windows:
                u.GetWindowThreadProcessId(H(windows[0]), c.byref(expected))
                for name in set(os.listdir(r"\\.\pipe\\")) - pipes_before:
                    if not name.startswith("nen-rust-"):
                        continue
                    try:
                        pipe = open("\\\\.\\pipe\\" + name, "r+b", buffering=0)  # noqa: SIM115
                    except OSError:
                        continue
                    if (
                        k.GetNamedPipeServerProcessId(
                            H(msvcrt.get_osfhandle(pipe.fileno())), c.byref(server)
                        )
                        and server.value == expected.value
                    ):
                        return pipe
                    pipe.close()
            time.sleep(0.1)
        raise RuntimeError("Test IPC not found for this player")

    ipc = stack.enter_context(connect())

    def cmd(*args):
        ipc.write((json.dumps({"command": args, "request_id": 77}) + "\n").encode())
        while True:
            reply = json.loads(ipc.readline())
            if reply.get("request_id") == 77:
                if reply.get("error") == "property unavailable":
                    return None
                assert reply.get("error") == "success", (args[0], reply.get("error"))
                return reply.get("data")

    def check(label, fnc):
        for _ in range(125 if sources else 500):
            if fnc():
                return
            time.sleep(0.08)
        raise RuntimeError(label)

    def image(name):
        cmd(
            "screenshot-to-file",
            str(base / (output_prefix + name + ".png")),
            "window",
        )

    def mouse(msg, x, y):
        pt = w.POINT(x, y)
        target = fn(u, "ChildWindowFromPointEx", H, H, w.POINT, w.UINT)(hwnd, pt, 7)
        assert target == hwnd, "Video child intercepted app input"
        post(target, msg, 1 if msg == 513 else 0, (y << 16) | x)
        time.sleep(0.10)

    def click(x, y):
        for msg in (512, 513, 514):
            mouse(msg, x, y)

    check("Video did not decode", lambda: (cmd("get_property", "time-pos") or 0) > 0.2)
    heading_text = cmd("get_property", "options/title")
    if local:
        assert title in heading_text, heading_text
    else:
        assert heading_text.endswith("Episode " + str(episode)), heading_text
    duration = cmd("get_property", "duration")
    assert shortest < duration < longest, duration
    assert cmd("get_property", "video-params/w") > 0
    source = cmd("get_property", "path")
    if local:
        assert Path(source).samefile(clip)
        assert cmd("get_property", "volume") == 0
    else:
        assert source.startswith("http://nen:") and "/stream/" in source
        assert any((data / "stream-cache").rglob("*.part")), "Expected temporary stream storage"
        assert not (data / "downloads").exists()
    def test_arrows(seconds):
        start = cmd("get_property", "time-pos")
        assert cmd("get_property", "pause")
        for key, scan, target in [(0x27, 0x14D0001, start + seconds), (0x25, 0x14B0001, start)]:
            post(hwnd, 256, key, scan)
            post(hwnd, 257, key, 0xC0000000 | scan)
            check(f"Arrow key {key} did not seek to {target}", lambda:
                  not cmd("get_property", "seeking")
                  and abs((cmd("get_property", "time-pos") or 0) - target) < 0.25)
            assert cmd("get_property", "pause")
        print("PASS right and left arrows, interval", seconds, "seconds", flush=True)

    def verify_slime(source, episode):
        import base64
        import http.client
        import urllib.parse
        stream = urllib.parse.urlsplit(source)
        assert stream.hostname == "127.0.0.1"
        index = episode + 1
        assert stream.path == f"/torrents/{release}/stream/{index}", stream.path
        conn = http.client.HTTPConnection(stream.hostname, stream.port, timeout=5)
        auth = base64.b64encode(f"{stream.username}:{stream.password}".encode()).decode()
        conn.request("GET", f"/torrents/{release}", headers={"Authorization": "Basic " + auth})
        manifest = json.load(conn.getresponse())
        conn.close()
        video = manifest["files"][index]
        assert video["included"] and [i for i, f in enumerate(manifest["files"]) if f["included"]] == [index]
        assert video["components"][0] == "S01" and video["components"][-1].startswith(f"{title} - S01E{episode:02} - ")
        assert cmd("get_property", "time-pos") < 30
        print("PASS verified playing file", video["name"], flush=True)

    if case in ("slime", "slime2"):
        index = episode + 1
        verify_slime(source, episode)

    def check_cleanup():
        if local:
            assert clip.is_file() and not (data / "stream-cache").exists()
        else:
            check("Back left stream data on disk", lambda: not any((data / "stream-cache").iterdir()))
        print("PASS stream storage after Back", flush=True)

    print(
        "Decoded",
        heading_text,
        "seconds",
        duration,
        "decoder",
        cmd("get_property", "hwdec-current"),
        "index",
        clip.name if local else source.split("/stream/")[-1],
        flush=True,
    )
    def bright_pixels(name, crop):
        pixels = subprocess.check_output(
            [
                "ffmpeg",
                "-v",
                "error",
                "-i",
                str(base / (output_prefix + name + ".png")),
                "-vf",
                f"crop={crop},format=gray",
                "-f",
                "rawvideo",
                "-",
            ],
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        return sum(p > 200 for p in pixels)

    def property_value(key):
        return cmd("get_property", key)

    def size():
        u.GetClientRect(H(hwnd), c.byref(r))
        return r.right, r.bottom

    def windowed():
        return bool(fn(u, "GetWindowLongW", w.LONG, H, c.c_int)(hwnd, -16) & 0x00C00000)

    if tools_test:
        def press(vk):
            post(hwnd, 256, vk, 1)
            post(hwnd, 257, vk, 0xC0000001)
            time.sleep(.2)
        press(74)
        check("J did not pause", lambda: property_value("pause"))
        resumed = property_value("time-pos")
        assert 31.9 <= resumed < 38, resumed
        press(32)
        assert property_value("pause")
        print("PASS rewind from 40 seconds by 8 and custom pause binding", resumed, flush=True)
        def saved_profile():
            return json.loads((data / "library.json").read_text(encoding="utf8"))

        click(width - 259, height - 40)
        click(width - 248, height - 156)
        check("Speed control failed", lambda: property_value("speed") == 1.5)
        press(27)
        post(hwnd, 256, 71, 1)
        check("Held key did not boost", lambda: property_value("speed") == 2)
        time.sleep(.7)
        image("temporary-speed")
        assert saved_profile()["player"]["global"]["speed"] == 1.5
        post(hwnd, 257, 71, 0xC0000001)
        check("Key release did not restore speed", lambda: property_value("speed") == 1.5)
        post(hwnd, 256, 71, 1)
        check("Second boost failed", lambda: property_value("speed") == 2)
        post(hwnd, 28, 0, 0)  # WM_ACTIVATEAPP, no longer active.
        check("Boost survived deactivation", lambda: property_value("speed") == 1.5)
        post(hwnd, 257, 71, 0xC0000001)
        post(hwnd, 28, 1, 0)
        print("PASS temporary speed, saved speed, release and loss of focus", flush=True)
        # When mpv starts partway through an MKV it has only decoded the
        # current cue. Play through two cues before asking for the prior one.
        cmd("seek", 25.5, "absolute+exact")
        check("Could not reach dialogue", lambda: property_value("time-pos") < 26)
        press(74)
        check("Previous line missing", lambda: property_value("sub-text") == "Second line")
        check("Current line missing", lambda: property_value("sub-text") == "Third line")
        press(74)
        check("Pause before replay failed", lambda: property_value("pause"))
        press(83)
        image("subtitle-replay")
        press(82)
        check("Replay did not find the previous cue", lambda: 25.9 < property_value("time-pos") < 26.2)
        assert property_value("speed") == 1.5 and property_value("pause")
        press(66)
        check("Bookmark not saved", lambda: bool(saved_profile().get("moments")))
        moment = saved_profile()["moments"][0]
        assert Path(moment["video"]["key"]["Local"][0]).samefile(clip)
        assert 25900 < moment["millis"] < 26200
        press(66)
        time.sleep(.6)
        assert len(saved_profile()["moments"]) == 1
        print("PASS previous line and duplicate bookmark protection", flush=True)
        mouse(512, width-110, height-40)
        click(width-109, height-40)
        image("more-tools")
        press(27)
        press(84)
        image("timer")
        click(width-270, height-278)
        press(84)
        image("timer-set")
        click(width-258, height-145)
        press(84)
        image("timer-cleared")
        press(27)
        for display in ("time-left", "finish-time", "duration"):
            click(width - 54, height - 81)
            image(display)
        assert property_value("pause") and 25.9 < property_value("time-pos") < 26.2
        print("PASS sleep menu and duration clicks leave playback in place", flush=True)
        press(69)
        time.sleep(.7)
        image("episode-selector")
        press(9)
        time.sleep(.4)
        image("queue")
        click(width-38-55, 76+49+24)
        check("Queue did not move down", lambda: saved_profile()["solo_queue"][0]["title"] == "BLEACH")
        click(width-38-86, 76+49+51+24)
        check("Queue did not move up", lambda: saved_profile()["solo_queue"][0]["title"] == "ONE PIECE")
        click(width-38-24, 76+49+24)
        check("Queue did not remove the first video", lambda: len(saved_profile()["solo_queue"]) == 1)
        click(width-38-24, 76+49+24)
        check("Queue did not remove the last video", lambda: not saved_profile().get("solo_queue"))
        image("queue-empty")
        assert property_value("pause") and 25.9 < property_value("time-pos") < 26.2
        print("PASS solo queue switching, reordering and removal", flush=True)
        press(27)
        assert videos() and property_value("pause")
        click(width-162, 46)
        time.sleep(.65)
        point = w.POINT(width-250, 200)
        assert fn(u, "ClientToScreen", w.BOOL, H, c.POINTER(w.POINT))(hwnd, c.byref(point))
        post(hwnd, 0x20A, (-120 & 0xffff) << 16, (point.y << 16) | (point.x & 0xffff))
        time.sleep(.5)
        image("episode-scrolled")
        ipc.close()
        click(width-250, 76+49+2*36+17)
        check("Selection after scrolling failed", lambda: videos() and video not in videos())
        video = videos()[0]
        ipc = stack.enter_context(connect())
        check("Selection after scrolling did not load", lambda: (property_value("time-pos") or 0) > 0.2)
        assert Path(property_value("path")).samefile(episodes[5]), property_value("path")
        press(69)
        time.sleep(.45)
        press(0x32)
        ipc.close()
        press(13)
        check("Keyboard jump did not open episode 2", lambda: videos() and video not in videos())
        ipc = stack.enter_context(connect())
        check("Episode 2 did not decode", lambda: (property_value("time-pos") or 0) > 0.2)
        assert Path(property_value("path")).samefile(episodes[1])
        print("PASS Episodes, Escape, mouse wheel, mouse selection and keyboard jump",flush=True)
        ipc.close()
        click(45,45)
        check("Back did not exit",lambda: not videos())
        raise SystemExit(0)

    if sources:
        assert heading_text.endswith("Episode 1"), heading_text
        dpi = fn(u, "GetDpiForWindow", w.UINT, H)(hwnd) / 96

        def wait_image(name):
            frame = data / (name + ".png")
            check(f"Missing {frame.name}", lambda: frame.exists() and b"IEND" in frame.read_bytes()[-8:])
            return frame

        def picker_image(name):
            # mpv cannot capture the parent window. The test build records the
            # finished egui frame directly on this private desktop.
            w0, h0 = size()
            frame = wait_image(name)
            output = base / ("source-" + name + ".png")
            shutil.copyfile(frame, output)
            pixels = subprocess.check_output(
                ["ffmpeg", "-nostdin", "-v", "error", "-i", str(output),
                 "-f", "rawvideo", "-pix_fmt", "bgr0", "-"],
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            assert len(pixels) == w0 * h0 * 4, (len(pixels), w0, h0)
            # The uncovered side should show the dimmed blue test frame.
            sample = (h0 // 2 * w0 + w0 // 10) * 4
            blue, green, red = pixels[sample:sample + 3]
            assert 26 < blue < 126 and blue > green > red, (blue, green, red)
            # The dark panel has a solid inset at the center of each edge.
            # Locate the bottom so clicks work at different display scales.
            def panel(y):
                offset = (y * w0 + w0 // 2) * 4
                return pixels[offset:offset + 3] == b"\x3f\x2d\x30"
            bottom = next((y for y in reversed(range(h0)) if panel(y)), None)
            assert bottom, f"Source panel missing from {output.name}"
            return bottom - h0 // 2

        def open_picker():
            (data / "picker.png").unlink(missing_ok=True)
            (data / "failed.png").unlink(missing_ok=True)
            w0, h0 = size()
            click(w0 - (309 if w0 >= 950 else 254), h0 - 40)
            check("Picker did not cover the video", lambda: not u.IsWindowVisible(H(video)))
            assert video in videos(), "Opening Change source closed the original player"
            check("Video kept playing behind picker", lambda: property_value("pause"))
            pos = property_value("time-pos")
            wait_image("picker")
            assert abs(property_value("time-pos") - pos) < .12
            return pos

        def returned(paused, pos):
            check("Did not return to the same player", lambda: u.IsWindowVisible(H(video)))
            assert video in videos() and Path(property_value("path")).samefile(clip)
            check("Pause state changed", lambda: property_value("pause") == paused)
            delta = property_value("time-pos") - pos
            assert abs(delta) < (.15 if paused else 1), delta
            if not paused:
                check("Did not resume", lambda: property_value("time-pos") > pos + .35)

        click(49, height - 40)
        check("Pause failed", lambda: property_value("pause"))
        # The room can add a queued episode after the last video opened.
        # Verify that the Next button moves Mute one button to the right.
        cmd("script-message", "nen-permissions", "true", "true", "true")
        time.sleep(.35)
        before = property_value("volume")
        click(149, height - 41)
        check("Queue approval did not add Next", lambda: property_value("volume") != before)
        cmd("script-message", "nen-permissions", "true", "true", "false")
        time.sleep(.35)
        click(99, height - 41)
        check("Empty queue left Next visible", lambda: property_value("volume") == before)
        print("PASS queue updates added and removed Next without restarting the player", flush=True)
        click(round(92 + (width - 194) * .4), height - 81)
        check("Seek failed", lambda: 35 < property_value("time-pos") < 37)
        pos = open_picker()
        bottom = picker_image("picker")
        # The fixture has three one-line releases, with no extra search results.
        def choose(index):
            w0, h0 = size()
            y = h0 // 2 + bottom - round((55 + 63 * (2 - index)) * dpi)
            ui_click(w0 // 2, y)

        post(hwnd, 256, 27, 0x10001)
        post(hwnd, 257, 27, 0xC0010001)
        returned(True, pos)
        assert windowed()
        print("PASS Escape restored the paused source and playhead", flush=True)

        pos = open_picker()
        ui_click(width // 2 + round(283 * dpi), height // 2 - bottom + round(38 * dpi))
        returned(True, pos)
        print("PASS X returned to the paused source", flush=True)

        pos = open_picker()
        choose(0)
        returned(True, pos)
        print("PASS selecting the current release returned to its existing player", flush=True)

        click(width - 59, height - 40)
        check("Fullscreen failed", lambda: not windowed())
        time.sleep(.6)
        fw, fh = size()
        click(49, fh - 40)
        check("Resume failed", lambda: not property_value("pause"))
        pos = open_picker()
        ui_click(40, fh // 2)
        returned(False, pos)
        assert not windowed()
        print("PASS click away restored the playing source in fullscreen", flush=True)

        click(49, fh - 40)
        check("Pause failed", lambda: property_value("pause"))
        pos = open_picker()
        choose(1)
        error_bottom = picker_image("failed")
        assert error_bottom < bottom - 20 * dpi, "Missing error panel"
        assert video in videos() and not u.IsWindowVisible(H(video))
        ui_click(fw // 2 - round(80 * dpi), fh // 2 + error_bottom - round(42 * dpi))
        returned(True, pos)
        assert not windowed()
        print("PASS Return to video restored the paused source after a failed selection", flush=True)

        pos = open_picker()
        choose(1)
        error_bottom = picker_image("failed")
        (data / "picker.png").unlink()
        # Choose another source should return to the releases for this episode.
        ui_click(fw // 2 - round(225 * dpi), fh // 2 + error_bottom - round(42 * dpi))
        wait_image("picker")
        assert video in videos() and not u.IsWindowVisible(H(video))
        assert abs(property_value("time-pos") - pos) < .12
        print("PASS retry returned to the picker and kept the paused source", flush=True)

        def switch_to(index, path, pos, paused):
            global ipc, video
            ipc.close()
            choose(index)
            def replaced():
                windows = videos()
                return (video not in windows and len(windows) == 1
                        and u.IsWindowVisible(H(windows[0])))
            check("New source did not open", replaced)
            video = videos()[0]
            ipc = stack.enter_context(connect())
            check("New source did not decode", lambda: (property_value("video-params/w") or 0) > 0)
            assert Path(property_value("path")).samefile(path)
            check("New source lost pause state", lambda: property_value("pause") == paused)
            start = property_value("time-pos")
            assert abs(start - pos) < 1, (start, pos)
            if not paused:
                check("New source did not advance", lambda: property_value("time-pos") > start + .35)
            assert not windowed()

        switch_to(2, alternate, pos, True)
        print("PASS changed the file in fullscreen and kept the paused playhead", flush=True)
        click(49, fh - 40)
        check("Resume failed", lambda: not property_value("pause"))
        check("Alternate did not play", lambda: property_value("time-pos") > pos + 1.5)
        pos = open_picker()
        switch_to(0, clip, pos, False)
        print("PASS changed back in fullscreen and playback continued at the new position", flush=True)

        # Simulate a decoder exit without EOF. The other 1080p release
        # is unavailable. Only the 720p alternate can decode.
        pos = property_value("time-pos")
        time.sleep(.35)
        ipc.write(b'{"command":["quit"]}\n')
        ipc.close()
        check("No replacement after decoder exit",
              lambda: len(videos()) == 1 and video not in videos())
        video = videos()[0]
        ipc = stack.enter_context(connect())
        check("Alternate did not decode after recovery", lambda: (property_value("time-pos") or 0) > pos-.6)
        assert Path(property_value("path")).samefile(alternate)
        assert abs(property_value("time-pos") - pos) < 3 and not windowed()
        check("Alternate stayed paused after recovery", lambda: property_value("time-pos") > pos+1.2)
        print("PASS automatic source recovery skipped unavailable release and resumed in fullscreen", flush=True)

        (data / "picker.png").unlink(missing_ok=True)
        click(fw-109, fh-40)
        click(fw-150, fh-120-254+27)
        image("wrong-episode")
        click(fw-128, fh-120-28)
        wait_image("picker")
        def saved_report():
            saved = json.loads((data / "library.json").read_text(encoding="utf8"))
            return saved["player"].get("reported", {}).get("0", {}).get("1") == ["c" * 40]
        check("Wrong episode report did not persist", saved_report)
        bottom = picker_image("picker")
        # There are now only two rows. Choose the first one.
        switch_to(1, clip, 0., False)
        print("PASS wrong episode excluded only that release and restarted replacement at zero", flush=True)
        ipc.close()
        click(45, 45)
        check("Back did not exit the player", lambda: not videos() and windowed())
        assert clip.is_file() and alternate.is_file()
        raise SystemExit(0)

    if capture:
        def check_capture(mode):
            assert test_window() == hwnd
            # Capture the main HWND, never the monitor or mpv's private frame.
            graph = (f"gfxcapture=hwnd={hwnd}:capture_cursor=0:max_framerate=60,"
                     "hwdownload,format=bgra,crop=160:90,scale=2:2,format=gray")
            with subprocess.Popen([
                os.environ.get("NEN_CAPTURE_FFMPEG", "ffmpeg"), "-nostdin", "-v", "error",
                "-filter_complex", graph, "-an", "-t", "3.5", "-fps_mode", "passthrough",
                "-f", "rawvideo", "pipe:1",
            ], stdout=subprocess.PIPE, creationflags=subprocess.CREATE_NO_WINDOW) as recorder:
                try:
                    # Stress parent repaints while playing and while paused.
                    for i in range(200):
                        if recorder.poll() is not None:
                            break
                        if i in (65, 100):
                            cmd("cycle", "pause")
                        u.InvalidateRect(H(hwnd), None, False)
                        post(hwnd, 512, 0, ((200 + i) << 16) | 200)
                        time.sleep(.02)
                    frames = recorder.communicate(timeout=6)[0][::4]
                finally:
                    if recorder.poll() is None:
                        recorder.kill()
            assert recorder.returncode == 0, "Use an ffmpeg build with gfxcapture"
            assert len(frames) >= 12 and min(frames) > 35, f"{mode} missing or black frames"
            assert max(frames) - min(frames) > 45, f"{mode} frozen picture"
            print(f"PASS {mode} capture, {len(frames)} frames, both colours and no black frames", flush=True)

        check_capture("Windowed")
        click(width - 59, height - 40)
        check("Fullscreen control failed", lambda: not windowed())
        time.sleep(.6)
        check_capture("Fullscreen")
        ipc.close()
        raise SystemExit(0)

    def type_number(value, finish=0x0D):
        # Use the app's keyboard path, including decimal and minus keys.
        keys = [{".": 0xBE, ",": 0xBC, "-": 0xBD}.get(c, ord(c)) for c in value]
        if finish:
            keys.append(finish)
        for vk in keys:
            post(hwnd, 256, vk, 1)
            post(hwnd, 257, vk, 0xC0000001)
            time.sleep(.04)
        time.sleep(.12)

    def subtitle_menu(index, adjust=False):
        w0, h0 = size()
        click(w0 - 159, h0 - 40)
        tracks = [t for t in property_value("track-list") if t["type"] == "sub"]
        n = len(tracks) + 1
        limit = min(h0 - 128, max(236, h0 * .65))
        count = min(n, max(1, int((limit - 72) / 42)))
        pages = n > count
        if pages:
            count = max(1, count - 1)
        top = round(h0 - 120 - min(limit, max(236, 72 + count * 42 + (36 if pages else 0))))
        if adjust:
            if continuity:
                for dy, text, prop, expected in [
                    (60, "-0.5", "sub-delay", -.5),
                    (130, "135", "sub-scale", 1.35),
                    (200, "12", "sub-pos", 88),
                ]:
                    click(w0 - 404, top + dy)
                    type_number(text)
                    check("Manual entry failed for " + prop,
                          lambda: abs(property_value(prop) - expected) < .001)
                image("subtitle-values")
            for dy in (60, 130, 200):
                click(w0 - 344, top + dy)
            check("Subtitle adjustments failed", adjusted)
        click(w0 - 160, top + 78 + index * 42)
        check("Subtitle track selection failed", lambda: selected(index))
        click(w0 - 159, h0 - 40)

    def adjusted():
        if continuity:
            return (abs(property_value("sub-scale") - 1.40) < .001
                    and abs(property_value("sub-delay") + .4) < .001
                    and property_value("sub-pos") == 87)
        return (abs(property_value("sub-scale") - 1.05) < .001
                and abs(property_value("sub-delay") - .1) < .001
                and property_value("sub-pos") == 94)

    def selected(index):
        sid = property_value("sid")
        return sid == index if index else sid in (False, None, "no")

    def set_preferences(index):
        assert windowed()
        click(width - 259, height - 40)
        click(width - 248, height - 156)
        check("Speed control failed", lambda: property_value("speed") == 1.5)
        if continuity:
            # The setting removes the slider row. Presets and typing still work.
            click(width - 99, height - 204)
            type_number("5,25")
            check("Hidden slider speed field failed", lambda: property_value("speed") == 5.25)
            image("speed-no-slider")
        click(width - 259, height - 40)
        subtitle_menu(index, adjust=True)
        click(width - 59, height - 41)
        check("Fullscreen control failed", lambda: not windowed())
        time.sleep(.6)
        print("PASS changed speed, subtitle selection, delay, size, position and fullscreen", size(), flush=True)
        return size()

    def switch_episode(activate, target, sid):
        global ipc
        previous = videos()[0]
        ipc.close()
        activate()

        def ready():
            assert not windowed() and size() == full_size, "Fullscreen lost during transition"
            current = videos()
            return current and previous not in current and u.IsWindowVisible(H(current[0]))

        check("Next episode did not open", ready)
        ipc = stack.enter_context(connect())
        check("Next episode did not decode", lambda: (property_value("time-pos") or 0) > 0.2)
        assert ready()
        assert property_value("video-params/w") > 0
        assert property_value("speed") == (5.25 if continuity else 1.5)
        assert adjusted(), "Subtitle adjustments changed"
        assert selected(sid), ("Subtitle selection changed", property_value("sid"), sid)
        if local:
            assert Path(property_value("path")).samefile(episodes[target - 1])
        else:
            assert property_value("options/title").endswith("Episode " + str(target))
        print("PASS fullscreen, speed, subtitle settings and track", sid, "on episode", target, flush=True)

    if continuity:
        click(49, height - 40)
        check("Pause failed", lambda: property_value("pause"))
        full_size = set_preferences(2)
        fw, fh = full_size
        def check_prompt(name, visible):
            mouse(512, fw // 2, fh // 2)
            time.sleep(.35)
            image(name)
            # No prompt to the left or stacked above the only right-hand slot.
            assert bright_pixels(name, f"180:46:24:{fh-207}") == 0
            assert bright_pixels(name, f"180:46:{fw-194}:{fh-263}") == 0
            count = bright_pixels(name, f"180:46:{fw-194}:{fh-207}")
            assert count > 60 if visible else count == 0, (name, count)

        # Next must not flash before the credits or replace a dismissed Skip.
        click(round(92 + (fw - 194) * .85), fh - 81)
        check("Seek before outro failed", lambda: 75 < property_value("time-pos") < 78)
        check_prompt("before-outro", False)
        click(round(92 + (fw - 194) * .88), fh - 81)
        check("Seek to outro failed", lambda: 78 < property_value("time-pos") < 81)
        check_prompt("outro-only", True)
        click(fw - 54, fh - 184)
        check_prompt("outro-dismissed", False)
        # Trigger auto-next at EOF without using IPC playback commands.
        click(round(92 + (fw - 194) * .97), fh - 81)
        check("Seek to end failed", lambda: property_value("time-pos") > 85)
        check_prompt("credits-ended", True)
        click(fw - 55, fh - 184)
        check_prompt("next-dismissed", False)
        assert property_value("pause") and property_value("time-pos") > 85
        post(hwnd, 256, 84, 1)
        post(hwnd, 257, 84, 0xC0000001)
        time.sleep(.35)
        click(fw - 258, fh - 145)
        check_prompt("next-restored", True)
        switch_episode(lambda: click(49, fh - 40), 2, 1)
        click(49, fh - 40)
        check("Pause on second episode failed", lambda: property_value("pause"))
        subtitle_menu(0)
        # The same button position first skips the ending, then offers Next.
        click(round(92 + (fw - 194) * .88), fh - 81)
        check("Seek to outro failed", lambda: 78 < property_value("time-pos") < 81)
        check_prompt("before-skip", True)
        click(fw - 122, fh - 184)
        check("Skip outro did not reach the end of the credits",
              lambda: abs(property_value("time-pos") - 82) < .2)
        check_prompt("after-outro", True)
        switch_episode(lambda: click(fw - 122, fh - 184), 3, 0)
        # The last episode has no successor.
        click(49, fh - 40)
        check("Pause on third episode failed", lambda: property_value("pause"))
        click(round(92 + (fw - 194) * .97), fh - 81)
        check("Seek on final episode failed", lambda: property_value("time-pos") > 85)
        check_prompt("last-episode", False)
        print("PASS one right-hand prompt at a time, Next only after the outro", flush=True)
        ipc.close()
        click(45, 45)
        check("Back did not close video", lambda: not videos())
        check("Back did not restore the window", lambda: windowed() and size() == (width, height))
        check_cleanup()
        print("PASS auto-next, explicit Next and window restore after Back", flush=True)
        raise SystemExit(0)

    if clipboard:
        if fn(u, "GetProcessWindowStation", H)() != station:
            raise RuntimeError("Expected the isolated clipboard")
        # Windows can reuse this noninteractive station for the logon session.
        before = u.GetClipboardSequenceNumber()
        for child in [holder, videos()[0]]:
            assert u.SetWindowPos(child, None, 0, 0, width, height, 0x14)
        check("Video output size", lambda: property_value("osd-width") == width)
        def pointer(phase, x, y):
            cmd("script-message", "nen-pointer", phase, str(x / width), str(y / height))
            time.sleep(.1)

        pointer("context", 350, 225)
        pointer("move", 415, 279)
        image("context-copy")
        pointer("down", 415, 279)
        pointer("up", 415, 279)
        def copied():
            # Windows does not schedule paint events for the hidden owner on
            # a noninteractive station. Pump the same event as an active window.
            post(hwnd, 15, 0, 0)  # WM_PAINT
            return u.GetClipboardSequenceNumber() != before and u.IsClipboardFormatAvailable(17)
        check("Copy screenshot did not set an image", copied)
        check("Clipboard is busy", lambda: u.OpenClipboard(None))
        try:
            frame = fn(u, "GetClipboardData", H, w.UINT)(17)  # CF_DIBV5
            pixels = fn(k, "GlobalLock", c.c_void_p, H)(frame)
            assert pixels
            try:
                header = (c.c_int32 * 3).from_address(pixels)
                assert header[1] == 640 and abs(header[2]) == 360, tuple(header)
            finally:
                fn(k, "GlobalUnlock", w.BOOL, H)(frame)
        finally:
            u.CloseClipboard()
        print("PASS Copy Screenshot produced a video-sized image on a private clipboard", flush=True)
        before = u.GetClipboardSequenceNumber()
        pointer("down", width - 109, height - 40)
        pointer("up", width - 109, height - 40)
        pointer("move", width - 144, height - 147)
        image("more-copy")
        pointer("down", width - 144, height - 147)
        pointer("up", width - 144, height - 147)
        check("More > Copy screenshot failed", copied)
        check("Clipboard is busy", lambda: u.OpenClipboard(None))
        try:
            u.EmptyClipboard()  # Release the test frame on the isolated station.
        finally:
            u.CloseClipboard()
        print("PASS More > Copy screenshot")
        raise SystemExit(0)

    if case != "one":
        if case == "slime2":
            post(hwnd, 256, 32, 1)
            post(hwnd, 257, 32, 0xC0000001)
            check("Space before the first click failed", lambda: cmd("get_property", "pause"))
            test_arrows(5)
            # Follow Next with no saved source for episode 3. Confirm the
            # player reopened the same pack with only S01E03 selected.
            full_size = set_preferences(0)
            switch_episode(lambda: click(99, full_size[1] - 41), 3, 0)
            assert shortest < cmd("get_property", "duration") < longest
            verify_slime(cmd("get_property", "path"), 3)
        else:
            mouse(512, 310, 317)
            time.sleep(0.3)
            click(49, height - 40)
            check("Toolbar pause failed", lambda: cmd("get_property", "pause"))
        ipc.close()
        click(45, 45)
        check("Back did not close video", lambda: not videos())
        check_cleanup()
        if case in ("slime", "slime2"):
            def repaired():
                row = json.loads((data / "library.json").read_text())["entries"][str(aid)]
                n = str(episode)
                return (row["sources"][n] == [release, pack_id, index]
                        and 0 < row["positions"].get(n, 0) < 30
                        and row["durations"].get(n) == duration and row["manual"] == [1]
                        and (episode == 1 or row["positions"]["1"] == 1403.152))
            check("Incorrect saved source or progress after playback", repaired)
            print("PASS saved source repaired, stale time removed, manual mark kept", flush=True)
        print("PASS", title, episode, flush=True)
        raise SystemExit(0)

    mouse(516, 350, 225)
    mouse(517, 350, 225)
    time.sleep(0.3)
    image("context")
    click(800, 220)
    assert not cmd("get_property", "pause"), "Context menu did not capture dismissal"
    mouse(512, width // 2, height // 2)
    time.sleep(4.2)
    image("hidden")
    mouse(512, 310, 317)
    time.sleep(0.48)
    image("revealed")
    hidden = bright_pixels("hidden", "84:18:80:26")
    revealed = bright_pixels("revealed", "84:18:80:26")
    print("Title pixels before and after mouse movement", hidden, revealed, flush=True)
    assert revealed > 70 and revealed > hidden + 50, "Controls did not hide and wake"
    if local:
        # The solid background stays below the brightness threshold. Check
        # each control independently so the header alone cannot pass the test.
        for part, crop in [
            ("play button", f"52:44:26:{height - 61}"),
            ("time display", f"50:26:24:{height - 95}"),
            ("playback tools", f"210:34:{width - 228}:{height - 58}"),
            ("mini player icon", f"12:12:{width - 119}:44"),
        ]:
            assert bright_pixels("hidden", crop) == 0, part + " stayed visible"
            assert bright_pixels("revealed", crop) > 12, part + " did not return"
        print("PASS idle and mouse movement for each toolbar area", flush=True)

    click(49, height - 40)
    check("Toolbar pause failed", lambda: cmd("get_property", "pause"))
    t = cmd("get_property", "time-pos")
    time.sleep(0.9)
    assert abs(cmd("get_property", "time-pos") - t) < 0.15, (
        "Video clock advanced while paused"
    )
    print("Paused at", round(t, 2), "of", cmd("get_property", "duration"), flush=True)
    click(width // 2, height // 2)
    check("Surface resume failed", lambda: not cmd("get_property", "pause"))
    post(hwnd, 256, 32, 1)
    post(hwnd, 257, 32, 0xC0000001)
    check("Space did not pause", lambda: cmd("get_property", "pause"))
    if local:
        test_arrows(8)
    duration = cmd("get_property", "duration")
    t = cmd("get_property", "time-pos")
    x1, x2 = 92, width - 102
    mouse(512, round(x1 + (x2 - x1) * 0.05), height - 81)
    time.sleep(0.75 if local else 2.6)
    image("preview")
    if local:
        # The first preview bucket is white. The paused frame is blue.
        px = max(106, round(x1 + (x2 - x1) * 0.05))
        crop = f"184:100:{px - 92}:{height - 233}"
        assert bright_pixels("preview", crop) > 18000, "Missing or stale thumbnail"
    mouse(512, width - 209, height - 41)
    time.sleep(.45)
    image("audio-hover")
    if local:
        # Skip intro reappears in the center. Check the top strip above it.
        strip = f"184:16:{px - 92}:{height - 233}"
        assert bright_pixels("audio-hover", strip) == 0, "Thumbnail stayed visible"
        assert bright_pixels("audio-hover", f"92:24:{width - 255}:{height - 128}") > 60
        print("PASS decoded preview, thumbnail dismissal and audio tooltip", flush=True)
        assert cmd("get_property","pause"), "Hover changed the video state"
        assert abs(cmd("get_property","time-pos") - t) < 1, "Hover moved the playhead"
    if local:
        # The first click outside a panel closes it, even over another control.
        for offset, point in [
            (259, (49, height - 40)),              # Speed over Play
            (209, (width // 2, height - 81)),     # Audio over the scrubber
            (159, (width - 59, height - 40)),     # Subtitles over Fullscreen
            (109, (width // 2, height // 2)),     # More over the video
        ]:
            click(width - offset, height - 40)
            click(*point)
            assert cmd("get_property", "pause"), "Dismissal resumed the video"
            assert abs(cmd("get_property", "time-pos") - t) < 1, "Dismissal moved the playhead"
            assert windowed(), "Dismissal changed fullscreen"
        print("PASS player popups consume outside clicks", flush=True)
    click(width - 109, height - 40)
    time.sleep(2)
    image("more")
    click(width - 259, height - 40)
    image("speed")
    if local:
        click(width - 62, height - 199)
        check("Speed slider did not reach 4x", lambda: property_value("speed") == 4)
        click(width - 99, height - 244)
        mouse(515, width - 99, height - 244)  # Double click in the speed field.
        type_number("6.75")
        check("Manual speed failed", lambda: property_value("speed") == 6.75)
        assert windowed(), "Editing the speed toggled fullscreen"
        image("speed-custom")
        click(width - 99, height - 244)
        type_number("101")
        assert property_value("speed") == 6.75, "Invalid speed was applied"
        type_number("2", finish=0x1B)
        assert property_value("speed") == 6.75, "Escape applied the draft"
        click(width - 99, height - 244)
        type_number("100")
        check("Speed limit not accepted", lambda: property_value("speed") == 100)
        click(width - 99, height - 244)
        type_number("0.25", finish=None)
        click(width - 347, height - 244)  # Commit by clicking the heading.
        check("Click away did not commit speed", lambda: property_value("speed") == .25)
        assert property_value("pause"), "Editing the speed resumed the video"
        print("PASS slider, direct speed entry above 4x, range validation and Escape", flush=True)
    click(width - 38 - 420 + 18 + round(384 * 3.5 / 7), height - 156)
    check("Speed control failed", lambda: cmd("get_property", "speed") == 1.5)
    click(width - 38 - 420 + 18 + round(384 * 1.5 / 7), height - 156)
    check("Speed reset failed", lambda: cmd("get_property", "speed") == 1)
    click(width - 259, height - 40)
    click(width - 159, height - 40)
    image("subtitles")
    click(width - 159, height - 40)
    if local:
        for label, start, end in [("intro", 6, 18), ("recap", 22, 28), ("outro", 75, 82)]:
            click(round(x1 + (x2 - x1) * start / duration), height - 81)
            check(
                f"Could not seek to {label}",
                lambda: abs((cmd("get_property", "time-pos") or 0) - start) < 0.3,
            )
            x = width - 122 if label == "outro" else 88
            mouse(512, x, height - 184)
            time.sleep(0.25)
            image("skip-" + label)
            click(x, height - 184)
            check(
                f"Skip {label} did not reach the next chapter",
                lambda: abs((cmd("get_property", "time-pos") or 0) - end) < 0.2,
            )
            assert cmd("get_property", "pause"), f"Skip {label} resumed playback"
            print("PASS skip", label, end, flush=True)
        click(width - 109, height - 40)
        image("more-after-skip")
        click(width - 145, height - 223)
        check("Undo skip failed", lambda: abs(property_value("time-pos") - 75) < .3)
        print("PASS More > Undo skip", flush=True)

    for msg, frac in [(512, 0.16), (513, 0.16), (512, 0.42), (514, 0.65)]:
        mouse(msg, round(x1 + (x2 - x1) * frac), height - 81)
    check(
        "Scrubber did not seek",
        lambda: abs((cmd("get_property", "percent-pos") or 0) - 65) < 3.5,
    )
    print("Scrubbed to", cmd("get_property", "time-pos"), "of", duration, flush=True)
    image("scrubbed")
    assert cmd("get_property", "pause")
    click(49, height - 40)
    check(
        "Did not resume after seek",
        lambda: (cmd("get_property", "time-pos") or 0) > duration * 0.65 + 0.6,
    )

    # The window can shrink on button down. Windows sends the release to
    # the capture owner even when the pointer is outside its new bounds.
    mouse(512, width - 113, 45)
    mouse(513, width - 113, 45)
    post(hwnd, 514, 0, (45 << 16) | (width - 113))
    check("Mini player did not shrink", lambda: size()[0] < 950)
    time.sleep(0.6)
    mw, mh = size()
    click(31, mh - 31)
    check("Mini pause failed", lambda: cmd("get_property", "pause"))
    image("mini")
    if local:
        click(mw - 207, mh - 31)
        image("mini-speed")
        assert bright_pixels("mini-speed", "80:40:10:12") == 0, "Header behind mini menu"
        assert bright_pixels("mini-speed", f"136:26:{mw - 422}:{mh - 228}") > 35
        click(mw - 207, mh - 31)
    click(mw - 75, 32)
    check("Mini player did not restore", lambda: size() == (width, height))
    time.sleep(0.5)
    print("Mini player paused and restored", mw, mh, flush=True)
    ipc.close()
    click(45, 45)
    for _ in range(80):
        if not videos():
            break
        time.sleep(0.1)
    assert not videos(), "Back did not close the player"
    check_cleanup()
    print(
        "PASS input hit-test, pause button, click resume, Space, scrub to 65% while paused, Back",
        flush=True,
    )
finally:
    if "hwnd" in globals() and hwnd:
        fn(u, "PostMessageW", w.BOOL, H, w.UINT, w.WPARAM, w.LPARAM)(hwnd, 16, 0, 0)
    if fn(k, "WaitForSingleObject", w.DWORD, H, w.DWORD)(pi.process, 3000) != 0:
        fn(k, "TerminateProcess", w.BOOL, H, w.UINT)(pi.process, 1)
    fn(k, "WaitForSingleObject", w.DWORD, H, w.DWORD)(pi.process, 3000)
    stack.close()
    # mpv can still be exiting when Windows releases its parent.
    for attempt in range(30):
        try:
            tmp.cleanup()
            break
        except PermissionError:
            if attempt == 29:
                raise
            time.sleep(0.1)
