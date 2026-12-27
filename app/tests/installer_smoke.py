"""Check an NSIS payload, library migration and window state without running setup."""
import ctypes as c
from _winapi import CreateJunction
from ctypes import wintypes as w
from pathlib import Path
import filecmp
import json
import os
import re
import subprocess
import tempfile
import time
import uuid
from update_smoke import SETUP, details, legacy_handoff

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
MODULES = ROOT / "packaging/node_modules"
STAGED = TARGET / "installer-project/payload"

def api(dll, name, result, *args):
    f = getattr(dll, name)
    f.argtypes, f.restype = args, result
    return f

class Startup(c.Structure):
    _fields_ = [
        ("cb", w.DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR),
        ("title", w.LPWSTR), ("values", w.DWORD * 8), ("show", w.WORD),
        ("cb2", w.WORD), ("reserved2", c.c_void_p), ("stdin", w.HANDLE),
        ("stdout", w.HANDLE), ("stderr", w.HANDLE),
    ]

class Process(c.Structure):
    _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]

user = c.windll.user32
kernel = c.windll.kernel32
name = "NenInstallerTest" + uuid.uuid4().hex
desktop = api(user, "CreateDesktopW", w.HANDLE, w.LPCWSTR, w.LPCWSTR, c.c_void_p,
              w.DWORD, w.DWORD, c.c_void_p)(name, None, None, 0, 0x1FF, None)
assert desktop and api(user, "SetThreadDesktop", w.BOOL, w.HANDLE)(desktop)
wait = api(kernel, "WaitForSingleObject", w.DWORD, w.HANDLE, w.DWORD)
close = api(kernel, "CloseHandle", w.BOOL, w.HANDLE)

def bounds(hwnd):
    rect = w.RECT()
    assert api(user, "GetWindowRect", w.BOOL, w.HANDLE, c.POINTER(w.RECT))(hwnd, c.byref(rect))
    return rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top

def window_command(hwnd, command):
    assert api(user, "PostMessageW", w.BOOL, w.HANDLE, w.UINT, w.WPARAM, w.LPARAM)(
        hwnd, 0x112, command, 0)
    time.sleep(0.5)

def run(exe, inspect, *args):
    si, child = Startup(), Process()
    si.cb, si.desktop = c.sizeof(si), name
    create = api(kernel, "CreateProcessW", w.BOOL, w.LPCWSTR, w.LPWSTR, c.c_void_p,
                 c.c_void_p, w.BOOL, w.DWORD, c.c_void_p, w.LPCWSTR, c.POINTER(Startup),
                 c.POINTER(Process))
    cmd = c.create_unicode_buffer(subprocess.list2cmdline([str(exe), *args]))
    assert create(str(exe), cmd, None, None, False, 0, None, str(exe.parent),
                  c.byref(si), c.byref(child))
    try:
        find = api(user, "FindWindowW", w.HANDLE, w.LPCWSTR, w.LPCWSTR)
        visible = api(user, "IsWindowVisible", w.BOOL, w.HANDLE)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            hwnd = find(None, "Nen")
            if hwnd and visible(hwnd):
                break
            time.sleep(0.1)
        assert hwnd and visible(hwnd), "Nen did not open"
        time.sleep(1)
        inspect(hwnd)
        assert api(user, "PostMessageW", w.BOOL, w.HANDLE, w.UINT, w.WPARAM, w.LPARAM)(hwnd, 16, 0, 0)
        assert wait(child.process, 10000) == 0
        code = w.DWORD()
        assert api(kernel, "GetExitCodeProcess", w.BOOL, w.HANDLE, c.POINTER(w.DWORD))(child.process, c.byref(code))
        assert code.value == 0, code.value
    finally:
        if wait(child.process, 0) != 0:
            api(kernel, "TerminateProcess", w.BOOL, w.HANDLE, w.UINT)(child.process, 1)
            wait(child.process, 5000)
        close(child.process)
        close(child.thread)

def prepare_signins(old, local, mode):
    # Exercise the installer script with synthetic profile files. Only mock
    # Electron's API. The Windows protection and first Rust launch are real.
    profile = old / "profiles/0123456789abcdef"
    (profile / "anilist-token.bin").write_bytes(b"ani" if mode == "auto" else b"bad")
    (profile / "mal-token.bin").write_bytes(b"mal")
    assert Path(os.environ["APPDATA"]) == old.parent
    assert Path(os.environ["LOCALAPPDATA"]) == local and not local.exists()
    script = r"""
const fs = require("node:fs"), path = require("node:path");
const app = {
  getPath: key => key === "appData" ? process.env.APPDATA : path.join(process.env.APPDATA, "Nen"),
  disableHardwareAcceleration() {}, whenReady: () => Promise.resolve(),
  exit(code) { process.exitCode = code; }
};
const safeStorage = {
  isAsyncEncryptionAvailable: async () => true,
  async decryptStringAsync(bytes) {
    if (bytes.toString() === "ani") return {result: "fixture-ani-signin-example"};
    if (bytes.toString() !== "mal") throw Error("Damaged fixture");
    return {result: JSON.stringify({access_token:"fixture-mal-signin-example",
      refresh_token:"fixture-mal-refresh-example", expires_at: Date.now() + 3600000})};
  }
};
require("node:vm").runInNewContext(fs.readFileSync("packaging/upgrade-accounts.cjs", "utf8"), {
  Buffer, process, require: id => id === "electron" ? {app, safeStorage} : require(id)
});
"""
    subprocess.run(["node", "-e", script], cwd=ROOT, check=True, timeout=20,
                   creationflags=subprocess.CREATE_NO_WINDOW)
    sealed = local / "Nen/pending-signins.bin"
    assert sealed.stat().st_size > 0 and b"fixture-" not in sealed.read_bytes()

with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
    folder = Path(tmp)
    out = folder / "payload"
    # 7za may warn about extra data after the embedded archive in an NSIS exe.
    result = subprocess.run([MODULES / "7zip-bin/win/x64/7za.exe", "x", SETUP,
                             "-o" + str(out)], capture_output=True)
    assert result.returncode in (0, 1), result.stderr
    assert {p.name for p in out.iterdir()} == {p.name for p in STAGED.iterdir()}
    assert all(filecmp.cmp(f, STAGED / f.name, shallow=False) for f in out.iterdir())
    for guide in out.glob("*.md"):
        for link in re.findall(r"\]\(([\w.-]+\.md)(?:#[^)]*)?\)", guide.read_text(encoding="utf-8")):
            assert (out / link).is_file(), f"Missing guide {link} linked from {guide.name}"
    marker, _ = details()
    assert json.loads((out / "installed.txt").read_bytes()) == marker
    expected_label = "Build " + marker["commit"][:7] + ("" if marker["run"] else " (local)")
    for exe in (SETUP, out / "Nen.exe"):
        resource = json.loads(subprocess.check_output([
            "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            "(Get-Item -LiteralPath $env:NEN_TEST_EXE).VersionInfo | "
            "Select-Object FileDescription,ProductName,FileVersion,ProductVersion,Comments | ConvertTo-Json"
        ], env=dict(os.environ, NEN_TEST_EXE=str(exe)), creationflags=subprocess.CREATE_NO_WINDOW))
        assert resource["FileDescription"] == resource["ProductName"] == "Nen", resource
        assert resource["FileVersion"] == resource["ProductVersion"] == expected_label, resource
        assert resource["Comments"] == f'Nen Rust {marker["commit"]} {marker["run"]}'
    print("PASS matching installer and app version", expected_label)
    os.environ.pop("NEN_RUST_DATA", None)
    os.environ.update(HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1", NO_PROXY="")
    os.environ["LOCALAPPDATA"] = str(folder / "local")
    os.environ["APPDATA"] = str(folder / "roaming")
    old = folder / "roaming/Nen"
    old.mkdir(parents=True)
    def stale(base, index):
        cache = base / (index * 40)
        (cache / "season").mkdir(parents=True)
        (cache / ".nen.torrent").write_bytes(b"fake metadata")
        (cache / "season/01.mkv").write_bytes(b"temporary")
        return cache

    legacy = stale(old / "torrents", "A")
    test_cache = stale(folder / "local/Nen Rust Test/downloads", "e")
    saved = folder / "Downloads/01.mkv"
    saved.parent.mkdir()
    saved.write_bytes(b"saved video")
    unrelated = stale(saved.parent, "A")
    other = stale(old / "torrents", "g")
    CreateJunction(str(saved.parent), str(legacy / "link"))
    CreateJunction(str(unrelated), str(old / "torrents" / ("d" * 40)))
    original = json.dumps({
        "window": {"width": 941, "height": 665, "maximized": False},
        "volume": 37, "autoUpdates": False, "seriesAudio": {"21": "ja"},
        "settings": {"theme": "dark", "privateSession": True, "source": "Nyaa",
                     "autoNext": True, "subtitleDelay": 65, "subtitles": "eng,en"},
        "watch": {"21": {"mediaId": 21, "title": "ONE PIECE", "status": "CURRENT", "count": 12}},
        "progress": {"21:13": {"mediaId": 21, "episode": 13, "position": 73, "duration": 1430,
                               "episodeTitle": "A test title · 旅", "updated": 1736000000000}},
    })
    (old / "state.json").write_text(original)
    expected = (83, 71, 907, 581)
    zoomed = api(user, "IsZoomed", w.BOOL, w.HANDLE)
    iconic = api(user, "IsIconic", w.BOOL, w.HANDLE)

    def move(hwnd):
        # Verify the inherited outer rectangle before changing it in Rust.
        work = w.RECT()
        assert api(user, "SystemParametersInfoW", w.BOOL, w.UINT, w.UINT, c.c_void_p, w.UINT)(
            0x0030, 0, c.byref(work), 0)  # SPI_GETWORKAREA
        scale = api(user, "GetDpiForSystem", w.UINT)() / 96
        _, _, width, height = bounds(hwnd)
        assert abs(width - min(941 * scale, work.right - work.left)) <= 1, bounds(hwnd)
        assert abs(height - min(665 * scale, work.bottom - work.top)) <= 1, bounds(hwnd)
        assert api(user, "MoveWindow", w.BOOL, w.HANDLE, *([c.c_int] * 4), w.BOOL)(
            hwnd, *expected, True)
        time.sleep(0.4)
        check_normal(hwnd)

    def check_normal(hwnd):
        assert not zoomed(hwnd) and not iconic(hwnd)
        assert bounds(hwnd) == expected, (bounds(hwnd), expected)

    def maximize(hwnd):
        check_normal(hwnd)
        window_command(hwnd, 0xF030)  # SC_MAXIMIZE
        assert zoomed(hwnd)

    def restore_and_minimize(hwnd):
        assert zoomed(hwnd), bounds(hwnd)
        window_command(hwnd, 0xF120)  # SC_RESTORE
        check_normal(hwnd)
        window_command(hwnd, 0xF020)  # SC_MINIMIZE
        assert iconic(hwnd)

    run(out / "Nen.exe", move, "--updated")
    assert not legacy.exists() and not test_cache.exists()
    library = folder / "local/Nen/Desktop/library.json"
    data = json.loads(library.read_text(encoding="utf-8"))
    assert data["entries"]["21"]["progress"] == 12 and data["private"]
    assert data["volume"] == 37 and data["auto_next"] and data["subtitle_delay"] == 65
    assert data["series_audio"]["21"] == "jpn" and data["source_provider"] == "Nyaa"
    assert data["entries"]["21"]["episode_titles"]["13"] == "A test title · 旅"
    assert data["entries"]["21"]["positions"]["13"] == 73
    assert not json.loads(library.with_name("profiles.json").read_text())["auto_updates"]
    data["entries"]["21"]["progress"] = 14
    library.write_text(json.dumps(data))
    previous = stale(library.parent / "downloads", "1")
    stale_roaming = stale(old / "torrents", "b")
    run(out / "Nen.exe", maximize)
    assert not previous.exists() and not stale_roaming.exists()
    # The cache itself might have been replaced with a directory junction.
    (library.parent / "downloads").rmdir()
    CreateJunction(str(saved.parent), str(library.parent / "downloads"))
    run(out / "Nen.exe", restore_and_minimize)
    run(out / "Nen.exe", check_normal)
    assert json.loads(library.read_text(encoding="utf-8"))["entries"]["21"]["progress"] == 14
    assert (old / "state.json").read_text() == original
    assert saved.read_bytes() == b"saved video"
    for keep in (other, unrelated):
        assert (keep / "season/01.mkv").read_bytes() == b"temporary"
    print("PASS cleanup of old and test caches, existing install, saved videos and unrelated folders")
    print("PASS redirected folders at the cache root, torrent and nested file levels")
    print("PASS installer payload, profile migration, position, size, maximize, restore and minimize")

    # Exercise both saved update modes with the profile format from the last desktop release.
    legacy_handoff(folder)
    for mode in ("auto", "prompt"):
        roaming = folder / mode
        local = folder / (mode + "-local")
        os.environ.update(LOCALAPPDATA=str(local), APPDATA=str(roaming))
        original = {p: p.read_bytes() for p in (roaming / "Nen").rglob("*.json")}
        assert len(original) == 3
        assert filecmp.cmp(roaming / "Nen/update-cache/setup.exe", SETUP, shallow=False)
        prepare_signins(roaming / "Nen", local, mode)
        run(out / "Nen.exe", lambda hwnd: None, "--updated")
        root = local / "Nen/Desktop"
        index = json.loads((root / "profiles.json").read_bytes())
        assert index["active"] == 1 and index["names"] == {"0": "First", "1": "Second"}
        assert index["auto_updates"] is (mode == "auto")
        expected = {"MyAnimeList-1.bin"}
        if mode == "auto":
            expected.add("AniList-1.bin")
            assert not index.get("reconnect")
        else:
            assert index["reconnect"] == {"1": {"AniList": "Example"}}
        assert {f.name for f in root.glob("*.bin")} == expected
        assert not (local / "Nen/pending-signins.bin").exists()
        assert all(b"fixture-" not in f.read_bytes() for f in root.glob("*.*")
                   if f.suffix in (".bin", ".json"))
        assert not json.loads((root / "library.json").read_bytes())["entries"]
        profile = json.loads((root / "profile-1.json").read_bytes())
        assert profile["volume"] == 37 and profile["private"] and profile["light"]
        assert profile["series_audio"]["21"] == "eng"
        entry = profile["entries"]["21"]
        assert entry["favorite"] and entry["progress"] == 12 and entry["positions"]["13"] == 73
        assert entry["episode_titles"]["13"] == "A test title · 旅"
        assert all(p.read_bytes() == content for p, content in original.items())
        print("PASS old app to Rust", mode, "with two profiles, sign-ins, progress and unchanged originals")
