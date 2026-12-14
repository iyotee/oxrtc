"""The part of a run (run.py, ingest_run.py) for cameras that a browser publishes by WHIP (whip_keys.py).

The order: the server is up and its WHIP route answers (`publish_ready`); one Edge a group publishes every camera of
the group (clients/whip_publisher.mjs: the bench's own page, or the contender's own publish page); the run goes on
once each publisher has connected or failed, and starts its measured window; at its end `finish` stops the browser,
reads what it saw and gives the run what it lacks to read a latency:

- the emitter's clock of each camera: the wall time its pictures were on the publisher's own screen
  (`whip_browser.emitter_clock`). A browser's camera is not on the camera server, so L01's way of reading it does not
  exist here; this is its twin, from the same frame code;
- the publishers' leaving and return (a group's `fault`), as the camera outages R01 and R02 are recorded, so that
  the same `recovery_ms` is read from the viewers' pictures.

The record `whip` of a run: each publisher's connection and what it sent (`whip_browser.figures`).
"""

from __future__ import annotations

from cams import whip_capture
from clients.whip_browser import BrowserCamera, PublisherSpec, WhipBrowser, emitter_clock, figures, origin_of, page_of
from common import wait_until

#: How long the contender's WHIP route is waited for.
READY_TIMEOUT_S = 90.0


def spec_of(feed, server) -> PublisherSpec:
    """The publisher of one camera: the contender's WHIP address, or its own publish page."""
    stream = feed.streams[0]
    if feed.client == "page":
        page = server.publish_page(stream)
        if page is None:
            raise RuntimeError(f"{server.name} has no publish page")
        return PublisherSpec(feed.camera, "page", page["url"], headers=server.auth_header(), driver=page["driver"])
    url = server.publish_url(stream)
    if url is None:
        raise RuntimeError(f"{server.name} has no WHIP address")
    return PublisherSpec(feed.camera, "whip", url, headers=server.auth_header(), fault=feed.fault)


def start(run, feeds_: dict, server) -> None:
    """Start one browser a group of browser feeds and wait until each of its publishers connected or failed."""
    groups: dict[int, list] = {}
    for feed in feeds_.values():
        if feed.browser:
            groups.setdefault(feed.group, []).append(feed)
    if not groups:
        return
    if not wait_until(server.publish_ready, READY_TIMEOUT_S):
        raise RuntimeError(f"{server.name}'s WHIP route did not answer within {READY_TIMEOUT_S:.0f} s")
    for index, members in sorted(groups.items()):
        first = members[0]
        specs = [spec_of(f, server) for f in members]
        video, audio = whip_capture.files(first.profile)  # cached after the first run of a session
        credentials = (server.username, server.password) if server.username else None
        browser = WhipBrowser(run.dir / "clients" / f"publishers{index + 1}", specs, origin=origin_of(specs[0].url),
                              codec=first.codec, bitrate_kbps=first.bitrate_kbps,
                              reference_width=first.profile.width, capture_args=whip_capture.browser_args(video, audio),
                              credentials=credentials)
        run.browsers.append(browser)
        for spec in specs:
            run.publishers[spec.camera] = BrowserCamera(spec.camera, browser)
        browser.start()
        status = browser.wait_connected()
        for spec in specs:
            mark = (status.get("pubs") or {}).get(spec.label) or {}
            run.publishers[spec.camera].started_wall_ms = mark.get("postAt") or browser.started_wall_ms
        if status.get("failed"):
            raise RuntimeError(f"{status['failed']} of {status['total']} publishers failed: {'; '.join(status.get('errors') or [])[:600]}")


def go(browsers: list[WhipBrowser], t0_wall_ms: float) -> None:
    """The measured window starts: the faults count from here."""
    for browser in browsers:
        browser.go(t0_wall_ms)


def finish(run, record: dict) -> None:
    """Stop the browsers, then record what they saw and what the run needs of it (the emitter's clock, the faults)."""
    if not run.browsers:
        return
    publishers: dict[str, dict] = {}
    notes: list[dict] = []
    calibration = record.setdefault("calibration", {})
    for browser in run.browsers:
        out = browser.finish()
        notes.append({"error": out.get("error"), "ua": out.get("ua"), "console_errors": out.get("consoleErrors"),
                      "errors": (out.get("status") or {}).get("errors")})
        for spec in browser.specs:
            publishers[spec.label] = figures(out, spec)
            local = page_of(out, spec.label).get("local") or []
            e0 = emitter_clock(local, run.profile.frame_ms)
            run._e0[str(spec.camera)] = e0
            calibration[str(spec.camera)] = {
                "E0_ms": e0, "frames_read": len(local), "frame_ms": run.profile.frame_ms,
                "source": "the publisher's own screen (whip_browser.emitter_clock)"}
        for event in out.get("events") or []:
            camera = int(str(event["label"])[3:])
            run.events.append({"cameras": [camera], "down_wall_ms": event["down_wall_ms"],
                               "up_wall_ms": event["up_wall_ms"], "down_s": event["down_s"], "back": event.get("back"),
                               "deleted": event.get("deleted"), "publisher": True})
    record["whip"] = {"publishers": publishers, "browsers": notes}
