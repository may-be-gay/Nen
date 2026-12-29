"""Publish a small, public search index. Never fetch a user's library."""
from collections import Counter
from datetime import date
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

REPO = "ipkpjersi/anime-offline-database"
ASSET = "anime-offline-database.jsonl.zst"
MANIFEST = Path("v1.json")
INDEX = Path("v1.json.gz")
REVISION = 2
MAX_INDEX = 8 * 1024 * 1024
GENRES = (
    "Action", "Adventure", "Comedy", "Drama", "Ecchi", "Fantasy", "Horror", "Mahou Shoujo",
    "Mecha", "Music", "Mystery", "Psychological", "Romance", "Sci-Fi", "Slice of Life",
    "Sports", "Supernatural", "Thriller",
)
RESTRICTED = {
    "hentai", "adult audience only", "18 restricted", "erotica", "ecchi", "ecchi (nudity)",
    "explicit sex", "r18", "r-18", "18+", "adult", "nsfw",
}
TAGS = (
    "Aliens|Anti-Hero|Baseball|Basketball|Boxing|Cars|CGI|Chibi|College|Crime|Cyberpunk|Demons|"
    "Detective|Dragons|Dungeon|Ensemble Cast|Episodic|Family Life|Female Protagonist|Football|"
    "Found Family|Gore|Guns|Historical|Idol|Isekai|Iyashikei|Josei|Kaiju|Kids|Magic|"
    "Male Protagonist|Martial Arts|Military|Ninja|Otaku Culture|Parody|Pirates|Post-Apocalyptic|"
    "Reincarnation|Robots|Samurai|School|Seinen|Shoujo|Shounen|Slapstick|Space|Super Power|"
    "Survival|Swordplay|Team Sports|Time Travel|Tragedy|Urban Fantasy|Vampire|Video Games|"
    "Virtual Reality|Volleyball|War|Witch|Youkai|Zombie"
).split("|")
STATUS = {"ONGOING": "RELEASING", "UPCOMING": "NOT_YET_RELEASED", "FINISHED": "FINISHED"}
HOSTS = {"cdn.myanimelist.net", "media.kitsu.app", "s4.anilist.co", "cdn.anime-planet.com", "cdn.anisearch.com"}


class Redirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urlsplit(newurl)
        if target.scheme != "https" or target.netloc not in {
            "release-assets.githubusercontent.com", "objects.githubusercontent.com",
            "github-releases.githubusercontent.com",
        }:
            raise ValueError("Unexpected dataset host")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url, limit):
    req = Request(url, headers={"User-Agent": "Nen-catalog"})
    with build_opener(Redirect()).open(req, timeout=35) as response:
        data = response.read(limit + 1)
        if response.status != 200 or not data or len(data) > limit:
            raise ValueError("Incomplete or oversized response")
        return data


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def number(sources, host):
    matches = {int(m[1]) for s in sources if
               (m := re.fullmatch("https://" + re.escape(host) + r"/anime/([1-9]\d{0,8})/?", s))}
    return matches.pop() if len(matches) == 1 else 0


def title(text):
    return " ".join(text.split())[:300]


def link_parts(records, links):
    # A relationship can also mean a movie or a spin-off. Use only a unique,
    # earlier installment of the same show when numbering a two-part batch.
    titles = {r["id"]: r for r in records}
    pairs = []
    for key, candidates in links.items():
        current = titles.get(key)
        if not current:
            continue
        stem = current["title"].casefold().removesuffix(" part 2")
        matches = []
        for other in candidates:
            prev = titles.get(other)
            if (not prev or prev["format"] != current["format"]
                    or not 0 < prev["year"] <= current["year"] or not prev["episodes"]):
                continue
            # Steel Ball Run is one release with two AniList entries.
            if (other, key) == (190327, 210482) and prev["episodes"] == 1:
                matches.append(other)
            elif (prev["status"] == "FINISHED"
                  and prev["title"].casefold().removesuffix(" part 1") == stem):
                matches.append(other)
        if len(matches) == 1:
            pairs.append((matches[0], key))
    counts = Counter(i for pair in pairs for i in pair)
    for first, second in pairs:
        if counts[first] == counts[second] == 1:
            titles[second]["previous"] = first


def convert(data):
    lines = iter(data.splitlines())
    meta = json.loads(next(lines))
    if (meta["repository"] != f"https://github.com/{REPO}"
            or "ODbL" not in meta["license"]["name"] or "DbCL" not in meta["license"]["name"]):
        raise ValueError("Unexpected upstream source or license")
    records, links = [], {}
    for line in lines:
        row = json.loads(line)
        key = number(row["sources"], "anilist.co")
        name, fmt = title(row["title"]), row["type"]
        if not key or not name or fmt not in {"TV", "ONA", "OVA", "MOVIE", "SPECIAL"}:
            continue
        mal = number(row["sources"], "myanimelist.net")
        if fmt == "TV" and 0 < row.get("duration", {}).get("value", 0) < 900:
            fmt = "TV_SHORT"
        season = row.get("animeSeason", {})
        tags = {s.casefold() for s in row.get("tags", [])}
        genres = [g for g in GENRES if g.lower() in tags]
        aliases, seen = [], {name.casefold()}
        for alias in row.get("synonyms", []):
            s = title(alias)
            if s and s.casefold() not in seen:
                seen.add(s.casefold())
                aliases.append(s)
        if key == 190327:
            # The combined MAL record also lists the second entry's aliases.
            aliases = [name] + [s for s in aliases if not re.search(r"\b[23](nd|rd)\b", s, re.I)]
            name = "JoJo's Bizarre Adventure: Steel Ball Run - 1st Stage"
            aliases = [s for s in aliases if s.casefold() != name.casefold()]
        if key in (190327, 210482):
            aliases.insert(0, "Steel Ball Run")
        if key == 210482 or (fmt in {"TV", "ONA"} and name.casefold().endswith(" part 2")):
            links[key] = {number([url], "anilist.co") for url in row.get("relatedAnime", [])}
        picture = row.get("picture", "")
        url = urlsplit(picture)
        if url.netloc not in HOSTS or url.scheme != "https" or len(picture) > 512:
            picture = ""
        records.append(dict(
            id=key, mal=mal, title=name, aliases=aliases[:80], format=fmt,
            episodes=row.get("episodes", 0), year=season.get("year") or 0,
            season=season.get("season") or "", status=STATUS.get(row["status"], ""),
            cover=picture, genres=genres, tags=[i for i, t in enumerate(TAGS) if t.lower() in tags],
            adult=bool(RESTRICTED & tags), coverage=len(row["sources"]),
            score=round(10 * row.get("score", {}).get("arithmeticMean", 0)),
        ))
    ids = Counter(r["id"] for r in records)
    mals = Counter(r["mal"] for r in records)
    records = [r for r in records if ids[r["id"]] == 1]
    link_parts(records, links)
    records.sort(key=lambda r: (r["status"] == "NOT_YET_RELEASED", r["coverage"] < 6,
                                -r["score"], -r["year"], r["id"]))
    for r in records:
        del r["coverage"]
        if mals[r["mal"]] != 1:
            r["mal"] = 0
    if len(records) < 18000 or not {21, 269, 11757, 154587}.issubset(r["id"] for r in records):
        raise ValueError("Incomplete title index")
    fields = dict(
        version=1, date=date.fromisoformat(meta["lastUpdate"]).isoformat(),
        source=meta["repository"], original="https://github.com/manami-project/anime-offline-database",
        license=meta["license"], titles=len(records),
    )
    payload = encode(dict(**fields, tags=TAGS, entries=records))
    data = gzip.compress(payload, compresslevel=7, mtime=0)
    if len(payload) > 32 * 1024**2 or len(data) > MAX_INDEX:
        raise ValueError("Index exceeds client limits")
    return data, fields


def publish(path, data):
    with tempfile.NamedTemporaryFile(dir=".", delete=False) as tmp:
        tmp.write(data)
    pending = Path(tmp.name)
    try:
        pending.chmod(0o644)
        os.replace(pending, path)
    finally:
        pending.unlink(missing_ok=True)


def main():
    release = json.loads(fetch(f"https://api.github.com/repos/{REPO}/releases/latest", 1024**2))
    version = release["tag_name"]
    if release["draft"] or release["prerelease"] or not re.fullmatch(r"20\d\d-\d\d", version):
        raise ValueError("Invalid release")
    asset, = [a for a in release["assets"] if a["name"] == ASSET and a["state"] == "uploaded"]
    previous = json.loads(MANIFEST.read_bytes()) if MANIFEST.exists() else {}
    if (previous.get("revision") == REVISION and previous.get("upstream") == asset["digest"] and INDEX.exists()
            and hashlib.sha256(INDEX.read_bytes()).hexdigest() == previous.get("sha256")):
        return
    source = fetch(f"https://github.com/{REPO}/releases/download/{version}/{ASSET}", 16 * 1024**2)
    if len(source) != asset["size"] or "sha256:" + hashlib.sha256(source).hexdigest() != asset["digest"]:
        raise ValueError("Dataset checksum mismatch")
    with tempfile.TemporaryFile() as tmp:
        subprocess.run(["/usr/bin/zstd", "-dc", "-M128MB"], input=source,
                       stdout=tmp, check=True, timeout=60)
        if tmp.tell() > 120 * 1024**2:
            raise ValueError("Dataset too large")
        tmp.seek(0)
        data, manifest = convert(tmp.read())
    if (previous.get("date", "") > manifest["date"]
            or manifest["titles"] < previous.get("titles", 0) * 0.95):
        raise ValueError("Refusing an older or incomplete catalog")
    manifest.update(revision=REVISION, upstream=asset["digest"], bytes=len(data),
                    sha256=hashlib.sha256(data).hexdigest())
    publish(INDEX, data)
    publish(MANIFEST, encode(manifest))
    print(f"Published {manifest['titles']} titles ({len(data)} bytes), {manifest['date']}")


if __name__ == "__main__":
    main()
