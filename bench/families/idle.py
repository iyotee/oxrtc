"""O02: memory with 0, 10 and 100 configured idle streams.

The server is started with N streams, each the synthetic camera's main stream (no substream, nothing
transcoded), left alone for `settle_s`, then its tree is sampled for `seconds`: nothing reads any stream, so
what is measured is the cost of knowing them. One start a size, the sizes in the order given; the figures are
the window's mean RSS and (where the OS gives it) private bytes, the threads and handles.
"""

from __future__ import annotations

import time

from sample import TreeSampler, summarize
from servers.base import Camera

MANAGES_SERVER = True


def drive(run, server, record) -> None:
    fam = run.fam
    base = run.cameras[0]
    sizes = {}
    for n in fam.get("streams", [0, 10, 100]):
        cams = [Camera(i, base.main_url, None) for i in range(1, int(n) + 1)]
        s = run.make_server(cams, name=f"server-{n}")
        s.start({"copy"})
        try:
            time.sleep(float(fam.get("settle_s", 6)))
            sampler = TreeSampler(s.pid).start()
            time.sleep(float(fam.get("seconds", 10)))
            samples = sampler.stop()
        finally:
            s.stop()
        summary = summarize(samples, skip_s=1.0)
        sizes[str(n)] = {"streams": int(n), "rss_mb": summary.get("rss_mb_mean"), "private_mb": summary.get("private_mb_mean"),
                         "threads_max": summary.get("threads_max"), "handles_max": summary.get("handles_max"),
                         "cpu_pct_core": summary.get("cpu_pct_core_mean")}
        time.sleep(float(fam.get("pause_s", 1.5)))
    record["family"]["sizes"] = sizes
    if not any(v["rss_mb"] for v in sizes.values()):
        record["family"]["problem"] = "no memory sample"
