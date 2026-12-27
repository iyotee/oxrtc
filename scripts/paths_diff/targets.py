"""The two servers the rig can ask: MediaMTX 1.21.3 (the oracle) and oxrtc (what is diffed against it)."""

from __future__ import annotations

import subprocess
from pathlib import Path

import gateway
from gateway import Gateway, render, write_atomic


class MediamtxTarget:
    """One gateway per case, started with the case's configuration and stopped after it."""

    kind = "mediamtx"

    def __init__(self, exe: str, workdir: Path):
        self.exe, self.workdir = exe, workdir
        self.version = gateway.version(exe)
        self.gw: Gateway | None = None
        self.counter = 0
        self.sections: dict = {}

    # -- configuration ---------------------------------------------------------------------------------------
    def config_text(self, paths: dict | None, defaults: dict | None, raw: str | None) -> str:
        """The file for a case; a later call (a reload) that gives only one section keeps the other as it was."""
        if paths is not None:
            self.sections["paths"] = paths
        if defaults is not None:
            self.sections["pathDefaults"] = defaults
        text = render({**self.gw.config, **self.sections})
        return text + (raw if raw is not None else "")

    def validate(self, text: str) -> dict:
        return gateway.validate(self.exe, text, self.workdir)

    # -- life cycle ------------------------------------------------------------------------------------------
    def start(self, text: str) -> None:
        """Starts a fresh gateway on the ports the text was rendered for (see `prepare`)."""
        self.gw.start(text)

    def prepare(self) -> "MediamtxTarget":
        """A new gateway object (new probed ports) for the next case; its config is rendered from it."""
        self.counter += 1
        self.gw = Gateway(self.exe, self.workdir / f"case{self.counter}", "gateway")
        self.sections = {}
        return self

    def stop(self) -> None:
        if self.gw is not None:
            self.gw.stop()

    def rewrite(self, text: str) -> None:
        self.gw.rewrite(text)

    # -- what the probes ask ---------------------------------------------------------------------------------
    @property
    def rtsp_port(self) -> int:
        return self.gw.rtsp_port

    def api(self, method: str, path: str, body: dict | None = None):
        return self.gw.api(method, path, body)

    def log_lines(self) -> list[str]:
        return self.gw.log_lines()

    def selected(self, name: str) -> str | None:
        status, body = self.gw.api("GET", f"/v3/paths/get/{name}")
        return body.get("confName") if status == 200 and isinstance(body, dict) else None

    def paths(self) -> list[dict]:
        status, body = self.gw.api("GET", "/v3/paths/list?itemsPerPage=1000")
        items = body.get("items", []) if status == 200 and isinstance(body, dict) else []
        rows = [
            {
                "name": i.get("name"),
                "conf_name": i.get("confName"),
                "ready": bool(i.get("ready")),
                "online": bool(i.get("online")),
                "source": (i.get("source") or {}).get("type"),
                "readers": len(i.get("readers") or []),
            }
            for i in items
        ]
        return sorted(rows, key=lambda r: r["name"] or "")
