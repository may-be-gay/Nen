"""Check installer identity and the update archive format expected by installed clients."""
import filecmp
import hashlib
import json
import os
import shutil
from pathlib import Path
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
PROJECT = TARGET / "installer-project"
SETUP = TARGET / "installer/Nen-Setup.exe"
SYSTEM = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0"
SCRIPT = (ROOT / "src/verify-update.ps1").read_text(encoding="utf8")


def details():
    payload = PROJECT / "payload"
    assert {p.name for p in payload.iterdir()} == {
        "Nen.exe", "mpv.exe", "rqbit.exe", "installed.txt", "LICENSE"
    }
    notices = (payload / "LICENSE").read_bytes()
    assert notices.startswith((ROOT.parent / "LICENSE").read_bytes())
    assert notices.endswith((TARGET / "rqbit-9.1.0/LICENSE").read_bytes())
    marker = json.loads((payload / "installed.txt").read_bytes())
    meta = json.loads((PROJECT / "development.json").read_bytes())
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    assert marker["runtime"] == "rust" and marker["commit"] == head
    if (os.environ.get("GITHUB_REF") == "refs/heads/main"
            and os.environ.get("GITHUB_WORKFLOW_REF", "").startswith("may-be-gay/Nen/.github/workflows/development.yml@")):
        assert marker["commit"] == os.environ["GITHUB_SHA"]
        assert marker["run"] == int(os.environ["GITHUB_RUN_NUMBER"]) > 0
    assert marker["installer"] == SETUP.name
    assert marker["version"] == "0.0.0-g" + head[:7]
    assert meta == {**marker, "installer": f"Nen-Setup-{marker['version']}.exe"}
    if marker["run"]:
        assert (PROJECT / meta["installer"]).samefile(SETUP)
    return marker, meta


def legacy_handoff(folder):
    _, meta = details()
    archive = folder / "nen-windows-x64.zip"
    # upload-artifact stores both top-level entries without compression.
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_STORED) as pack:
        pack.write(PROJECT / "development.json", "development.json")
        pack.write(PROJECT / meta["installer"] if meta["run"] else SETUP, meta["installer"])
    # These paths, names and limits are part of the previous updater's contract.
    assert archive.stat().st_size <= 1024**3
    with zipfile.ZipFile(archive) as pack:
        assert sorted(pack.namelist()) == [meta["installer"], "development.json"]
        assert pack.getinfo("development.json").file_size <= 4096
        assert json.loads(pack.read("development.json")) == meta
        assert 1024 <= pack.getinfo(meta["installer"]).file_size <= 1024**3
        for mode in ("auto", "prompt"):
            user = folder / mode / "Nen"
            path = user / "update-cache/setup.exe"
            path.parent.mkdir(parents=True)
            with pack.open(meta["installer"]) as origin, path.open("xb") as output:
                shutil.copyfileobj(origin, output)
            assert filecmp.cmp(SETUP, path, shallow=False)
            write_profiles(user, mode == "auto")
    print("PASS previous updater ZIP layout, build identity and installer bytes")


def write_profiles(user, automatic):
    first, active = "0000000000000000", "0123456789abcdef"
    entry = {
        "mediaId": 21, "title": "ONE PIECE", "season": "ONE PIECE", "cover": "",
        "status": "CURRENT", "count": 12, "repeat": 0, "totalEpisodes": None,
        "runs": [{"started": 1700000000000, "count": 12, "episodes": {}}],
        "updated": 1700000000001, "statusUpdated": 1700000000001,
        "countUpdated": 1700000000001, "repeatUpdated": 0,
    }
    previous = {
        "state.json": {
            "profiles": {"active": active, "list": [
                {"id": first, "name": "First"},
                {"id": active, "name": "Second", "anilistUser": "Example"},
            ]},
            "volume": 37, "autoUpdates": automatic,
        },
        f"profiles/{first}/profile.json": {"settings": {"audio": "ja"}},
        f"profiles/{active}/profile.json": {
            "settings": {"privateSession": True, "theme": "light", "subtitles": "eng,en"},
            "seriesAudio": {"21": "eng"}, "watch": {"21": entry}, "favorites": {"21": entry},
            "anilist": {"connected": True, "user": "Example"},
            "mal": {"connected": True, "user": "ExampleMal"},
            "progress": {"21:13": {
                "mediaId": 21, "episode": 13, "episodeTitle": "A test title · 旅",
                "position": 73, "duration": 1430, "updated": 1736000000000,
            }},
        },
    }
    for name, data in previous.items():
        path = user / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps({**data, "schemaVersion": 1}), encoding="utf8")


def verify_release():
    marker, _ = details()
    commit, run = marker["commit"], marker["run"]
    env = dict(os.environ, PSModulePath=str(SYSTEM / "Modules"),
               NEN_UPDATE_INSTALLER=str(SETUP), NEN_UPDATE_SIZE=str(SETUP.stat().st_size),
               NEN_UPDATE_DIGEST=hashlib.sha256(SETUP.read_bytes()).hexdigest(),
               NEN_UPDATE_COMMIT=commit, NEN_UPDATE_RUN=str(run),
               NEN_UPDATE_PREVIOUS_RUN=str(max(0, run - 1)))

    def check(expected, **changes):
        result = subprocess.run([SYSTEM / "powershell.exe", "-NoProfile", "-NonInteractive",
                                 "-Command", SCRIPT], env={**env, **changes}, capture_output=True,
                                timeout=20, creationflags=subprocess.CREATE_NO_WINDOW)
        assert (result.returncode == 0) == expected, (changes, result.stderr)
        if not expected:
            assert any(error in result.stderr for error in (
                b"Wrong desktop update", b"checksum or size mismatch", b"Invalid release identity"
            )), result.stderr

    # A local build must never be accepted as a public update.
    check(run > 0)
    check(False, NEN_UPDATE_DIGEST="0" * 64)
    check(False, NEN_UPDATE_SIZE="1024")
    check(False, NEN_UPDATE_COMMIT=commit[:-1] + ("0" if commit[-1] != "0" else "1"))
    check(False, NEN_UPDATE_PREVIOUS_RUN=str(run))
    check(False, NEN_UPDATE_RUN=str(run + 1))
    check(False, NEN_UPDATE_RUN="unknown")
    check(False, NEN_UPDATE_PREVIOUS_RUN=str(run + 2))
    check(False, NEN_UPDATE_PREVIOUS_RUN="unknown")
    check(False, NEN_UPDATE_COMMIT="unknown")
    print("PASS release checksum, length, runtime, full commit and workflow number")


if __name__ == "__main__":
    verify_release()
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        legacy_handoff(Path(tmp))
