"""Refresh Nen's Concentrated Bleach metadata. Run with Python 3.10+.

The editor's release sheet sets the viewing order. Its episode column also
lists incidental footage. Check the edit notes before accepting new mappings.
Source folders are the two streams and MKVs linked at https://linktr.ee/gabby5202 .
This script reads the sheet and directory listings only.
"""

import csv
import io
import json
import re
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import quote
from urllib.request import urlopen

SHEET = "https://docs.google.com/spreadsheets/d/1bz-Ye4yAXmX31K_abAV7kNUq3lwOBg6aiOxAHaFDRl8/export?format=csv"
FILES = "https://pixeldrain.com/api/filesystem"
# The three published arc folders inside the editor's Google Drive.
DRIVE_FOLDERS = (
    "1l_tbvF5UFj0nNYsglDFrYoinh0aIeEmF",
    "1oU5affNaIftsJnvTXeYeDYHgeFQmSkaY",
    "1SfWvymu8GTCT3TnPrlHt0T9jxz8yhzUo",
)
OUTPUT = Path(__file__).resolve().parents[1] / "src" / "concentrated_bleach.json"

# Only add a dual-audio release after checking the files against the editor's
# MKVs. Key each edit separately, even for a pack. Values are the sheet's
# Last Update, the torrent info hash and the numeric Nyaa release ID.
RELEASES: dict[str, tuple[str, str, int]] = {}

# Reviewed through edit 57. See https://gablog520.wordpress.com/ for edit notes.
# Some TV episodes span multiple edits. Keep every required part in the map.
EXCERPTS = {
    "09": {295},  # Later recap
    "27.5": {33, *range(54, 63)},  # Post-credit scenes
    "30": {290},  # Flashback
    # Edit 0 after 35 covers both sides of chapter 0 from mixed TV 109.
    # It must finish before Nen can count 109.
    "36": {64},  # Scenes from the Bount filler arc
    "50": {149},  # Only the end of Forest of Menos
    "57": {190},  # Opening minutes only. Review this split when edit 58 arrives.
}


def read(url):
    with urlopen(url, timeout=25) as response:
        return response.read().decode("utf-8-sig")


class DriveListing(HTMLParser):
    """Match the editor's MKV names at catalog build time only."""

    def __init__(self):
        super().__init__()
        self.files = {}

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        file_id = fields.get("data-id")
        name, ext, kind = (fields.get("data-tooltip") or "").rpartition(".mkv")
        if not ext or not file_id or (kind and not kind.startswith(" ")):
            return
        name = name.rstrip()  # Edit 47 has a space before the extension.
        if (not re.fullmatch(r"[A-Za-z0-9_-]{20,80}", file_id)
                or self.files.setdefault(name, file_id) != file_id):
            raise ValueError(f"Invalid or ambiguous Drive file for {name}")


def drive_files():
    listing = DriveListing()
    for folder in DRIVE_FOLDERS:
        listing.feed(read(f"https://drive.google.com/drive/folders/{folder}"))
    listing.close()
    if len(set(listing.files.values())) != len(listing.files):
        raise ValueError("Drive file mapped to more than one edit")
    return listing.files


def sources(directory, language):
    def children(path):
        return json.loads(read(FILES + quote(path)))["children"]

    result = {}
    for folder in children("/" + directory):
        if folder["type"] != "dir" or not folder["name"].endswith(f"[{language}]"):
            continue
        arc = folder["name"].split(" - ", 1)[1].rsplit(" [", 1)[0]
        for file in children(folder["path"]):
            if file["file_type"] != "video/mp4":
                continue
            label, _, title = file["name"].partition(" - ")
            number = "0" if label == "35.5 (0)" else label
            if number in result or not title.endswith(f" ({language}).mp4"):
                raise ValueError(f"Check the source for {file['name']}")
            result[number] = (arc, title.rsplit(" (", 1)[0].strip(), FILES + quote(file["path"]))
    return result


def coverage(number, references):
    episodes = set()
    for span in references.split(","):
        first, _, last = span.strip().partition("-")
        episodes.update(range(int(first), int(last or first) + 1))
    return sorted(episodes - EXCERPTS.get(number, set()))


def main():
    sheet = csv.DictReader(io.StringIO(read(SHEET)))
    sub = sources("rwPVCu7Z", "Sub")
    dub = sources("goCGsiJG", "Dub")
    drive = drive_files()
    edits = []
    for row in sheet:
        if not row["Release Date"]:
            continue
        number = row["Ep #"]
        title = row["Title"]
        arc, sub_title, sub_url = sub[number]
        dub_arc, dub_title, dub_url = dub[number]
        if arc != dub_arc or sub_title != dub_title or sub_title != title.replace(" / ", "; "):
            raise ValueError(f"Check edit {number} against the release sheet")
        label = "35.5 (0)" if number == "0" else number
        file_id = drive.pop(f"{label} - {sub_title}", None)
        if not file_id:
            raise ValueError(f"Check the Drive MKV for edit {number}")
        minutes, seconds = map(int, row["Length"].split(":"))
        edits.append({
            "id": f"cb-{number}",
            "arc": arc,
            "number": number,
            "title": title,
            "seconds": minutes * 60 + seconds,
            "episodes": coverage(number, row["Episodes"]),
            "sources": [sub_url, dub_url, f"https://drive.google.com/file/d/{file_id}/view"],
        })
        if number in RELEASES:
            revision, digest, mirror = RELEASES[number]
            if (not revision or revision != row["Last Update"]
                    or not re.fullmatch(r"[0-9a-f]{40}", digest) or mirror <= 0):
                raise ValueError(f"Review torrent for edit {number} before refreshing")
            edits[-1]["release"] = [digest, mirror]

    labels = [f"{i:02}" for i in range(1, 58)]
    labels.insert(35, "0")
    labels.insert(27, "27.5")
    if RELEASES.keys() - set(labels):
        raise ValueError("Torrent map contains an unknown edit number")
    expected = set(range(1, 64)) - {33, 50}
    expected.update(range(109, 128), range(138, 147), range(150, 168))
    if [edit["number"] for edit in edits] != labels or {
        n for edit in edits for n in edit["episodes"]
    } != expected:
        raise ValueError("Review new releases, splits, extras and gaps before updating the catalog")
    records = [json.dumps(edit, ensure_ascii=False) for edit in edits]
    OUTPUT.write_text("[\n  " + ",\n  ".join(records) + "\n]\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
