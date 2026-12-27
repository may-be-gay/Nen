"""Replace the single Windows installer on the existing public release."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

REPO = "may-be-gay/Nen"
NAME = "Nen-Setup.exe"
TAG = "latest"


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True, encoding="utf-8").strip()


def identity(path):
    with path.open("rb") as stream:
        return path.stat().st_size, "sha256:" + hashlib.file_digest(stream, "sha256").hexdigest()


def candidate(folder):
    env = os.environ
    if (env.get("GITHUB_ACTIONS") != "true" or env.get("GH_REPO") != REPO
            or env.get("GITHUB_REPOSITORY") != REPO or env.get("GITHUB_REF") != "refs/heads/main"
            or env.get("GITHUB_WORKFLOW_REF") != f"{REPO}/.github/workflows/development.yml@refs/heads/main"
            or env.get("GITHUB_EVENT_NAME") not in ("push", "workflow_dispatch")
            or env.get("GITHUB_RUN_ATTEMPT") != "1"):
        raise ValueError("Only a new official main build can update the release.")
    sha, run = env["GITHUB_SHA"], env["GITHUB_RUN_NUMBER"]
    if not re.fullmatch("[a-f0-9]{40}", sha) or not re.fullmatch("[1-9][0-9]*", run):
        raise ValueError("Invalid workflow identity.")
    version = "0.0.0-g" + sha[:7]
    name = f"Nen-Setup-{version}.exe"
    meta = json.loads((folder / "development.json").read_bytes())
    if (meta["runtime"] != "rust" or meta["commit"] != sha or str(meta["run"]) != run
            or meta["version"] != version or meta["installer"] != name
            or {p.name for p in folder.iterdir()} != {"development.json", name}):
        raise ValueError("The archive does not match this build.")
    exe = folder / name
    size, digest = identity(exe)
    if not 1024 <= size <= 1024**3 or digest != "sha256:" + env["INSTALLER_SHA256"]:
        raise ValueError("The tested installer and the archive differ.")
    return exe, (size, digest)


def current(release_id=None):
    release = json.loads(gh("api", f"repos/{REPO}/releases/tags/{TAG}"))
    if (release["tag_name"] != TAG or release["draft"] or release["prerelease"]
            or release.get("immutable") or (release_id is not None and release["id"] != release_id)):
        raise ValueError("The original public release is unavailable or locked.")
    matches = [a for a in release["assets"] if a["name"] == NAME]
    if len(matches) > 1:
        raise ValueError("Ambiguous installer assets.")
    return release["id"], matches[0] if matches else None


def uploaded(asset):
    if asset and asset["state"] == "uploaded":
        return asset["size"], asset["digest"]
    return None


def replace(folder):
    exe, expected = candidate(folder)
    release_id, old = current()
    previous = uploaded(old)
    if not previous or not re.fullmatch("sha256:[a-f0-9]{64}", previous[1] or ""):
        raise ValueError("Cannot verify the previous installer.")
    if previous == expected:
        print("The tested installer is already public.")
        return
    with tempfile.TemporaryDirectory() as temp:
        backup = Path(temp) / NAME
        # GitHub deletes the old file before a replacement upload starts.
        gh("release", "download", TAG, "--pattern", NAME, "--dir", temp)
        if identity(backup) != previous:
            raise ValueError("The installer backup failed verification.")
        new = Path(temp) / "new" / NAME
        new.parent.mkdir()
        shutil.copyfile(exe, new)
        _, live = current(release_id)
        if uploaded(live) != previous or live["id"] != old["id"]:
            raise ValueError("Another release changed the installer.")
        if gh("api", f"repos/{REPO}/commits/main", "--jq", ".sha") != os.environ["GITHUB_SHA"]:
            raise ValueError("A newer commit reached main.")
        try:
            gh("release", "upload", TAG, str(new), "--clobber")
        except subprocess.CalledProcessError:
            # A lost upload response can still mean the file arrived.
            print("Upload interrupted. Checking the public file.", file=sys.stderr)
        for attempt in range(3):
            if attempt:
                time.sleep(attempt)
            try:
                _, live = current(release_id)
            except subprocess.CalledProcessError:
                if attempt == 2:
                    raise
                continue
            if uploaded(live) == expected:
                print("Verified the published Nen installer.")
                return
        # Restore only an empty slot or an incomplete GitHub upload. Never
        # overwrite a different completed upload made by another publisher.
        if live is None:
            gh("release", "upload", TAG, str(backup))
        elif live["state"] == "starter" and live["size"] == 0:
            gh("release", "upload", TAG, str(backup), "--clobber")
        elif uploaded(live) != previous:
            raise RuntimeError("Unexpected public installer. Check the release manually.")
        if uploaded(current(release_id)[1]) != previous:
            raise RuntimeError("Could not verify the restored installer.")
        raise RuntimeError("Upload failed. The previous installer is available.")


if __name__ == "__main__":
    replace(Path(sys.argv[1]))
