"""Runs the browser listening probe (listen_probe.mjs) for one reference and returns what Edge heard (AUD1)."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from common import binary, contain  # noqa: E402

PROBE = Path(__file__).resolve().parent / "listen_probe.mjs"

#: The L16 lines a browser does not offer by itself: MediaMTX answers `audio/L16` at these rates and channels.
#: Payload types are dynamic, one per line.
L16_OFFER = [
    {"pt": 100 + i, "name": "L16", "clock": clock, "channels": ch}
    for i, (clock, ch) in enumerate([(8000, 1), (16000, 1), (32000, 1), (48000, 1), (8000, 2), (16000, 2), (32000, 2), (48000, 2)])
]


def whep_url(reference, path: str) -> str:
    """The URL a browser POSTs its offer to, and its origin, for each reference."""
    if reference.name == "mediamtx":
        return f"http://127.0.0.1:{reference.http_port}/{path}/whep"
    return f"http://127.0.0.1:{reference.api_port}/api/webrtc?src={path}"


def origin_of(reference) -> str:
    port = reference.http_port if reference.name == "mediamtx" else reference.api_port
    return f"http://127.0.0.1:{port}"


def listen(reference, path: str, seconds: float, workdir: Path, label: str, offer_codecs: list | None = None,
           timeout: float = 90.0) -> dict:
    node = binary("node")
    if node is None:
        return {"error": "node not found (set OXRTC_NODE)"}
    workdir.mkdir(parents=True, exist_ok=True)
    job = {
        "origin": origin_of(reference), "seconds": seconds,
        "viewers": [{"label": label, "url": whep_url(reference, path), "offerCodecs": offer_codecs or []}],
    }
    job_path, out_path = workdir / f"listen-{label}.job.json", workdir / f"listen-{label}.out.json"
    job_path.write_text(json.dumps(job), encoding="utf-8")
    out_path.unlink(missing_ok=True)
    proc = subprocess.Popen([node, str(PROBE), str(job_path), str(out_path)],  # noqa: S603
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    handle = contain(proc)
    try:
        text, _ = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        text, _ = proc.communicate()
        return {"error": "probe timed out", "log": text.decode("utf-8", "replace")[-400:]}
    finally:
        if handle is not None:
            handle.close()
    if not out_path.exists():
        return {"error": "probe wrote nothing", "log": text.decode("utf-8", "replace")[-400:]}
    data = json.loads(out_path.read_text(encoding="utf-8"))
    if data.get("error"):
        return {"error": data["error"]}
    return data["viewers"][0] if data.get("viewers") else {"error": "no viewer in the output"}
