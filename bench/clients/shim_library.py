"""The client library of Home Assistant's older integration (rtsp-to-webrtc 0.6.1) driving an RTSPtoWeb server (HA02L).

Usage (the interpreter is the library's venv, isolated): python -I shim_library.py <job.json> <out.json>

job.json: {server_url, stream_id, camera_url, other_url, offer, offers}. `server_url` may hold `user:password@`
(aiohttp turns it into Basic: the old integration has no other way to authenticate).

The library is the reference client: `get_adaptive_client` picks the protocol the server speaks, `offer_stream_id`
does what the integration does for each offer (list the streams, add or update, post the offer). The offer is a
real browser's (clients/make_offer.mjs); no media flows, the figure is the exchange. Written to <out.json>:
the client's class, the time of each offer, the failures (an exception of the library, truncated), and the
management path (`list_streams`, `update_stream`, `delete_stream`) with what each answered.
"""

from __future__ import annotations

import asyncio
import json
import sys
import time
from pathlib import Path

import aiohttp
from rtsp_to_webrtc.client import get_adaptive_client
from rtsp_to_webrtc.exceptions import ClientError


def percentile(values: list[float], pct: float) -> float | None:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(pct / 100 * (len(ordered) - 1) + 0.5))] if ordered else None


async def drive(job: dict) -> dict:
    out: dict = {"offers": job["offers"], "failures": [], "times_ms": [], "management": {}}
    offer = Path(job["offer"]).read_text(encoding="utf-8")
    payload = lambda url: {"name": job["stream_id"], "channels": {"0": {"name": "ch1", "url": url}}}  # noqa: E731
    async with aiohttp.ClientSession() as session:
        try:
            client = await get_adaptive_client(session, job["server_url"])
        except ClientError as err:
            out["adaptive_error"] = str(err)[:300]
            return out
        out["client"] = type(client).__name__
        for _ in range(int(job["offers"])):
            began = time.perf_counter()
            try:
                answer = await client.offer_stream_id(job["stream_id"], offer, job["camera_url"])
                if "m=video" not in answer:
                    raise ClientError("the answer holds no video section")
                out["times_ms"].append((time.perf_counter() - began) * 1000)
            except ClientError as err:
                out["failures"].append(str(err)[:200])
        out["failed"] = len(out["failures"])
        times = out["times_ms"]
        out["time_ms_mean"] = sum(times) / len(times) if times else None
        out["time_ms_p95"] = percentile(times, 95)
        out["time_ms_max"] = max(times) if times else None

        async def step(name: str, call):
            try:
                out["management"][name] = await call
            except ClientError as err:
                out["management"][name] = "ERR " + str(err)[:160]

        await step("list", client.list_streams())
        await step("update", client.update_stream(job["stream_id"], payload(job["other_url"])))
        await step("list_after_update", client.list_streams())
        await step("delete", client.delete_stream(job["stream_id"]))
        await step("list_after_delete", client.list_streams())
    return out


def main() -> int:
    job_path, out_path = sys.argv[1:3]
    job = json.loads(Path(job_path).read_text(encoding="utf-8"))
    result = asyncio.run(drive(job))
    Path(out_path).write_text(json.dumps(result, default=str), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
