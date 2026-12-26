"""A SOAP load generator for an ONVIF device (OV02): concurrency 1/16/128, an operation mix, a correctness gate.

Each worker holds one HTTP/1.1 keep-alive connection and posts SOAP requests until the time is up: GetProfiles,
GetStreamUri, GetSnapshotUri and GetDeviceInformation, in the proportions of `mix`. What it records:

- requests a second, p50 and p99 of the latency, a log-scale histogram, errors by kind (connect, timeout, reset,
  http_<status>, fault, malformed);
- a CORRECTNESS gate. Throughput of wrong answers is not throughput. Three checks run on the answers as they arrive,
  and a fourth on a sample of them:
    stream_uri_wrong          a GetStreamUri for a known profile answers an address that does not end in the profile
    unknown_token_answered    a GetStreamUri for a token that does not exist is answered with an address (go2rtc 1.9.15
                              makes one up; a device says it has no such profile)
    media2_answered_with_media1  a Media2 GetProfiles is answered with the Media1 body (go2rtc 1.9.15 does that); a fault
                              ("not supported") is an honest answer, a Media2 body is right
    zeep_rejected             onvif-zeep-async 4.3.0's strict deserializer refuses a sampled answer (clients/zeep_gate.py,
                              run with the interpreter OXRTC_ZEEP_PYTHON names; without it the gate says it did not run)

The negative checks go out once in `negative_every` requests of a worker and are counted apart: they are not part of the
throughput. Pure parts (the request builders, the answer checks, the percentile) are tested alone (tests/test_onvif.py).
"""

from __future__ import annotations

import asyncio
import json
import math
import os
import random
import re
import subprocess
import sys
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from cams import onvif_soap as soap  # noqa: E402

DEFAULT_MIX = {"GetProfiles": 3, "GetStreamUri": 4, "GetSnapshotUri": 1, "GetDeviceInformation": 2}
TIMEOUT_S = 10.0
ZEEP_PYTHON_ENV = "OXRTC_ZEEP_PYTHON"
MEDIA2_WSDL_ENV = "OXRTC_MEDIA2_WSDL"
#: ONVIF's own file; onvif-zeep-async ships Device and Media only. Fetched by the gate, and only when a Media2 answer was sampled.
MEDIA2_WSDL_URL = "https://www.onvif.org/ver20/media/wsdl/media.wsdl"
GATE = Path(__file__).resolve().parent / "zeep_gate.py"
UNKNOWN_TOKEN = "no-such-profile-bench"


@dataclass
class LoadSpec:
    base: str  # http://host:port
    concurrency: int = 1
    seconds: float = 30.0
    user: str | None = None
    password: str | None = None
    mix: dict[str, int] = field(default_factory=lambda: dict(DEFAULT_MIX))
    negative_every: int = 25
    samples_dir: Path | None = None
    samples_per_op: int = 6
    #: The address a GetStreamUri answers ends in the profile token (go2rtc and oxrtc name a stream as its profile).
    uri_ends_in_token: bool = True
    seed: int = 1


def request_body(operation: str, token: str = "") -> tuple[str, str]:
    """(service, body element) of an operation the generator sends."""
    ops = {
        "GetProfiles": ("media", "<trt:GetProfiles/>"),
        "GetStreamUri": ("media", "<trt:GetStreamUri><trt:StreamSetup><tt:Stream>RTP-Unicast</tt:Stream><tt:Transport>"
                                  f"<tt:Protocol>RTSP</tt:Protocol></tt:Transport></trt:StreamSetup><trt:ProfileToken>{token}</trt:ProfileToken></trt:GetStreamUri>"),
        "GetSnapshotUri": ("media", f"<trt:GetSnapshotUri><trt:ProfileToken>{token}</trt:ProfileToken></trt:GetSnapshotUri>"),
        "GetDeviceInformation": ("device", "<tds:GetDeviceInformation/>"),
        "GetCapabilities": ("device", "<tds:GetCapabilities><tds:Category>All</tds:Category></tds:GetCapabilities>"),
        "Media2GetProfiles": ("media2", "<tr2:GetProfiles><tr2:Type>All</tr2:Type></tr2:GetProfiles>"),
    }
    return ops[operation]


def build(operation: str, token: str, user: str | None, password: str | None) -> bytes:
    """The whole HTTP body of a request: an envelope, with a WS-Security header when a credential is given."""
    _, body = request_body(operation, token)
    header = soap.wsse_header(user, password) if user else ""
    return (soap.ENVELOPE.format(body=body).replace("<s:Body>", f"{header}<s:Body>", 1)).encode()


def percentile(values: list[float], q: float) -> float | None:
    """Nearest-rank percentile of `values` (None for none)."""
    if not values:
        return None
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, max(0, math.ceil(q * len(ordered)) - 1))]


def histogram(latencies_ms: list[float]) -> dict[str, int]:
    """Counts in power-of-two millisecond buckets (`<1`, `1-2`, `2-4`, ...): the shape of the tail."""
    out: Counter = Counter()
    for v in latencies_ms:
        if v < 1:
            out["<1"] += 1
            continue
        low = 1 << int(math.log2(v))
        out[f"{low}-{low * 2}"] += 1
    return dict(sorted(out.items(), key=lambda kv: (kv[0] != "<1", int(kv[0].split("-")[0]) if kv[0] != "<1" else 0)))


def uri_of(body: bytes) -> str | None:
    m = re.search(rb"<(?:\w+:)?Uri>([^<]*)<", body)
    return m.group(1).decode("utf-8", "replace").strip() if m else None


def check_answer(operation: str, token: str, status: int, body: bytes, uri_ends_in_token: bool = True) -> str | None:
    """The correctness failure of one answer, or None. `operation` is `negative_token` or `negative_media2` for the
    two checks that expect a refusal."""
    if operation == "negative_token":
        return "unknown_token_answered" if status == 200 and uri_of(body) else None
    if operation == "negative_media2":
        answer = soap.parse_request(body) if status == 200 else None
        return "media2_answered_with_media1" if answer and answer.service == "media" else None
    if operation == "GetStreamUri" and status == 200 and uri_ends_in_token:
        uri = uri_of(body)
        if not uri or not uri.rstrip("/").endswith(token):
            return "stream_uri_wrong"
    return None


async def read_response(reader: asyncio.StreamReader) -> tuple[int, dict[str, str], bytes]:
    head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), TIMEOUT_S)
    lines = head.decode("latin-1").split("\r\n")
    status = int(lines[0].split(" ", 2)[1])
    headers = {k.strip().lower(): v.strip() for k, _, v in (line.partition(":") for line in lines[1:] if line)}
    if "chunked" in headers.get("transfer-encoding", "").lower():
        body = b""
        while True:
            size = int((await asyncio.wait_for(reader.readline(), TIMEOUT_S)).split(b";")[0].strip() or b"0", 16)
            if size == 0:
                await reader.readline()
                break
            body += await asyncio.wait_for(reader.readexactly(size), TIMEOUT_S)
            await reader.readline()
    else:
        length = int(headers.get("content-length", "0") or 0)
        body = await asyncio.wait_for(reader.readexactly(length), TIMEOUT_S) if length else b""
    return status, headers, body


class Worker:
    """One keep-alive connection that posts until `deadline`."""

    def __init__(self, spec: LoadSpec, host: str, port: int, paths: dict[str, str], tokens: list[str], index: int,
                 stats: "Stats"):
        self.spec, self.host, self.port, self.paths, self.tokens = spec, host, port, paths, tokens
        self.stats, self.rng = stats, random.Random(spec.seed * 1000 + index)
        self.reader: asyncio.StreamReader | None = None
        self.writer: asyncio.StreamWriter | None = None

    async def post(self, path: str, payload: bytes) -> tuple[int, bytes]:
        if self.writer is None:
            self.reader, self.writer = await asyncio.wait_for(asyncio.open_connection(self.host, self.port), TIMEOUT_S)
        head = (f"POST {path} HTTP/1.1\r\nHost: {self.host}:{self.port}\r\nContent-Type: application/soap+xml; charset=utf-8\r\n"
                f"Content-Length: {len(payload)}\r\n\r\n").encode()
        self.writer.write(head + payload)
        await self.writer.drain()
        status, headers, body = await read_response(self.reader)
        if headers.get("connection", "").lower() == "close":
            self.close()
        return status, body

    def close(self) -> None:
        if self.writer is not None:
            self.writer.close()
        self.reader = self.writer = None

    async def one(self, operation: str, token: str, kind: str | None = None) -> None:
        """One request, counted: `kind` marks the negative checks, which are kept out of the throughput."""
        real = "Media2GetProfiles" if operation == "negative_media2" else "GetStreamUri" if operation == "negative_token" else operation
        service, _ = request_body(real, token)
        began = time.perf_counter()
        try:
            status, body = await self.post(self.paths[service], build(real, token, self.spec.user, self.spec.password))
        except asyncio.TimeoutError:
            self.stats.error("timeout")
            self.close()
            return
        except (OSError, asyncio.IncompleteReadError, ValueError):
            self.stats.error("reset")
            self.close()
            return
        ms = (time.perf_counter() - began) * 1000
        failure = check_answer(operation, token, status, body, self.spec.uri_ends_in_token)
        if failure:
            self.stats.wrong[failure] += 1
        if kind:
            self.stats.negative += 1
            return
        self.stats.latencies.append(ms)
        self.stats.by_op.setdefault(operation, []).append(ms)
        if status != 200:
            self.stats.error("fault" if b"Fault" in body else f"http_{status}")
        elif not body.lstrip().startswith(b"<"):
            self.stats.error("malformed")
        else:
            self.stats.ok += 1
            self.stats.sample(operation, service, body, self.spec)

    async def run(self, deadline: float) -> None:
        names, weights = zip(*self.spec.mix.items(), strict=True)
        count = 0
        while time.monotonic() < deadline:
            count += 1
            token = self.rng.choice(self.tokens)
            if self.spec.negative_every and count % self.spec.negative_every == 0:
                await self.one("negative_token", UNKNOWN_TOKEN, kind="negative")
                await self.one("negative_media2", "", kind="negative")
                continue
            await self.one(self.rng.choices(names, weights)[0], token)
        self.close()


class Stats:
    def __init__(self) -> None:
        self.latencies: list[float] = []
        self.by_op: dict[str, list[float]] = {}
        self.errors: Counter = Counter()
        self.wrong: Counter = Counter()
        self.ok = self.negative = 0
        self.saved: Counter = Counter()
        self.files: list[str] = []

    def error(self, kind: str) -> None:
        self.errors[kind] += 1

    def sample(self, operation: str, service: str, body: bytes, spec: LoadSpec) -> None:
        if spec.samples_dir is None or self.saved[operation] >= spec.samples_per_op:
            return
        self.saved[operation] += 1
        spec.samples_dir.mkdir(parents=True, exist_ok=True)
        path = spec.samples_dir / f"{service}__{operation}.{self.saved[operation]}.resp.xml"
        path.write_bytes(body)
        self.files.append(path.name)


async def discover(host: str, port: int, spec: LoadSpec) -> tuple[dict[str, str], list[str]]:
    """The service paths (from GetCapabilities) and the profile tokens (from GetProfiles) the load is aimed at."""
    stats = Stats()
    worker = Worker(spec, host, port, {"device": "/onvif/device_service", "media": "/onvif/media_service",
                                       "media2": "/onvif/media2_service"}, [], 0, stats)
    paths = dict(worker.paths)
    status, body = await worker.post(paths["device"], build("GetCapabilities", "", spec.user, spec.password))
    m = re.search(rb"Media>\s*<[^>]*XAddr>\s*https?://[^/<]+(/[^<\s]*)", body)
    if status == 200 and m:
        paths["media"] = m.group(1).decode()
    status, body = await worker.post(paths["media"], build("GetProfiles", "", spec.user, spec.password))
    worker.close()
    tokens = [t.decode() for t in re.findall(rb'Profiles[^>]*\btoken="([^"]+)"', body)]
    if status != 200 or not tokens:
        raise RuntimeError(f"the device lists no profile (GetProfiles answered {status})")
    return paths, tokens


async def load(spec: LoadSpec) -> dict:
    host, _, port = spec.base.split("://", 1)[-1].rstrip("/").rpartition(":")
    paths, tokens = await discover(host, int(port), spec)
    stats = Stats()
    began = time.monotonic()
    deadline = began + spec.seconds
    await asyncio.gather(*(Worker(spec, host, int(port), paths, tokens, i, stats).run(deadline)
                           for i in range(spec.concurrency)))
    elapsed = time.monotonic() - began
    result = {
        "concurrency": spec.concurrency, "seconds": round(elapsed, 2), "requests": len(stats.latencies), "ok": stats.ok,
        "rps": round(len(stats.latencies) / elapsed, 1) if elapsed else 0,
        "p50_ms": percentile(stats.latencies, 0.5), "p99_ms": percentile(stats.latencies, 0.99),
        "max_ms": max(stats.latencies, default=None), "histogram": histogram(stats.latencies),
        "errors": dict(stats.errors), "negative_checks": stats.negative, "wrong": dict(stats.wrong),
        "by_op": {op: {"n": len(v), "p50_ms": percentile(v, 0.5), "p99_ms": percentile(v, 0.99)} for op, v in stats.by_op.items()},
        "samples": stats.files,
    }
    return result


def zeep_gate(samples_dir: Path) -> dict:
    """Read every sampled answer with onvif-zeep-async 4.3.0's strict deserializer (a process of the interpreter that
    has it). `ran: False` and a reason when there is no such interpreter: a gate that did not run is never a pass."""
    python = os.environ.get(ZEEP_PYTHON_ENV)
    if not python or not Path(python).is_file():
        return {"ran": False, "reason": f"{ZEEP_PYTHON_ENV} names no interpreter with onvif-zeep-async 4.3.0"}
    argv = [python, str(GATE), str(samples_dir)] + [os.environ.get(MEDIA2_WSDL_ENV, MEDIA2_WSDL_URL)]
    try:
        done = subprocess.run(argv, capture_output=True, text=True, timeout=300, check=False)  # noqa: S603
        return {"ran": True, **json.loads(done.stdout.strip().splitlines()[-1])}
    except (OSError, subprocess.TimeoutExpired, ValueError, IndexError) as err:
        return {"ran": False, "reason": f"the gate failed to run: {type(err).__name__}: {err}"[:300]}


def run(spec: LoadSpec) -> dict:
    """The load, then the gate on the sampled answers: one result dict (`correctness` holds both)."""
    result = asyncio.run(load(spec))
    gate = zeep_gate(spec.samples_dir) if spec.samples_dir and result["samples"] else {"ran": False, "reason": "no answer was sampled"}
    result["zeep"] = gate
    result["correctness_failures"] = sum(result["wrong"].values()) + (gate.get("failed") or 0)
    return result


if __name__ == "__main__":
    import argparse

    ap = argparse.ArgumentParser(description="load an ONVIF device with SOAP requests")
    ap.add_argument("base")
    ap.add_argument("--concurrency", type=int, default=16)
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--user")
    ap.add_argument("--password")
    ap.add_argument("--samples", type=Path)
    ns = ap.parse_args()
    out = run(LoadSpec(ns.base, ns.concurrency, ns.seconds, ns.user, ns.password, samples_dir=ns.samples))
    print(json.dumps({k: v for k, v in out.items() if k != "histogram"}, indent=1))
