"""The normalised timeline of a hook run, and the comparison of two.

A run of the choreography leaves one record per hook launch (MediaMTX's command
recorder) or per delivered web hook (oxrtc's sink). Both are turned into the
same rows - (event, stream, type, order, gap) - so that two servers' traces can
be laid side by side: the same events, in the same order, with gaps within a
tolerance, and a written reason for every difference.

Pure functions only: the harness (matrix.py) and the unit tests share them.
"""

from __future__ import annotations

import json
import time
from dataclasses import dataclass
from pathlib import Path

#: MediaMTX's hook key to the oxrtc event that replaces it (crates/hooks/src/mediamtx.rs HOOKS).
HOOK_EVENTS = {
    "runOnInit": "stream.created",
    "runOnDemand": "stream.demand",
    "runOnUnDemand": "stream.undemand",
    "runOnAvailable": "stream.available",
    "runOnUnavailable": "stream.unavailable",
    "runOnOnline": "stream.online",
    "runOnOffline": "stream.offline",
    "runOnRead": "reader.started",
    "runOnUnread": "reader.stopped",
    "runOnConnect": "connection.opened",
    "runOnDisconnect": "connection.closed",
    "runOnRecordSegmentCreate": "record.segment.created",
    "runOnRecordSegmentComplete": "record.segment.completed",
}

#: The environment variable that names the type of an event, per event.
TYPE_VARIABLES = {
    "stream.available": "MTX_SOURCE_TYPE",
    "stream.unavailable": "MTX_SOURCE_TYPE",
    "stream.online": "MTX_SOURCE_TYPE",
    "stream.offline": "MTX_SOURCE_TYPE",
    "reader.started": "MTX_READER_TYPE",
    "reader.stopped": "MTX_READER_TYPE",
    "connection.opened": "MTX_CONN_TYPE",
    "connection.closed": "MTX_CONN_TYPE",
}

#: What two equal runs may differ by, in milliseconds. The plan says 50; MediaMTX against ITSELF, three
#: passes on this machine with a cmd.exe recorder (10 ms clock), differs by 30 to 130 ms on a 2 s or 3 s timer
#: (a process launched per hook, in a job object), so 50 would fail the reference. 150 is the measured floor.
TOLERANCE_MS = 150.0


@dataclass(frozen=True)
class Row:
    """One normalised event of a trace."""

    event: str
    stream: str
    type: str
    #: Position in the trace, from 1, after the unordered pairs were put in a fixed order.
    order: int
    #: Milliseconds since the previous row (0 for the first).
    gap: float
    #: Milliseconds since the first row.
    at: float

    def key(self) -> tuple[str, str, str]:
        return (self.event, self.stream, self.type)


def load_records(directory: Path) -> list[dict]:
    """Every record file of a recorder directory, oldest first; a torn file is skipped, never fatal."""
    records = []
    for path in sorted(directory.glob("*.json")):
        try:
            record = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if isinstance(record, dict) and "t" in record:
            records.append(record)
    records.sort(key=lambda r: r["t"])
    return records


def cmd_clock(text: str, now: float) -> float:
    """An epoch time from cmd.exe's %TIME% ("1:31:58.07" or "1:31:58,07", local, centiseconds), taking *now*'s date."""
    hours, minutes, seconds = text.strip().replace(",", ".").split(":")  # the decimal mark follows the locale
    day = time.localtime(now)
    midnight = time.mktime((day.tm_year, day.tm_mon, day.tm_mday, 0, 0, 0, 0, 0, -1))
    t = midnight + int(hours) * 3600 + int(minutes) * 60 + float(seconds)
    return t - 86400 if t > now + 60 else t


def load_cmd_records(directory: Path, now: float | None = None) -> list[dict]:
    """The records of the cmd.exe recorder (no interpreter to start): one text file per launch,
    ``hook;path;reader;source;conn;query;%TIME%``. A variable cmd could not expand stays ``%NAME%``: empty."""
    now = time.time() if now is None else now
    records = []
    for path in sorted(directory.glob("*.txt")):
        try:
            parts = path.read_text(encoding="utf-8", errors="replace").strip().split(";")
            hook, name, reader, source, conn, query, clock = (p.strip() for p in parts[:7])
            env = {"MTX_PATH": name, "MTX_READER_TYPE": reader, "MTX_SOURCE_TYPE": source, "MTX_CONN_TYPE": conn, "MTX_QUERY": query}
            records.append({"t": cmd_clock(clock, now), "hook": hook, "env": {k: ("" if v.startswith("%") else v) for k, v in env.items()}})
        except (OSError, ValueError):
            continue
    records.sort(key=lambda r: r["t"])
    return records


def from_command_records(records: list[dict]) -> list[dict]:
    """Events (name, stream, type, t in seconds) from the recorder's records of MediaMTX's commands."""
    events = []
    for record in records:
        event = HOOK_EVENTS.get(record.get("hook", ""))
        if event is None:
            continue
        env = record.get("env", {})
        variable = TYPE_VARIABLES.get(event)
        events.append(
            {
                "event": event,
                "stream": env.get("MTX_PATH", ""),
                "type": env.get(variable, "") if variable else "",
                "t": float(record["t"]),
            }
        )
    return events


def from_sink_records(records: list[dict]) -> list[dict]:
    """Events from the web-hook sink's records: {"t": receipt time, "body": the delivered envelope}."""
    events = []
    for record in records:
        body = record.get("body")
        if not isinstance(body, dict) or "event" not in body:
            continue
        data = body.get("data") if isinstance(body.get("data"), dict) else {}
        kind = ""
        for key in ("reader_type", "conn_type", "source_type"):
            if data.get(key):
                kind = str(data[key])
                break
        events.append(
            {"event": body["event"], "stream": str(body.get("stream") or ""), "type": kind, "t": float(record["t"])}
        )
    return events


def normalise(events: list[dict], tolerance_ms: float = TOLERANCE_MS) -> list[Row]:
    """Rows in order, gaps in milliseconds.

    Events closer than the tolerance to the first of their cluster are one cluster, put in a fixed
    (alphabetical) order: MediaMTX's command hooks start a Python process each, so two hooks launched
    a few ms apart (available and online; read and the connection before it) come out in either order
    - measured: the order of scripts' start times is jitter below about 30 ms. A trace is therefore
    compared on clusters, never on the order inside one (oxrtc's web hooks keep their true order, and
    the HKD1 tests assert it).
    """
    ordered = sorted(events, key=lambda e: e["t"])
    clusters: list[list[dict]] = []
    for event in ordered:
        if clusters and (event["t"] - clusters[-1][0]["t"]) * 1000.0 <= tolerance_ms:
            clusters[-1].append(event)
        else:
            clusters.append([event])
    flat = [e for cluster in clusters for e in sorted(cluster, key=lambda e: (e["event"], e["stream"], e["type"]))]
    rows = []
    for index, event in enumerate(flat):
        at = (event["t"] - ordered[0]["t"]) * 1000.0
        gap = 0.0 if index == 0 else max(0.0, (event["t"] - flat[index - 1]["t"]) * 1000.0)
        rows.append(Row(event["event"], event["stream"], event["type"], index + 1, round(gap, 1), round(at, 1)))
    return rows


#: Intervals a server's own timer decides (not the choreography's clients): (name, from, to), each
#: (event, stream). The demand wait is the publisher command's own delay and is not one of them.
INTERVALS = (
    ("close-after: last reader leaves to undemand", ("reader.stopped", "re7"), ("stream.undemand", "re7")),
    ("start timeout: demand to undemand", ("stream.demand", "to9"), ("stream.undemand", "to9")),
)


def assign_steps(events: list[dict], steps: list[dict]) -> dict[str, list[tuple[str, str, str]]]:
    """Each event to the choreography step it falls in (the last step begun before it), as sorted keys."""
    grouped: dict[str, list[tuple[str, str, str]]] = {}
    for event in events:
        name = "before"
        for step in steps:
            if step["t"] <= event["t"]:
                name = step["step"]
        grouped.setdefault(name, []).append((event["event"], event["stream"], event["type"]))
    return {name: sorted(keys) for name, keys in grouped.items()}


def interval_ms(events: list[dict], start: tuple[str, str], end: tuple[str, str]) -> float | None:
    """Milliseconds from the first *start* event to the first *end* event after it; None if either is absent."""
    begun = [e["t"] for e in events if (e["event"], e["stream"]) == start]
    if not begun:
        return None
    ended = [e["t"] for e in events if (e["event"], e["stream"]) == end and e["t"] >= begun[0]]
    return None if not ended else round((ended[0] - begun[0]) * 1000.0, 1)


def compare(reference: dict, other: dict, tolerance_ms: float = TOLERANCE_MS) -> list[str]:
    """What differs between two runs ({"events", "steps"} each), one sentence each; empty means equal.

    Per step the events must be the same (a multiset: the order inside a few tens of ms is jitter of a
    process per command), and each server-timed interval within the tolerance. Events only *other* fires
    are dropped first (keep()) and listed by the caller.
    """
    names = {e["event"] for e in reference["events"]}
    reference = {**reference, "events": keep(reference["events"], names)}
    got_events = keep(other["events"], names)
    differences = []
    ref_steps = assign_steps(reference["events"], reference["steps"])
    got_steps = assign_steps(got_events, other["steps"])
    for step in sorted(set(ref_steps) | set(got_steps)):
        ref, got = ref_steps.get(step, []), got_steps.get(step, [])
        missing = [k for k in ref if ref.count(k) > got.count(k)]
        extra = [k for k in got if got.count(k) > ref.count(k)]
        if missing or extra:
            show = lambda keys: ", ".join(sorted({f"{k[0]} {k[1]} {k[2]}".strip() for k in keys}))
            differences.append(f"step {step}: missing {show(missing) or '-'}; extra {show(extra) or '-'}")
    for name, start, end in INTERVALS:
        a, b = interval_ms(reference["events"], start, end), interval_ms(got_events, start, end)
        if a is None and b is None:
            continue
        if a is None or b is None:
            differences.append(f"{name}: not measured ({a} in the reference, {b} in the other)")
        elif abs(a - b) > tolerance_ms:
            differences.append(f"{name}: {a:.0f} ms in the reference, {b:.0f} ms in the other")
    return differences


#: Events a choreography cannot make happen at a fixed moment: an HLS session ends by the server's idle
#: timeout or with the publisher, in either order from one pass to the next (measured: 1 pass in 3).
UNSTEADY = {("reader.stopped", "hlsSession")}


def keep(events: list[dict], names: set[str]) -> list[dict]:
    """Only the events of a set (the ones the reference has), without the unsteady ones."""
    return [e for e in events if e["event"] in names and (e["event"], e["type"]) not in UNSTEADY]


def table(rows: list[Row]) -> str:
    """The trace as a text table, for a report."""
    lines = [f"{'#':>3} {'at ms':>8} {'gap ms':>8}  {'event':<22} {'stream':<8} type"]
    for r in rows:
        lines.append(f"{r.order:>3} {r.at:>8.0f} {r.gap:>8.0f}  {r.event:<22} {r.stream:<8} {r.type}")
    return "\n".join(lines)
