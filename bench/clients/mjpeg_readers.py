"""Motion JPEG readers without a browser (J01): stream.mjpeg held open by 1, 5 or 10 readers.

A reader opens the multipart stream, cuts it into pictures, and counts them and their bytes; the time to
its first picture is from the request to the first complete JPEG (Start of Image to End of Image).
A body that ends at once or answers no picture is a reader with no picture: go2rtc answers a stream whose
source is not Motion JPEG an empty body unless FFmpeg makes the pictures (docs/API.md), and a row says so.

The pictures a second leave out the join (D61's rule for a packet reader: a rate is what arrived in a window
of wall clock): a server that holds the camera's last group of pictures sends it at once to a new reader, up to
a second of pictures that are not the stream's pace.
"""

from __future__ import annotations

import http.client
import threading
import time
from dataclasses import dataclass, field
from urllib.parse import urlsplit

SOI = b"\xff\xd8"
EOI = b"\xff\xd9"
#: The most a reader keeps of a picture being assembled (a 4K JPEG is a few MiB).
MAX_PICTURE = 32 * 1024 * 1024
CHUNK = 64 * 1024
#: The pictures of the first seconds after the first one are not in the rate: they hold what a server sends a new reader at once.
SETTLE_S = 3.0


class PictureCutter:
    """Cuts a multipart/x-mixed-replace body into JPEG pictures, whatever its headers say.

    Parts are found by their Start of Image and End of Image markers; a JPEG's entropy-coded data never holds
    FF D9 unescaped (a data FF is followed by 00), and a marker FF D8 inside a picture only opens the thumbnail
    of its EXIF segment, which the cutter skips by reading the picture to the End of Image that is not
    inside a segment. The headers of each part (--frame, Content-Type, Content-Length) are skipped as bytes
    outside any picture.
    """

    def __init__(self) -> None:
        self.buffer = bytearray()
        self.pictures = 0
        self.bytes = 0
        self.overflow = False

    def feed(self, data: bytes) -> list[int]:
        """Feed bytes; the sizes of the pictures that are complete now."""
        self.buffer += data
        sizes: list[int] = []
        while True:
            start = self.buffer.find(SOI)
            if start < 0:
                del self.buffer[:max(0, len(self.buffer) - 1)]  # a marker may be split between two chunks
                break
            end = self._end_of(start)
            if end < 0:
                if len(self.buffer) - start > MAX_PICTURE:
                    self.overflow = True
                    self.buffer.clear()
                else:
                    del self.buffer[:start]
                break
            size = end - start
            self.pictures += 1
            self.bytes += size
            sizes.append(size)
            del self.buffer[:end]
        return sizes

    def _end_of(self, start: int) -> int:
        """The offset just past the End of Image of the picture at `start`, or -1 when it is not all here."""
        buf = self.buffer
        i = start + 2
        while True:
            i = buf.find(b"\xff", i)  # entropy-coded data holds no marker before the next FF
            if i < 0 or i + 1 >= len(buf):
                return -1
            marker = buf[i + 1]
            if marker == 0xD9:
                return i + 2
            if marker == 0xFF:
                i += 1  # fill byte
            elif marker == 0x00 or marker == 0x01 or 0xD0 <= marker <= 0xD7:
                i += 2  # a stuffed FF, a temporary marker, a restart: no length
            else:
                if i + 3 >= len(buf):
                    return -1
                i += 2 + ((buf[i + 2] << 8) | buf[i + 3])  # a segment: marker, length (itself included), data


@dataclass
class MjpegResult:
    index: int
    status: int = 0
    first_picture_ms: float | None = None
    pictures: int = 0
    bytes: int = 0
    settled: int = 0  # pictures that arrived after SETTLE_S, over `seconds`
    seconds: float = 0.0
    error: str | None = None
    content_type: str = ""

    def as_dict(self) -> dict:
        per_s = round(self.settled / self.seconds, 3) if self.seconds > 0 else None
        return {"index": self.index, "status": self.status, "first_picture_ms": self.first_picture_ms,
                "pictures": self.pictures, "bytes": self.bytes, "pictures_per_s": per_s,
                "error": self.error, "content_type": self.content_type}


class MjpegReader(threading.Thread):
    def __init__(self, index: int, url: str, headers: dict[str, str], seconds: float):
        super().__init__(name=f"mjpeg-reader-{index}", daemon=True)
        self.result = MjpegResult(index)
        self.url, self.headers, self.seconds = url, headers, seconds

    def run(self) -> None:
        parts = urlsplit(self.url)
        began = time.monotonic()
        conn = http.client.HTTPConnection(parts.hostname, parts.port, timeout=10)
        cutter = PictureCutter()
        try:
            conn.request("GET", parts.path + (f"?{parts.query}" if parts.query else ""), headers=self.headers)
            resp = conn.getresponse()
            self.result.status = resp.status
            self.result.content_type = resp.getheader("Content-Type") or ""
            first_at = None
            settled = 0
            while time.monotonic() - began < self.seconds:
                chunk = resp.read1(CHUNK)
                if not chunk:
                    break
                for _ in cutter.feed(chunk):
                    if first_at is None:
                        first_at = time.monotonic()
                        self.result.first_picture_ms = (first_at - began) * 1000
                    elif time.monotonic() - first_at > SETTLE_S:
                        settled += 1
            self.result.pictures, self.result.bytes = cutter.pictures, cutter.bytes
            window = (time.monotonic() - first_at - SETTLE_S) if first_at else 0.0
            if window > 0:
                self.result.settled, self.result.seconds = settled, window
        except (OSError, http.client.HTTPException) as err:
            self.result.error = f"{type(err).__name__}: {err}"[:200]
            self.result.pictures, self.result.bytes = cutter.pictures, cutter.bytes
        finally:
            conn.close()


def run_readers(url: str, headers: dict[str, str], count: int, seconds: float) -> list[dict]:
    readers = [MjpegReader(i, url, headers, seconds) for i in range(count)]
    for r in readers:
        r.start()
    for r in readers:
        r.join(timeout=seconds + 20)
    return [r.result.as_dict() for r in readers]
