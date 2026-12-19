#!/usr/bin/env python3
"""
Download Pokémon cries from Pokémon Showdown's /audio/cries/ directory and save
them as "<OUT>/<your pokedex key>.ogg".

Stdlib only (Python 3.9+); `pip install tqdm` optionally adds a progress bar.

Scraping hygiene built in:
  * checks robots.txt (and honours Crawl-delay) before fetching anything
  * identifies itself with a descriptive User-Agent (add --contact you@example.com)
  * fetches the directory listing ONCE, then only the files it actually needs
  * strictly sequential, with a delay between every request (default 1 s)
  * retries 429/5xx with exponential backoff and honours Retry-After
  * stops the whole run on 403 / persistent 429 instead of hammering the server
  * never downloads the same cry twice (shared cries are copied locally)
  * resumable: existing output files are skipped; writes are atomic (.part -> rename)
  * validates each payload (OggS / MP3 header) so an HTML error page never becomes a cry
  * writes manifest.json describing exactly what happened to every key

Typical use:
  python fetch_cries.py keys.txt ./cries --dry-run     # see the name mapping, download nothing
  python fetch_cries.py keys.txt ./cries --only Pikachu "Mega Charizard X"
  python fetch_cries.py keys.txt ./cries --contact you@example.com
"""
from __future__ import annotations

import argparse
import http.client
import json
import os
import random
import re
import shutil
import subprocess
import sys
import time
import unicodedata
import urllib.error
import urllib.request
import urllib.robotparser
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlparse

try:  # optional: pip install tqdm
    from tqdm import tqdm
except ImportError:
    tqdm = None

HOST = "play.pokemonshowdown.com"
BASE = f"https://{HOST}/audio/cries/"
ROBOTS_URL = f"https://{HOST}/robots.txt"
MAX_AUDIO_BYTES = 5 * 1024 * 1024
MAX_LISTING_BYTES = 20 * 1024 * 1024


# --------------------------------------------------------------------------- #
# Polite HTTP
# --------------------------------------------------------------------------- #
class Blocked(Exception):
    """Server told us to go away (403, or 429 that survived all retries)."""

    def __init__(self, code: int, url: str):
        super().__init__(f"HTTP {code} from {url}")
        self.code = code
        self.url = url


class Fetcher:
    def __init__(self, user_agent: str, delay: float, timeout: float = 30.0, retries: int = 4):
        self.user_agent = user_agent
        self.delay = delay
        self.timeout = timeout
        self.retries = retries
        self._last = 0.0

    @staticmethod
    def _backoff(attempt: int, retry_after: str | None) -> float:
        if retry_after:
            try:
                return min(float(retry_after), 120.0)
            except ValueError:
                pass
        return min(2 ** attempt * 2, 60) + random.uniform(0, 1)

    def get(self, url: str, max_bytes: int = MAX_AUDIO_BYTES) -> bytes:
        for attempt in range(self.retries + 1):
            gap = self.delay - (time.monotonic() - self._last)
            if gap > 0:
                time.sleep(gap)
            req = urllib.request.Request(
                url, headers={"User-Agent": self.user_agent, "Accept": "*/*"}
            )
            try:
                with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                    data = resp.read(max_bytes + 1)
                self._last = time.monotonic()
                if len(data) > max_bytes:
                    raise ValueError(f"response exceeds {max_bytes} bytes: {url}")
                return data
            except urllib.error.HTTPError as e:
                self._last = time.monotonic()
                retryable = e.code in (429, 500, 502, 503, 504)
                if retryable and attempt < self.retries:
                    time.sleep(self._backoff(attempt, e.headers.get("Retry-After")))
                    continue
                if e.code in (403, 429):
                    raise Blocked(e.code, url) from e
                raise
            except (OSError, http.client.HTTPException):
                self._last = time.monotonic()
                if attempt == self.retries:
                    raise
                time.sleep(self._backoff(attempt, None))
        raise RuntimeError("unreachable")


def load_robots(fetcher: Fetcher) -> urllib.robotparser.RobotFileParser:
    rp = urllib.robotparser.RobotFileParser()
    try:
        text = fetcher.get(ROBOTS_URL, max_bytes=512 * 1024).decode("utf-8", "replace")
    except Blocked as e:
        if e.code == 403:  # same convention as RobotFileParser.read()
            rp.disallow_all = True
            return rp
        raise
    except urllib.error.HTTPError as e:
        if 400 <= e.code < 500:  # no robots.txt -> everything allowed
            rp.allow_all = True
            return rp
        raise
    rp.parse(text.splitlines())
    rp.modified()  # without this, can_fetch() returns False after parse()
    return rp


# --------------------------------------------------------------------------- #
# Listing
# --------------------------------------------------------------------------- #
class _Links(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.hrefs: list[str] = []

    def handle_starttag(self, tag, attrs):
        if tag == "a":
            for k, v in attrs:
                if k == "href" and v:
                    self.hrefs.append(v)


def parse_listing(html: str) -> dict[str, dict[str, str]]:
    """-> {stem: {"ogg": url, "mp3": url}}"""
    p = _Links()
    p.feed(html)
    index: dict[str, dict[str, str]] = {}
    for href in p.hrefs:
        u = urlparse(urljoin(BASE, href))
        if u.netloc != HOST or not u.path.startswith("/audio/cries/"):
            continue
        name = u.path.rsplit("/", 1)[-1]
        stem, _, ext = name.rpartition(".")
        if stem and ext in ("ogg", "mp3"):
            index.setdefault(stem, {})[ext] = BASE + name
    return index


# --------------------------------------------------------------------------- #
# Key -> Showdown stem
# --------------------------------------------------------------------------- #
REGIONS = {"alolan": "alola", "galarian": "galar", "hisuian": "hisui", "paldean": "paldea"}
NOISE = {"forme", "form", "style", "size", "mode", "cloak", "breed", "plumage",
         "face", "mask", "sea", "segment", "family", "of"}
GENDER = {"female": "f", "male": "m"}


def tokenize(key: str) -> list[str]:
    s = key.replace("\ufffd", "e")  # mangled "é" in Flabébé
    s = unicodedata.normalize("NFKD", s)
    s = "".join(c for c in s if not unicodedata.combining(c)).lower()
    toks = ["".join(ch for ch in t if ch.isalnum()) for t in re.split(r"[\s\-]+", s)]
    return [t for t in toks if t]


def form_variants(forms: list[str]) -> list[str]:
    cleaned = [f for f in forms if f not in NOISE]
    out: list[str] = []

    def add(v: str) -> None:
        if v and v not in out:
            out.append(v)

    add("".join(cleaned))
    add("".join(GENDER.get(f, f) for f in cleaned))
    add("".join(forms))
    if cleaned:
        add(cleaned[0])
    return out


def candidate_stems(key: str, bases: set[str]) -> list[str]:
    """Showdown stems to try, most specific first."""
    toks = tokenize(key)
    region = None
    specials: list[str] = []
    while toks and toks[0] in ("gigantamax", "mega", "primal", *REGIONS):
        t = toks.pop(0)
        if t in REGIONS:
            region = REGIONS[t]
        elif t == "gigantamax":
            specials = ["gmax"]
        elif t == "primal":
            specials = ["primal"]
        else:
            specials = ["mega"]
    if specials == ["mega"] and len(toks) > 1 and toks[-1] in ("x", "y", "z"):
        specials = ["mega" + toks.pop(), "mega"]  # megax, then plain mega

    # species vs. form: longest leading run of tokens that is a known species
    split = None
    for i in range(len(toks), 0, -1):
        if "".join(toks[:i]) in bases:
            split = ("".join(toks[:i]), toks[i:])
            break
    if split is None and len(toks) > 1 and toks[-1] in bases:  # "White Kyurem", "Heat Rotom"
        split = (toks[-1], toks[:-1])
    if split is None:
        return []
    base, forms = split

    tag_sets: list[tuple[str, ...]] = []
    for s in specials or [None]:
        tag_sets.append(tuple(x for x in (region, s) if x))
    if region:
        tag_sets.append((region,))
    tag_sets.append(())

    ladder: list[str] = []
    for tags in tag_sets:
        for f in [*form_variants(forms), None]:
            stem = "-".join([base, *tags, *([f] if f else [])])
            if stem not in ladder:
                ladder.append(stem)
    return ladder


# --------------------------------------------------------------------------- #
# Files
# --------------------------------------------------------------------------- #
def safe_name(key: str) -> str:
    return re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", key)


def looks_like(data: bytes, ext: str) -> bool:
    if ext == "ogg":
        return data[:4] == b"OggS"
    return data[:3] == b"ID3" or (len(data) > 1 and data[0] == 0xFF and data[1] & 0xE0 == 0xE0)


def write_atomic(dest: Path, data: bytes) -> None:
    tmp = dest.with_name(dest.name + ".part")
    tmp.write_bytes(data)
    os.replace(tmp, dest)


def transcode_to_ogg(mp3: bytes, dest: Path) -> None:
    src = dest.with_name(dest.name + ".src.mp3")
    part = dest.with_name(dest.name + ".part")
    try:
        src.write_bytes(mp3)
        subprocess.run(
            ["ffmpeg", "-y", "-loglevel", "error", "-i", str(src), "-vn",
             "-c:a", "libvorbis", "-q:a", "4", "-f", "ogg", str(part)],
            check=True, capture_output=True,
        )
        os.replace(part, dest)
    finally:
        src.unlink(missing_ok=True)
        part.unlink(missing_ok=True)


def load_keys(path: Path) -> list[str]:
    text = path.read_text(encoding="utf-8", errors="replace")
    if path.suffix.lower() == ".json":
        obj = json.loads(text)
        keys = list(obj.keys()) if isinstance(obj, dict) else [str(k) for k in obj]
    else:
        keys = text.splitlines()
    seen: dict[str, None] = {}
    for k in keys:
        k = k.strip()
        if k:
            seen.setdefault(k, None)
    return list(seen)


# --------------------------------------------------------------------------- #
def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Download Showdown cries named after your pokedex keys.")
    ap.add_argument("keys", type=Path, help="keys file: one per line (.txt) or a .json object/array")
    ap.add_argument("out", type=Path, help="output root folder")
    ap.add_argument("--only", nargs="+", metavar="KEY", help="only process these keys (handy for a trial run)")
    ap.add_argument("--delay", type=float, default=1.0, help="seconds between requests (default 1.0, min 0.5)")
    ap.add_argument("--contact", default="", help="email/URL appended to the User-Agent")
    ap.add_argument("--mp3", choices=("skip", "keep", "transcode"), default="skip",
                    help="when Showdown has no .ogg for a cry (mostly gen 8+ and newer megas): "
                         "skip it (default), keep the .mp3, or transcode to .ogg with ffmpeg")
    ap.add_argument("--strict", action="store_true",
                    help="no shared-cry fallback (e.g. Gigantamax/Alolan forms will NOT reuse the base cry)")
    ap.add_argument("--force", action="store_true", help="re-download files that already exist")
    ap.add_argument("--dry-run", action="store_true", help="resolve names and report; download nothing")
    ap.add_argument("--listing-html", type=Path,
                    help="use a saved copy of the directory listing instead of fetching it")
    args = ap.parse_args(argv)

    if args.mp3 == "transcode" and not shutil.which("ffmpeg"):
        ap.error("--mp3 transcode needs ffmpeg on PATH")

    ua = "pokedex-cry-fetcher/1.0 (personal offline use" + (f"; {args.contact}" if args.contact else "") + ")"
    fetcher = Fetcher(ua, max(args.delay, 0.5))

    keys = load_keys(args.keys)
    if args.only:
        wanted = set(args.only)
        keys = [k for k in keys if k in wanted]
        for k in wanted - set(keys):
            print(f"warning: --only key not in keys file: {k!r}", file=sys.stderr)
    for k in keys:
        if "\ufffd" in k:
            print(f"warning: key {k!r} contains a mangled character (check the file's encoding); "
                  "output filename will contain it verbatim", file=sys.stderr)

    # ---- robots.txt + listing -------------------------------------------------
    rp = None
    if not (args.dry_run and args.listing_html):
        rp = load_robots(fetcher)
        crawl_delay = rp.crawl_delay(ua)
        if crawl_delay:
            fetcher.delay = max(fetcher.delay, float(crawl_delay))
            print(f"robots.txt Crawl-delay honoured: {fetcher.delay}s between requests")
    if args.listing_html:
        html = args.listing_html.read_text(encoding="utf-8", errors="replace")
    else:
        assert rp is not None
        if not rp.can_fetch(ua, BASE):
            print("robots.txt disallows the cries directory for this User-Agent; aborting.", file=sys.stderr)
            return 1
        html = fetcher.get(BASE, max_bytes=MAX_LISTING_BYTES).decode("utf-8", "replace")

    index = parse_listing(html)
    if not index:
        print("no .ogg/.mp3 links found in the listing; aborting.", file=sys.stderr)
        return 1
    bases = {s.split("-")[0] for s in index}
    n_ogg = sum("ogg" in v for v in index.values())
    print(f"listing: {len(index)} cries ({n_ogg} with .ogg)")

    # ---- plan -----------------------------------------------------------------
    plan: list[dict] = []
    for key in keys:
        e: dict = {"key": key, "status": "pending"}
        ladder = candidate_stems(key, bases)
        if args.strict:
            ladder = ladder[:1]
        hit = next(((i, s) for i, s in enumerate(ladder) if s in index), None)
        if hit is None:
            e["status"] = "not_found"
        else:
            rank, stem = hit
            fmts = index[stem]
            e.update(stem=stem, match="exact" if rank == 0 else "shared")
            if "ogg" in fmts:
                e.update(src_ext="ogg", out_ext="ogg", src_url=fmts["ogg"])
            elif args.mp3 != "skip" and "mp3" in fmts:
                e.update(src_ext="mp3", out_ext="ogg" if args.mp3 == "transcode" else "mp3",
                         src_url=fmts["mp3"])
            else:
                e["status"] = "no_ogg"
            if "out_ext" in e:
                e["file"] = f"{safe_name(key)}.{e['out_ext']}"
        plan.append(e)

    if args.dry_run:
        for e in plan:
            print(f"{e['key']!r:44} -> {e.get('stem', '-'):28} {e.get('match', ''):7} {e['status']}")
        summarize(plan)
        return 0

    # ---- download -------------------------------------------------------------
    args.out.mkdir(parents=True, exist_ok=True)
    produced: dict[tuple[str, str], Path] = {}
    aborted = False

    def log(msg: str, err: bool = False) -> None:
        # tqdm.write keeps log lines from tearing the progress bar
        stream = sys.stderr if err else sys.stdout
        (tqdm.write(msg, file=stream) if tqdm else print(msg, file=stream))

    bar = tqdm(plan, unit="cry", dynamic_ncols=True) if tqdm else None
    try:
        for i, e in enumerate(bar or plan, 1):
            if bar is not None:
                bar.set_postfix_str(e["key"][:30], refresh=False)
            label = f"[{i}/{len(plan)}] {e['key']}"
            if e["status"] != "pending":
                log(f"{label}: {e['status']}")
                continue
            dest = args.out / e["file"]
            pk = (e["stem"], e["out_ext"])
            if dest.exists() and dest.stat().st_size > 0 and not args.force:
                produced.setdefault(pk, dest)
                e["status"] = "exists"
                log(f"{label}: exists")
                continue
            if pk in produced and produced[pk].exists():
                shutil.copyfile(produced[pk], dest)
                e["status"] = "copied"
                log(f"{label}: copied from {produced[pk].name} (shared cry)")
                continue
            if rp is not None and not rp.can_fetch(ua, e["src_url"]):
                e["status"] = "robots_disallowed"
                log(f"{label}: disallowed by robots.txt")
                continue
            try:
                data = fetcher.get(e["src_url"])
                if not looks_like(data, e["src_ext"]):
                    raise ValueError("payload is not valid " + e["src_ext"])
                if e["src_ext"] == e["out_ext"]:
                    write_atomic(dest, data)
                else:
                    transcode_to_ogg(data, dest)
            except Blocked as b:
                e["status"], e["error"] = "failed", str(b)
                log(f"{label}: {b} -- stopping; try again later or raise --delay", err=True)
                aborted = True
                break
            except (OSError, ValueError, http.client.HTTPException, subprocess.SubprocessError) as err:
                e["status"], e["error"] = "failed", f"{type(err).__name__}: {err}"
                log(f"{label}: FAILED ({e['error']})")
                continue
            produced[pk] = dest
            e["status"] = "downloaded"
            tag = "" if e["match"] == "exact" else f"  (shared cry: {e['stem']})"
            log(f"{label}: {dest.name}{tag}")
    except KeyboardInterrupt:
        log("interrupted; progress is saved, re-run to resume.", err=True)
        aborted = True
    finally:
        if bar is not None:
            bar.close()
        (args.out / "manifest.json").write_text(
            json.dumps(plan, indent=2, ensure_ascii=False), encoding="utf-8")

    summarize(plan)
    print(f"manifest: {args.out / 'manifest.json'}")
    return 2 if aborted else 0


def summarize(plan: list[dict]) -> None:
    counts: dict[str, int] = {}
    for e in plan:
        counts[e["status"]] = counts.get(e["status"], 0) + 1
    print("\nsummary: " + ", ".join(f"{k}={v}" for k, v in sorted(counts.items())))
    for status, blurb in (("not_found", "no matching cry on Showdown"),
                          ("no_ogg", "cry exists but only as .mp3 (see --mp3)")):
        names = [e["key"] for e in plan if e["status"] == status]
        if names:
            shown = ", ".join(names[:25]) + (f", ... (+{len(names) - 25})" if len(names) > 25 else "")
            print(f"{status} ({blurb}): {shown}")


if __name__ == "__main__":
    sys.exit(main())