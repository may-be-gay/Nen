"""Build Nen's offline One Pace index. No video is downloaded.

Run python tools/one_pace.py [--offline] from app. The two public
metadata files are cached in target/one-pace. Review the generated diff before
shipping. The site's episode numbers describe footage, not completion.
"""
import argparse
import json
import re
import shutil
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / "target" / "one-pace"
SITE = "https://onepace.net"
GUIDE = "https://docs.google.com/spreadsheets/d/1HQRMJgu_zArp-sLnvFMDzOyjdsht87eFLECxMK858lA/export?format=xlsx"

# Stills from the corresponding TV episodes when the project has no image.
# https://api.tvmaze.com/shows/1505/episodes (TVmaze, CC BY-SA).
# Keep these separate from the credit map. Prefer a new project still.
TV_STILLS = {
    "loguetown-01.5": "293/734409",  # TV 50
    "loguetown-02": "293/734411",  # TV 52
    "loguetown-03": "293/734412",  # TV 53
    "skypiea-25": "294/735106",  # TV 195
    "long-ring-long-land-00": "294/735415",  # TV 207
    "wano-63": "423/1058349",  # TV 1034
    "egghead-23": "575/1438855",  # TV 1131
    "warship-island-01-april-fools-2025-01": "293/734419",  # TV 54
}

# Match timings by the release checksum. Use the MKV header for mismatches
# between the release list and the guide, or a missing entry in the guide.
TIMINGS = {
    "9BC8F913": 1792, "25913BDA": 1338, "A6C3657B": 1313,
    "704F68EA": 1741, "659EF70C": 1619, "FA5B3DCD": 2734,
    "59510B34": 1450, "B4925314": 1477,  # Fan Letter and Warship Island
    "5D1CA4A2": 1842,  # Arlong Park 05, standard MKV is 10 s longer than the guide
    "C63FCD71": 1554, "D549B6DF": 2066, "FA5C67B1": 1841,  # Drum Island 06-08
    "73003149": 1557, "4B8CC4E7": 2185,  # Alabasta 03 and 10
    "A42DEAED": 2005,  # Egghead 07
    # Extended cuts have their own MKV timings. The guide lists only the standard cut.
    "587689A9": 1884, "4B882BCA": 1548, "7191C79A": 2351, "3B7CBD0F": 2059,
    "6F26FDAB": 1921, "58469AB0": 1994, "425F93B9": 1355, "3EC45BF1": 1888,
    "1FDB8A9C": 2328, "482F69B7": 1059, "CA3683BA": 2544, "CF226ADC": 1966,
    "2C16CBB5": 2086, "8CDE785C": 2187,
}

# Only these versions of Impel Down 03-07 are verified in the full arc pack.
IMPEL_DOWN_CRCS = {
    "impel-down-03": "FB406E73", "impel-down-04": "5DD0859D",
    "impel-down-05": "B46EDD50", "impel-down-06": "5D5D24DF",
    "impel-down-07": "379DD054",
}

# Remove borrowed scenes and intros, including references to much later
# episodes. Nen groups nearby references into one TV episode for tracking.
CLIPS = {
    "romance-dawn-03": {19},
    "baratie-03": {29, 135},
    "loguetown-01.5": {48},
    "reverse-mountain-01": {54},
    "jaya-01": {143},
    "skypiea-25": {203, 207},
    "long-ring-long-land-00": {207, 225},
    "water-seven-14": {256, 320},
    "post-enies-lobby-02": {325},
    "thriller-bark-01": {326},
    "impel-down-01": {454},
    "zou-01": {747},
}
# The guide excludes these even where the watch page lists a larger range.
SKIPPED = {51, 215, 291, 292, 317, 318, 319}
# Corrections from the guide's individual episode tabs (not arc totals).
ADDITIONS = {
    "water-seven-11": {248},
    "marineford-05": {466},
    "fishman-island-09": {541},
    "dressrosa-35": {710, 711},
    "dressrosa-40": {714, 715},
    "wano-20": {937},
}


def metadata(name, url, offline):
    path = CACHE / name
    if not offline:
        CACHE.mkdir(parents=True, exist_ok=True)
        temp = path.with_suffix(".partial")
        request = Request(url, headers={"User-Agent": "Nen metadata builder/1.0"})
        with urlopen(request, timeout=90) as response, temp.open("wb") as output:
            shutil.copyfileobj(response, output)
        temp.replace(path)
    return path


def segments(path):
    # Parse JSON only. The page splits the timeline over several script tags.
    chunks = re.findall(r'<script[^>]*>self\.__next_f\.push\((\[1,.*?\])\)</script>',
                        path.read_text(encoding="utf-8"), re.DOTALL)
    stream = "".join(json.loads(chunk)[1] for chunk in chunks)
    key = '"timeline":{"segments":'
    arcs, _ = json.JSONDecoder().raw_decode(stream, stream.index(key) + len(key))
    return arcs


def timings(path):
    # The spreadsheet contains many images. Read only its XML cell values.
    result = {}
    with zipfile.ZipFile(path) as book:
        strings = ["".join(x.itertext()) for x in ET.fromstring(book.read("xl/sharedStrings.xml"))]
        for name in book.namelist():
            if not re.fullmatch(r"xl/worksheets/sheet\d+\.xml", name):
                continue
            for row in ET.fromstring(book.read(name)).find("{*}sheetData"):
                cells = {}
                for c in row:
                    value = c.findtext("{*}v")
                    if value:
                        col = c.get("r").rstrip("0123456789")
                        cells[col] = strings[int(value)] if c.get("t") == "s" else value
                if "F" in cells and re.fullmatch("[0-9A-F]{8}", cells.get("G", "")):
                    result[cells["G"]] = round(float(cells["F"]) * 86400)
    result.update(TIMINGS)
    return result


def credits(arc, part):
    if arc["special"]:
        return []
    # Only four single-edit arcs leave the coverage on the arc itself.
    info = part["episodes"]
    if not isinstance(info, dict) and len(arc["parts"]) == 1:
        info = arc["episodes"]
    numbers = set()
    for term in info["terms"]:
        if "from" in term:
            numbers.update(range(term["from"], term["to"] + 1))
    key = part["slug"]
    return sorted((numbers | ADDITIONS.get(key, set())) - CLIPS.get(key, set()) - SKIPPED)


def sources(part, row):
    # Use the project's stable redirects. A file host ID can change independently.
    key = re.fullmatch(r"[a-z0-9.-]+", part["slug"]).group()
    mkv = row["pixeldrainHref"]
    if not re.fullmatch(r"/go/" + re.escape(key) + r"\?crc32=[0-9A-F]{8}", mkv):
        raise ValueError(mkv)
    urls = [SITE + mkv]
    cut = "" if row["cut"] == "$undefined" else f"&cut={row['cut']}"
    for kind in ("sub", "dub"):
        prefix = f"/go/{key}?lang=en&type={kind}{cut}&res="
        resolutions = [i["resolution"] for group in part["fileGroups"]
                       if group["cut"] == row["cut"] for i in group["items"]
                       if i["href"] == prefix + str(i["resolution"])]
        if resolutions:
            urls.append(SITE + prefix + str(max(resolutions)))
        elif kind == "sub":
            raise ValueError(f"Missing English subtitles for {mkv}")
    return urls


def release(arc, part, row):
    # Follow only the project's current full release, including arc packs.
    if row["torrentHref"] == "$undefined":
        link = re.fullmatch(r"(?:#download-|/en/releases#urn:btih:)([0-9a-f]{40})",
                            row["batchHref"])
        digest = link.group(1)
        if (digest == "65bd14ab44161d254003f00b7d705fe3e6e965b1"
                and IMPEL_DOWN_CRCS.get(part["slug"]) == row["pixeldrainHref"].split("=")[-1]):
            pack = "2e1a040b1de930368ae027be070e6e8bc134b709"
            if any(d["id"] == pack and d["status"] == "current" for d in arc["downloads"]):
                digest = pack
        row = next((d for d in arc["downloads"] if d["id"] == digest), None)
        if row is None:
            return [digest, None]
    digest = re.fullmatch(r"/torrents/([0-9a-f]{40})\.torrent", row["torrentHref"]).group(1)
    mirror = re.fullmatch(r"https://nyaa\.si/view/(\d+)", row["nyaaHref"])
    return [digest, int(mirror.group(1)) if mirror else None]


def catalog(arcs, times):
    for arc in arcs:
        for part in arc["parts"]:  # The site lists planned parts separately.
            current = [d for d in part["downloads"] if d["status"] == "current"]
            standard, = [d for d in current if d["cut"] == "$undefined"]
            urls = sources(part, standard)
            crc = urls[0].split("=")[-1]
            # The site truncates durations to the minute. A stale guide time
            # can make the player reject the correct file even when its CRC matches.
            minutes = sum(int(n) * (60 if unit == "hr" else 1)
                          for n, unit in re.findall(r"(\d+) (hr|min)", part["duration"]))
            seconds = times.get(crc)
            if seconds is None:
                if not minutes:
                    raise ValueError(part["duration"])
                seconds = minutes * 60 + 30
            elif minutes and seconds // 60 != minutes:
                raise ValueError(
                    f"Check MKV duration for {part['slug']} [{crc}]: "
                    f"{seconds}s does not match {part['duration']}"
                )
            item = dict(id=part["slug"], arc=arc["title"],
                        number=part["slug"].removeprefix(arc["slug"] + "-"),
                        title=part["title"] if part["title"] != "$undefined" else arc["title"],
                        seconds=seconds, episodes=credits(arc, part), sources=urls,
                        release=release(arc, part, standard))
            if part["stills"]:
                path = part["stills"][0]["src"]
                match = re.fullmatch(r"/_next/static/media/([A-Za-z0-9_.-]+\.jpg)", path)
                if not match:
                    raise ValueError(f"Check the preview for {part['slug']}")
                item["still"] = f"{SITE}/_next/image?url=%2F_next%2Fstatic%2Fmedia%2F{match[1]}&w=256&q=75"
            elif part["slug"] in TV_STILLS:
                image = TV_STILLS[part["slug"]]
                item["still"] = f"https://static.tvmaze.com/uploads/images/medium_landscape/{image}.jpg"
            if (arc["unfinished"] or arc["special"]) and part is arc["parts"][-1]:
                item["pause_after"] = True
            # Alternate cuts share the same story position and TV coverage.
            extended = [d for d in current if d["cut"] == "extended"]
            if extended:
                row, = extended
                links = sources(part, row)
                checksum = links[0].split("=")[-1]
                if checksum == crc or checksum not in times:
                    raise ValueError(f"Check the extended cut and duration for {links[0]}")
                item["extended"] = dict(seconds=times[checksum], sources=links,
                                        release=release(arc, part, row))
            yield item


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    offline = parser.parse_args().offline
    arcs = segments(metadata("onepace.html", SITE + "/en/watch", offline))
    times = timings(metadata("guide.xlsx", GUIDE, offline))
    items = list(catalog(arcs, times))
    ids = {x["id"] for x in items}
    if len(ids) != len(items) or len(ids) < 479 or (CLIPS.keys() | ADDITIONS.keys()) - ids:
        raise ValueError("Unexpected release list. Check missing, renamed or duplicate edits.")
    content = ",\n".join(json.dumps(x, ensure_ascii=False) for x in items)
    (ROOT / "src" / "one_pace.json").write_text("[\n" + content + "\n]\n", encoding="utf-8", newline="\n")
    print(f"Wrote {len(items)} edits in {len(arcs)} arcs.")


if __name__ == "__main__":
    main()
