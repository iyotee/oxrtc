"""The web hook engine under an event storm with hostile receivers, sampled and judged (F23 HKD3).

    cargo build --release -p oxrtc-hooks --example hostile_drive
    python bench/hooks/storm.py --drive <target>/release/examples/hostile_drive --seconds 300

It starts `hostile_sink.py` (every mode, `ok` is the control), runs the engine against them with the default
limits at `--rate` events a second, samples the process's memory, handles and threads every `--sample`
seconds, and fails when anything grows, a queue passes its bound, a warning comes more often than once a
minute per endpoint and kind, a planted secret shows in any output, or the shutdown is late.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import psutil

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from hooks import hostile_sink  # noqa: E402
from soak import slope_per_hour  # noqa: E402

#: Planted in the address, the header and the signing secret: none may come out.
SECRETS = {
    "path": "PLANTED-PATH-TOKEN",
    "query": "PLANTED-QUERY-CREDENTIAL",
    "header": "Bearer PLANTED-HEADER-VALUE",
    "signing": "PLANTED-SIGNING-SECRET-0123456789",
}
#: The endpoint limits the drive runs with (the defaults of `hooks.endpoints.<name>`).
QUEUE, CONCURRENCY, RATE, FLUSH_MS = 256, 4, 50, 2000
RSS_MB, RSS_SHARE, HANDLES, THREADS = 10.0, 0.10, 20, 4


def url_for(mode: str, port: int) -> str:
    scheme = "https" if mode == "junk" else "http"
    return f"{scheme}://127.0.0.1:{port}/hook/{SECRETS['path']}?token={SECRETS['query']}"


def check(name: str, ok: bool, detail: str) -> dict:
    return {"name": name, "ok": bool(ok), "detail": detail}


def flat_checks(samples: list[dict], seconds: float) -> list[dict]:
    """Memory, handles and threads of the last third against the middle third: the first is the warm-up,
    where queues and the delivery ring fill to their bounds."""
    third = seconds / 3
    out = []
    for key, floor, share in (("rss_mb", RSS_MB, RSS_SHARE), ("handles", HANDLES, 0.0), ("threads", THREADS, 0.0)):
        middle = [s[key] for s in samples if third <= s["t"] < 2 * third]
        last = [s[key] for s in samples if s["t"] >= 2 * third]
        if not middle or not last:
            out.append(check(f"flat {key}", False, "not enough samples"))
            continue
        a, b = sum(middle) / len(middle), sum(last) / len(last)
        limit = max(floor, share * a)
        slope = slope_per_hour([(s["t"], s[key]) for s in samples if s["t"] >= third])
        out.append(check(f"flat {key}", b - a <= limit,
                         f"{a:.1f} -> {b:.1f} (limit +{limit:.1f}, slope {slope if slope is None else round(slope, 1)}/h)"))
    return out


def queue_checks(reports: list[dict]) -> list[dict]:
    worst_queued, worst_flying = 0, 0
    for report in reports:
        for endpoint in report["endpoints"].values():
            worst_queued = max(worst_queued, endpoint["queued"])
            worst_flying = max(worst_flying, endpoint["in_flight"])
    return [check("queues bounded", bool(reports) and worst_queued <= QUEUE and worst_flying <= CONCURRENCY,
                  f"at most {worst_queued} queued (bound {QUEUE}) and {worst_flying} in flight (bound {CONCURRENCY})")]


def outcome_checks(final: dict, seconds: float) -> list[dict]:
    """The control receives its whole rate; every other receiver ends with its events counted somewhere."""
    out = []
    endpoints = final["endpoints"]
    control = endpoints.get("ok", {}).get("delivered", 0)
    out.append(check("the healthy receiver has its whole rate", control >= 0.9 * RATE * seconds,
                     f"{control} delivered in {seconds:.0f} s at {RATE}/s"))
    lost = []
    for name, e in endpoints.items():
        counted = e["delivered"] + e["failed"] + sum(e["drops"].values()) + e["queued"] + e["in_flight"]
        # A queued event that was never taken is a shutdown drop, so the sum covers every event.
        if counted < e["events"]:
            lost.append(f"{name} {counted}/{e['events']}")
    out.append(check("every event is delivered or counted", not lost, ", ".join(lost) or "all"))
    return out


def warning_checks(log: str, names: list[str], seconds: float) -> list[dict]:
    """Once a minute per endpoint for drops and failures, once for outages: two kinds."""
    allowed = 2 * (int(seconds // 60) + 1)
    worst, most = "", 0
    for name in names:
        lines = [line for line in log.splitlines()
                 if "WARN" in line and f"endpoint={name} " in line + " "]
        if len(lines) > most:
            worst, most = name, len(lines)
    return [check("warnings are limited", most <= allowed, f"at most {most} ({worst}), allowed {allowed}")]


def secret_checks(outputs: dict[str, str]) -> list[dict]:
    found = [f"{what} in {where}" for where, text in outputs.items()
             for what, secret in SECRETS.items() if secret.removeprefix("Bearer ") in text]
    return [check("no planted secret comes out", not found, ", ".join(found) or "none")]


def judge(reports: list[dict], final: dict, samples: list[dict], log: str, stdout: str,
          names: list[str], seconds: float) -> list[dict]:
    return (flat_checks(samples, seconds) + queue_checks(reports) + outcome_checks(final, seconds)
            + warning_checks(log, names, seconds) + secret_checks({"log": log, "reports and API": stdout})
            + [check("emit does not wait", final["emit_over_1ms"] <= final["emitted"] // 100,
                     f"{final['emit_over_1ms']} of {final['emitted']} calls over 1 ms, "
                     f"slowest {final['emit_max_us']} us")]
            + [check("shutdown within its bound", final["shutdown_ms"] <= FLUSH_MS + 1500,
                     f"{final['shutdown_ms']} ms (flush {FLUSH_MS} ms)")])


def sample(process: psutil.Process, t: float) -> dict:
    handles = process.num_handles() if os.name == "nt" else process.num_fds()
    return {"t": t, "rss_mb": process.memory_info().rss / 1048576, "handles": handles,
            "threads": process.num_threads()}


def run(drive: str, seconds: int, rate: int, every: float, modes: list[str]) -> dict:
    sinks = subprocess.Popen([sys.executable, str(Path(hostile_sink.__file__)), *modes],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    engine = None
    try:
        ports = json.loads(sinks.stdout.readline())["ports"]
        args = [drive, "--seconds", str(seconds), "--rate", str(rate), "--report", str(max(1, int(every)))]
        for mode, port in ports.items():
            args += ["--endpoint", f"{mode}={url_for(mode, port)}"]
        env = dict(os.environ, HOOK_SECRET=SECRETS["signing"], HOOK_HEADER=SECRETS["header"])
        with tempfile.TemporaryFile("w+") as out, tempfile.TemporaryFile("w+") as err:
            engine = subprocess.Popen(args, stdout=out, stderr=err, env=env)
            process, started, samples = psutil.Process(engine.pid), time.monotonic(), []
            while engine.poll() is None and time.monotonic() - started < seconds + 60:
                if time.monotonic() - started <= seconds:
                    try:
                        samples.append(sample(process, time.monotonic() - started))
                    except psutil.Error:
                        break
                time.sleep(every)
            code = engine.wait(timeout=60)
            out.seek(0)
            err.seek(0)
            stdout, log = out.read(), err.read()
        lines = [json.loads(line) for line in stdout.splitlines() if line.startswith("{")]
        final = next((line for line in lines if line.get("final")), None)
        if code != 0 or final is None:
            raise RuntimeError(f"the drive ended with {code}: {log[-2000:]}")
        reports = [line for line in lines if not line.get("final")]
        counts, _ = sinks.communicate("", timeout=30)
        checks = judge(reports, final, samples, log, stdout, list(ports), seconds)
        return {"seconds": seconds, "rate": rate, "emitted": final["emitted"], "emit_max_us": final["emit_max_us"],
                "emit_over_1ms": final["emit_over_1ms"], "shutdown_ms": final["shutdown_ms"],
                "endpoints": final["endpoints"],
                "sinks": json.loads(counts.strip().splitlines()[-1])["counts"],
                "samples": samples, "checks": checks}
    finally:
        for child in (engine, sinks):
            if child is not None and child.poll() is None:
                child.kill()


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--drive", required=True, help="the hostile_drive example's binary")
    parser.add_argument("--seconds", type=int, default=300)
    parser.add_argument("--rate", type=int, default=2000)
    parser.add_argument("--sample", type=float, default=5.0)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args(argv)
    result = run(args.drive, args.seconds, args.rate, args.sample, list(hostile_sink.MODES))
    if args.out:
        args.out.write_text(json.dumps(result, indent=1), encoding="utf-8")
    for c in result["checks"]:
        print(f"{'ok  ' if c['ok'] else 'FAIL'} {c['name']}: {c['detail']}")
    print(f"emitted {result['emitted']}, slowest emit {result['emit_max_us']} us")
    return 0 if all(c["ok"] for c in result["checks"]) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
