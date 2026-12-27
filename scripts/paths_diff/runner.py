"""Runs one case against a target and returns what happened, as the JSON a golden holds.

A target is MediaMTX 1.21.3 (the oracle, `targets.MediamtxTarget`) or oxrtc (`targets.OxrtcTarget`); the runner knows
neither. It asks the target for: `validate`, `start`, `stop`, `rewrite`, `config_text`, `selected`, `paths`, `api`,
`log_lines` and its RTSP address, and the camera server for `offset`, `requests_since` and `authority`.

What is recorded for a name: the reader's outcome class and the server's status (`Location` when there is one), the
entry the name selected (`confName`), the URLs the camera was asked, and the refusals the server logged. What is NOT
recorded: a time, a port, a session id, a byte count - none of it is stable, and a golden that changes on every run
cannot be diffed.
"""

from __future__ import annotations

import re
import time

import rtsp
from gateway import log_messages, render
from model import SCHEMA, Case, substitute

PORT = re.compile(r"127\.0\.0\.1:\d+")
#: Seconds the camera's log gets to show a request after the reader's answer (a pipe, not a socket).
LOG_SETTLE = 0.4
RELOAD_SETTLE = 3.0


def mask_ports(value):
    if isinstance(value, str):
        return PORT.sub("127.0.0.1:*", value)
    if isinstance(value, list):
        return [mask_ports(v) for v in value]
    if isinstance(value, dict):
        return {k: mask_ports(v) for k, v in value.items()}
    return value


def name_only(raw: str) -> str:
    """The path part of a request name: what the control API calls the path."""
    return raw.split("?", 1)[0]


class Run:
    """The state of one case on one target: readers and publishers held open, and the log offsets."""

    def __init__(self, case: Case, target, camera):
        self.case, self.target, self.camera = case, target, camera
        self.sub = lambda value: substitute(value, camera.authority)
        self.held: dict[str, object] = {}
        self.results: list[dict] = []

    # -- one-shot probes ------------------------------------------------------------------------------------
    def probe(self, template: str, play: bool) -> dict:
        raw = self.sub(template)
        cam_offset, log_offset = self.camera.offset(), len(self.target.log_lines())
        reader = rtsp.Reader("127.0.0.1", self.target.rtsp_port, raw, timeout=self.case.timeout)
        try:
            outcome = reader.open(play=play)
            conf_name = self.target.selected(name_only(raw)) if outcome.cls != "closed" else None
            time.sleep(LOG_SETTLE)
        finally:
            reader.close()
        entry = {
            "outcome": mask_ports(outcome.to_json()),
            "conf_name": conf_name,
            "captures": self.camera.requests_since(cam_offset),
            "log": log_messages(self.target.log_lines()[log_offset:]),
        }
        if not entry["captures"]:
            del entry["captures"]
        if not entry["log"]:
            del entry["log"]
        return entry

    # -- actions --------------------------------------------------------------------------------------------
    def do_read(self, a: dict) -> dict:
        return {"name": a["name"], **self.probe(a["name"], bool(a.get("play", False)))}

    def do_hold(self, a: dict) -> dict:
        reader = rtsp.Reader("127.0.0.1", self.target.rtsp_port, self.sub(a["name"]), timeout=self.case.timeout)
        outcome = reader.open(play=True)
        self.held[a["id"]] = reader
        return {"id": a["id"], "name": a["name"], "outcome": mask_ports(outcome.to_json())}

    def do_release(self, a: dict) -> dict:
        self.held.pop(a["id"]).close()
        return {"id": a["id"]}

    def do_publish(self, a: dict) -> dict:
        pub = rtsp.Publisher("127.0.0.1", self.target.rtsp_port, self.sub(a["name"]), timeout=self.case.timeout)
        steps = pub.open()
        self.held[a["id"]] = pub
        return {"id": a["id"], "name": a["name"], "steps": steps}

    def do_wait(self, a: dict) -> dict:
        time.sleep(float(a["seconds"]))
        return {"seconds": a["seconds"]}

    def do_alive(self, a: dict) -> dict:
        return {"alive": {i: bool(self.held[i].alive) for i in a["ids"]}}

    def do_paths(self, a: dict) -> dict:
        return {"paths": self.target.paths()}

    def do_reload(self, a: dict) -> dict:
        text = self.target.config_text(self.sub(a.get("paths")), self.sub(a.get("pathDefaults")), None)
        self.target.rewrite(text)
        time.sleep(float(a.get("settle", RELOAD_SETTLE)))
        alive = {i: bool(h.alive) for i, h in sorted(self.held.items())}
        return {"alive": alive, "paths": self.target.paths()}

    def do_api(self, a: dict) -> dict:
        status, body = self.target.api(a.get("method", "GET"), self.sub(a["path"]), self.sub(a.get("body")))
        out: dict = {"http": status}
        if isinstance(body, dict):
            for key in a.get("keep", ["status", "error"]):
                if key in body:
                    out[key] = body[key]
        return mask_ports(out)

    def execute(self, action: dict) -> dict:
        kind = action["do"]
        handler = getattr(self, f"do_{kind}", None)
        if handler is None:
            raise ValueError(f"case {self.case.id}: unknown action {kind!r}")
        return {"do": kind, **handler(action)}

    def close(self) -> None:
        for held in self.held.values():
            held.close()
        self.held.clear()


ACTIONS = ("read", "hold", "release", "publish", "wait", "alive", "paths", "reload", "api")


def case_file(case: Case) -> str:
    """The case's own sections as a file, `{camera}` left as written: what oxrtc's parser is replayed on."""
    sections = {k: v for k, v in (("pathDefaults", case.path_defaults), ("paths", case.paths)) if v is not None}
    return (render(sections) if sections else "") + (case.config_raw or "")


def run_case(case: Case, target, camera, version: str) -> dict:
    """The golden of a case: validation first, then (when the file is accepted) the names and the actions."""
    target.prepare()
    authority = camera.authority
    paths = substitute(case.paths, authority)
    defaults = substitute(case.path_defaults, authority)
    raw = substitute(case.config_raw, authority)
    text = target.config_text(paths, defaults, raw)
    golden: dict = {"id": case.id, "schema": SCHEMA, "server": version, "facts": case.facts, "note": case.note}
    golden["file"] = case_file(case)
    golden["validate"] = mask_ports(target.validate(text))
    if not golden["validate"]["accepted"] or not case.live:
        return golden
    target.start(text)
    run = Run(case, target, camera)
    try:
        golden["names"] = {raw_name: run.probe(raw_name, case.play) for raw_name in case.names}
        if case.actions:
            golden["actions"] = [run.execute(a) for a in case.actions]
    finally:
        run.close()
        target.stop()
    return golden
