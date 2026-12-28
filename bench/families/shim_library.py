"""HA02L: the rtsp-to-webrtc library (Home Assistant's older integration) drives the RTSPtoWeb shim, 50 offers in a row.

The server starts with NO stream. A real browser's offer is made once (clients/make_offer.mjs), then the library
(a venv of its own, run with `python -I`: OXRTC_SHIM_PYTHON names its interpreter) makes `get_adaptive_client` and
50 `offer_stream_id` calls on one event loop (clients/shim_library.py). Recorded: the client it picked, the failures
(an exception of the library), each offer's time, and the management path (`list_streams`, `update_stream`,
`delete_stream`) that only a shim that lists its streams can take; the server tree's CPU and RSS over the run.
"""

from __future__ import annotations

import json
import os
import subprocess
import time
from pathlib import Path

import shim_keys
from common import binary
from sample import TreeSampler, summarize

MANAGES_SERVER = True
CLIENTS = Path(__file__).resolve().parent.parent / "clients"
PYTHON_ENV = "OXRTC_SHIM_PYTHON"
#: The longest the library's 50 offers or the browser's offer may take.
LIMIT_S = 240.0


def library_python() -> str | None:
    """The interpreter of the venv that holds rtsp-to-webrtc 0.6.1, or None when it is not installed."""
    given = os.environ.get(PYTHON_ENV)
    return given if given and Path(given).is_file() else None


def make_offer(workdir: Path) -> Path:
    """A real browser's offer (headless Edge), written to `workdir`; raises when the browser makes none."""
    node = binary("node")
    out = workdir / "offer.sdp"
    done = subprocess.run([node, str(CLIENTS / "make_offer.mjs"), str(out)], capture_output=True, text=True,
                          timeout=90, check=False)  # noqa: S603
    if not out.is_file() or done.returncode != 0:
        raise RuntimeError(f"the browser made no offer: {(done.stdout + done.stderr)[-300:]}")
    return out


def server_url(server) -> str:
    """The server's API address; a credential goes in the URL, which is how the library takes one."""
    if server.username:
        return f"http://{server.username}:{server.password}@127.0.0.1:{server.api_port}"
    return f"http://127.0.0.1:{server.api_port}"


def drive(run, server, record) -> None:
    fam = run.fam
    python = library_python()
    if python is None:
        record["family"]["problem"] = (f"the rtsp-to-webrtc library is not installed: {PYTHON_ENV} names the python of a venv "
                                       "with rtsp-to-webrtc==0.6.1 (pip install rtsp-to-webrtc==0.6.1)")
        return
    workdir = run.dir / "shim"
    workdir.mkdir(parents=True, exist_ok=True)
    offer = make_offer(workdir)
    camera = run.cameras[0].main_url
    s = run.make_server([], name="server")
    s.start({"copy"})
    try:
        if not shim_keys.wait_ready(s):
            record["family"]["problem"] = f"{s.name}'s RTSPtoWeb routes did not answer within {shim_keys.READY_S:.0f} s"
            return
        sampler = TreeSampler(s.pid).start()
        job = {"server_url": server_url(s), "stream_id": "ha_cam1", "camera_url": camera,
               "other_url": camera + "?other=1", "offer": str(offer), "offers": int(fam.get("offers", 50))}
        job_path, out_path = workdir / "job.json", workdir / "library.json"
        job_path.write_text(json.dumps(job), encoding="utf-8")
        began = time.time()
        done = subprocess.run([python, "-I", str(CLIENTS / "shim_library.py"), str(job_path), str(out_path)],  # noqa: S603
                              capture_output=True, text=True, timeout=LIMIT_S, check=False)
        ended = time.time()
        time.sleep(1.0)
        samples = sampler.stop()
        job_path.unlink(missing_ok=True)  # it holds the credential
    finally:
        s.stop()
    try:
        got = json.loads(out_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        record["family"]["problem"] = f"the library script wrote no answer: {(done.stdout + done.stderr)[-300:]}"
        return
    summary = summarize(samples, skip_s=0.0)
    record["family"].update({"library": got, "seconds": round(ended - began, 2),
                             "cpu_pct_core": summary.get("cpu_pct_core_mean"), "rss_mb": summary.get("rss_mb_mean"),
                             "rss_mb_max": summary.get("rss_mb_max")})
    if got.get("adaptive_error"):
        record["family"]["problem"] = f"the library found no server: {got['adaptive_error']}"
    elif not got.get("times_ms"):
        record["family"]["problem"] = f"no offer was answered: {got.get('failures', [''])[0]}"
