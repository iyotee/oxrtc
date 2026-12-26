"""OV02: the server as an ONVIF device under SOAP load (PLAN-F18-ONVIF.md OVD3).

For every number of streams (1, 64, 256 by default) the server is started with that many configured streams and the SOAP
load client (clients/onvif_client.py) calls `/onvif/device_service` and the Media services at 1, 16 and 128 requests in
flight, one load of `seconds` each. A cell holds the requests a second, the p50 and p99, the errors by kind, the CORRECTNESS
failures (an answer for a token that does not exist, a Media2 request answered with the Media1 body, an answer onvif-zeep-async
4.3.0's deserializer refuses: throughput of wrong answers is not throughput) and the tree's CPU and memory over the load.
`rss_growth_mb` is the resident memory after the last load against before the first: what the load left behind.

The load carries the credential the contender asks for (oxrtc's API credential doubles as its ONVIF one, go2rtc asks for none
and ignores it): a real client sends it, so the cost of checking it is part of the device's cost.
"""

from __future__ import annotations

import time

import onvif_keys
import onvif_run as shared
from clients import onvif_client
from servers.base import Camera

MANAGES_SERVER = True


def load_cell(run, server, streams: int, concurrency: int, cfg: dict) -> dict:
    """One load: `concurrency` requests in flight for `seconds`, the tree sampled over it."""
    spec = onvif_client.LoadSpec(
        f"http://127.0.0.1:{server.api_port}", concurrency, shared.seconds(run, cfg["seconds"], 3.0),
        getattr(server, "username", None) or "bench", getattr(server, "password", None) or "bench",
        uri_ends_in_token=getattr(server, "stream_uri_ends_in_token", True),
        samples_dir=run.dir / "onvif-samples" / f"s{streams}-c{concurrency}" if shared.zeep_python() else None)
    sampler = shared.tree(server.pid)
    try:
        result = onvif_client.run(spec)
    finally:
        samples = sampler.stop()
    result.pop("histogram", None)
    return {**result, **shared.window(samples, skip_s=1.0)}


def drive(run, server, record) -> None:
    cfg = onvif_keys.settings(run.data)
    base = run.cameras[0]
    sizes: dict[str, dict] = {}
    for n in cfg["streams"]:
        cams = [Camera(i, base.main_url, None) for i in range(1, int(n) + 1)]
        s = run.make_server(cams, name=f"server-{n}")
        s.start({"copy"})
        cell: dict = {"streams": int(n), "loads": {}}
        try:
            time.sleep(2.0)
            idle = shared.tree(s.pid)
            time.sleep(shared.seconds(run, 6.0, 3.0))
            cell["idle"] = shared.window(idle.stop(), skip_s=1.0)
            for c in cfg["concurrency"]:
                cell["loads"][str(c)] = load_cell(run, s, int(n), int(c), cfg)
            last = cell["loads"][str(cfg["concurrency"][-1])]
            cell["rss_growth_mb"] = None if None in (last.get("rss_mb_max"), cell["idle"].get("rss_mb")) else round(
                last["rss_mb_max"] - cell["idle"]["rss_mb"], 1)
        except Exception as err:  # noqa: BLE001 - one size failing is that size's row
            cell["problem"] = f"{type(err).__name__}: {err}"[:300]
        finally:
            s.stop()
        sizes[str(n)] = cell
        time.sleep(1.5)
    record["family"]["sizes"] = sizes
    record["family"]["zeep_gate"] = "ran" if shared.zeep_python() else f"did not run: {shared.ZEEP_PYTHON_ENV} names no interpreter"
    if all(c.get("problem") for c in sizes.values()):
        record["family"]["problem"] = "; ".join(f"{n}: {c['problem']}" for n, c in sizes.items())[:500]
