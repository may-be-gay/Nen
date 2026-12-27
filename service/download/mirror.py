"""Keep the last verified Windows release available on the Nen download host."""
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


REPO = "may-be-gay/Nen"
NAME = "Nen-Setup.exe"
MANIFEST = "win-update.json"
RELEASES = f"https://api.github.com/repos/{REPO}/releases"
PUBLIC = f"https://github.com/{REPO}/releases/download/latest/{NAME}"
HEADER_BYTES = 128 * 1024


class AssetRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        url = urlsplit(newurl)
        if url.scheme != "https" or url.netloc not in {
            "release-assets.githubusercontent.com",
            "objects.githubusercontent.com",
            "github-releases.githubusercontent.com",
        }:
            raise ValueError("Unexpected release asset redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url, accept):
    request = Request(url, headers={
        "Accept": accept,
        "User-Agent": "Nen-download-mirror",
        "Cache-Control": "no-cache",
    })
    response = build_opener(AssetRedirect()).open(request, timeout=30)
    if response.status != 200:
        response.close()
        raise ValueError(f"Unexpected HTTP status {response.status}")
    return response


def published():
    with fetch(f"{RELEASES}/tags/latest", "application/vnd.github+json") as response:
        release = json.loads(response.read(1024 * 1024))
    if release["tag_name"] != "latest" or release["draft"] or release["prerelease"]:
        raise ValueError("The public release is unavailable")
    # GitHub briefly removes the old asset while the workflow replaces it.
    matches = [a for a in release["assets"] if a["name"] == NAME]
    if len(matches) != 1 or matches[0]["state"] != "uploaded":
        raise ValueError("No unique, complete installer on the release")
    asset = matches[0]
    size = asset["size"]
    digest = asset["digest"]
    if (asset["browser_download_url"] != PUBLIC
            or not isinstance(asset["id"], int) or asset["id"] <= 0
            or not 1024 <= size <= 1024 ** 3
            or not re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", asset["updated_at"])
            or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest or "")):
        raise ValueError("Invalid installer metadata")
    return asset["id"], size, digest[7:], asset["updated_at"]


def build_stamp(header):
    # Match the Windows build marker checked by the Rust updater.
    text = header.decode("utf-16-le", errors="replace")
    stamp = re.search(r"Nen Rust ([0-9a-f]{40}) ([1-9][0-9]{0,18})\0", text)
    if (not header.startswith(b"MZ") or text.count("Nen Rust ") != 1
            or not stamp or int(stamp[2]) >= 2**63):
        raise ValueError("Missing or ambiguous Nen release stamp")
    return stamp[1], int(stamp[2])


def manifest(key, commit, run, size, digest, updated):
    # Sign the exact UTF-8 bytes the app reads. The download URL is fixed in Nen.
    payload = json.dumps({
        "name": NAME, "commit": commit, "run": run, "size": size,
        "digest": "sha256:" + digest, "updated_at": updated,
    }, separators=(",", ":"))
    signature = key.sign(payload.encode()).hex()
    return json.dumps({"payload": payload, "signature": signature}).encode()


def download(asset_id, size, digest, pending):
    # Request this exact asset ID, even if the public tag changes mid-transfer.
    url = f"{RELEASES}/assets/{asset_id}"
    with fetch(url, "application/octet-stream") as source, pending.open("xb") as output:
        remaining = size
        checksum = hashlib.sha256()
        while remaining:
            chunk = source.read(min(remaining, 1024 * 1024))
            if not chunk:
                raise ValueError("Incomplete installer")
            if remaining == size:
                header = chunk[:HEADER_BYTES]
            output.write(chunk)
            checksum.update(chunk)
            remaining -= len(chunk)
        if source.read(1) or checksum.hexdigest() != digest:
            raise ValueError("Installer length or checksum mismatch")
        output.flush()
        os.fsync(output.fileno())
    return header


def sync(directory, key):
    target = directory / NAME
    metadata = directory / MANIFEST
    # The systemd oneshot service serializes runs. Clear an interrupted transfer.
    pending = directory / f".{NAME}.part"
    staged = directory / f".{MANIFEST}.part"
    pending.unlink(missing_ok=True)
    staged.unlink(missing_ok=True)
    release = published()
    asset_id, size, digest, updated = release
    header = None
    if target.exists() and target.stat().st_size == size:
        with target.open("rb") as previous:
            if hashlib.file_digest(previous, "sha256").hexdigest() == digest:
                previous.seek(0)
                header = previous.read(HEADER_BYTES)

    try:
        changed = header is None
        if changed:
            header = download(asset_id, size, digest, pending)
        commit, run = build_stamp(header)
        if changed and published() != release:
            raise ValueError("The public installer changed during download")
        data = manifest(key, commit, run, size, digest, updated)
        if not changed and metadata.exists() and metadata.read_bytes() == data:
            return
        with staged.open("xb") as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
        staged.chmod(0o644)
        # Publish the bytes before advertising them. The app checks both identities.
        if changed:
            pending.chmod(0o644)
            pending.replace(target)
        staged.replace(metadata)
        print(f"Published Nen {commit[:7]} build {run}, {size} bytes, SHA-256 {digest}")
    finally:
        pending.unlink(missing_ok=True)
        staged.unlink(missing_ok=True)


if __name__ == "__main__":
    try:
        secret = Path(os.environ["CREDENTIALS_DIRECTORY"]) / "update.key"
        sync(Path.cwd(), Ed25519PrivateKey.from_private_bytes(secret.read_bytes()))
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"Could not refresh the Nen mirror. {error}")
