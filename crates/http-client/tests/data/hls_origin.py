"""Starts the bench's HLS origin (bench/hls_src/origin.py) on ROOT with the faults the HSEN1 test needs, prints its
URL and serves until it is killed: /private/* needs Digest u:p, /cookie/* sets a cookie and the request log is ROOT/origin.log."""
import sys
import time
from pathlib import Path

bench = Path(__file__).resolve().parents[4] / "bench"
sys.path.insert(0, str(bench))
from hls_src.origin import Origin, Rule  # noqa: E402

origin = Origin(
    root=Path(sys.argv[1]),
    log_path=Path(sys.argv[1]) / "origin.log",
    rules=[Rule(match="/private/*", auth=("digest", "u", "p")), Rule(match="/cookie/*", cookie="sig=abc; Path=/")],
).start()
print(origin.url, flush=True)
while True:
    time.sleep(3600)
