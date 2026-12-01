"""A hundred HLS readers without a browser (H03): playlists and segments, as a plain player fetches them.

Each reader is a thread: the master playlist (when the server hands one out: go2rtc's and oxrtc's do, with
a session of its own for the reader), its media playlist, the init segment of an fMP4 stream, and every
segment that appears, polled twice a second. No parts and no blocking reload: a reader of a plain HLS
server. What it records is what the server delivered - requests, segments, bytes, errors - and the time to
its first segment; the server's CPU and memory come from the sampler, not from here.

The playlist parser is the one thing worth testing alone (tests/test_hls_readers.py): relative addresses,
the init segment (EXT-X-MAP), the media sequence, the segments a reader has not fetched yet.
"""

from __future__ import annotations

import http.cookiejar
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from urllib.parse import urljoin

#: A reader gives a request this long.
REQUEST_TIMEOUT_S = 10.0
#: A reader asks again for a first playlist the server answered 404/502/503 (the stream starting) this long.
START_RETRY_S = 15.0
START_RETRY_EVERY_S = 0.25
#: How often a reader reloads the media playlist.
POLL_S = 0.5
#: The most segments a reader remembers it fetched (a window slides: older names are never asked again).
MAX_SEEN = 4096
#: The most bytes of one answer a reader reads (a segment is a few hundred KiB).
MAX_BODY = 64 * 1024 * 1024


@dataclass
class Playlist:
    """What a reader needs of a playlist."""

    variants: list[str] = field(default_factory=list)  # a master playlist's media playlists
    segments: list[tuple[int, str]] = field(default_factory=list)  # (media sequence, address) of complete segments
    init: str | None = None  # EXT-X-MAP's address
    target_s: float = 1.0
    endlist: bool = False


def parse(text: str, base: str) -> Playlist:
    """A master or media playlist; addresses are made absolute against `base`. Unknown tags are skipped."""
    out = Playlist()
    sequence = 0
    next_is_variant = False
    pending_segment = False
    gap = False
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        if line.startswith("#EXT-X-STREAM-INF"):
            next_is_variant = True
        elif line.startswith("#EXT-X-MEDIA-SEQUENCE:"):
            sequence = _int(line.split(":", 1)[1], 0)
        elif line.startswith("#EXT-X-TARGETDURATION:"):
            out.target_s = max(0.1, _float(line.split(":", 1)[1], 1.0))
        elif line.startswith("#EXT-X-MAP:"):
            uri = _attribute(line, "URI")
            if uri:
                out.init = urljoin(base, uri)
        elif line.startswith("#EXTINF:"):
            pending_segment = True
        elif line.startswith("#EXT-X-GAP"):
            gap = True  # the next segment is a placeholder (MediaMTX's gap.mp4): a player skips it
        elif line.startswith("#EXT-X-ENDLIST"):
            out.endlist = True
        elif line.startswith("#"):
            continue
        elif next_is_variant:
            out.variants.append(urljoin(base, line))
            next_is_variant = False
        elif pending_segment:
            if not gap:
                out.segments.append((sequence, urljoin(base, line)))
            sequence += 1
            pending_segment = gap = False
    return out


def _int(text: str, default: int) -> int:
    try:
        return int(text.strip())
    except ValueError:
        return default


def _float(text: str, default: float) -> float:
    try:
        return float(text.strip())
    except ValueError:
        return default


def _attribute(line: str, name: str) -> str | None:
    """`NAME="value"` of a tag's attribute list (a quoted value may hold commas)."""
    key = f'{name}="'
    start = line.find(key)
    if start < 0:
        return None
    end = line.find('"', start + len(key))
    return line[start + len(key):end] if end > 0 else None


def fresh(playlist: Playlist, seen: set[str]) -> list[str]:
    """The segments of `playlist` not fetched yet, oldest first."""
    return [uri for _, uri in playlist.segments if uri not in seen]


@dataclass
class ReaderResult:
    index: int
    first_segment_ms: float | None = None
    playlists: int = 0
    segments: int = 0
    bytes: int = 0
    errors: list[str] = field(default_factory=list)
    status: str = "ok"
    retries: int = 0  # first-playlist requests answered 404/502/503 while the stream started

    def as_dict(self) -> dict:
        return {"index": self.index, "first_segment_ms": self.first_segment_ms, "playlists": self.playlists,
                "segments": self.segments, "bytes": self.bytes, "errors": self.errors[:5], "status": self.status,
                "retries": self.retries}


def opener() -> urllib.request.OpenerDirector:
    """A reader's HTTP client, keeping cookies as a player does: MediaMTX's HLS answers a request without its
    cookie with a redirect (cookieCheck) and then a 401, and sets its session cookie Secure even over http."""
    policy = http.cookiejar.DefaultCookiePolicy(secure_protocols=("https", "wss", "http"))
    return urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar(policy)))


class HlsReader(threading.Thread):
    """One reader: opens `url` (with `headers`), follows it for `seconds`."""

    def __init__(self, index: int, url: str, headers: dict[str, str], seconds: float, start_at: float):
        super().__init__(name=f"hls-reader-{index}", daemon=True)
        self.result = ReaderResult(index)
        self.url, self.headers, self.seconds, self.start_at = url, headers, seconds, start_at
        self.opener = opener()
        self.last_url = url

    def fetch(self, url: str) -> bytes:
        self.last_url = url
        req = urllib.request.Request(url, headers=self.headers)
        with self.opener.open(req, timeout=REQUEST_TIMEOUT_S) as resp:  # noqa: S310 - loopback
            return resp.read(MAX_BODY)

    def first_playlist(self) -> bytes:
        """The first playlist, asked again while the server is starting the stream (a player's behaviour: a
        stream started on demand answers 404 or 503 until its source is up; hls.js retries a manifest)."""
        give_up = time.monotonic() + START_RETRY_S
        while True:
            try:
                return self.fetch(self.url)
            except urllib.error.HTTPError as err:
                if err.code not in (404, 502, 503) or time.monotonic() > give_up:
                    raise
                self.result.retries += 1
                time.sleep(START_RETRY_EVERY_S)

    def run(self) -> None:
        delay = self.start_at - time.monotonic()
        if delay > 0:
            time.sleep(delay)
        began = time.monotonic()
        deadline = began + self.seconds
        seen: set[str] = set()
        media = self.url
        init_done = False
        try:
            top = parse(self.first_playlist().decode("utf-8", "replace"), self.url)
            self.result.playlists += 1
            media = top.variants[0] if top.variants else self.url
            playlist: Playlist | None = None if top.variants else top
            while time.monotonic() < deadline:
                if playlist is None:
                    playlist = parse(self.fetch(media).decode("utf-8", "replace"), media)
                    self.result.playlists += 1
                if playlist.init and not init_done:
                    self.result.bytes += len(self.fetch(playlist.init))
                    init_done = True
                for uri in fresh(playlist, seen):
                    body = self.fetch(uri)
                    seen.add(uri)
                    if len(seen) > MAX_SEEN:
                        seen.clear()
                    self.result.segments += 1
                    self.result.bytes += len(body)
                    if self.result.first_segment_ms is None:
                        self.result.first_segment_ms = (time.monotonic() - began) * 1000
                if playlist.endlist:
                    break
                playlist = None
                time.sleep(POLL_S)
        except (urllib.error.URLError, OSError, ValueError) as err:
            self.result.status = "error"
            self.result.errors.append(f"{type(err).__name__}: {err} ({self.last_url.rsplit('/', 1)[-1]})"[:200])


def run_readers(url: str, headers: dict[str, str], count: int, seconds: float, ramp_s: float = 2.0) -> list[dict]:
    """`count` readers of `url`, their starts spread over `ramp_s`; their results when all have ended."""
    now = time.monotonic()
    readers = [HlsReader(i, url, headers, seconds, now + ramp_s * i / max(1, count)) for i in range(count)]
    for r in readers:
        r.start()
    for r in readers:
        r.join(timeout=seconds + ramp_s + 3 * REQUEST_TIMEOUT_S)
    return [r.result.as_dict() for r in readers]
