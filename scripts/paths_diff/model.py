"""Cases and goldens of the differential rig: what a case file says and what a golden file holds.

A case file (`cases/*.yaml`) is `cases: [ {...}, ... ]`. A case:

    id: sel-exact-before-regex      # unique, lower case, `[a-z0-9-]`: the golden's file name
    facts: [M1]                     # the plan's M-facts (or the rule) the case pins
    note: one sentence for a reader of the golden
    paths: {...}                    # the gateway's `paths:` section (a mapping)
    pathDefaults: {...}             # and its `pathDefaults:`
    config_raw: |                   # instead of the two above: text appended as it is (value-syntax cases)
    names: [cam1, "a%20b"]          # each is the text after `rtsp://host:port/`, query included
    play: false                     # true: take each name to PLAY and count pictures
    actions: [{do: ...}]            # see runner.ACTIONS
    differs:                        # oxrtc's expected differences (compare mode): {where: ..., decision: Dnn, why: ...}

`{camera}` in any string is replaced by the camera server's `host:port`, `{camera_port}` by its port. A name may be
`{repeat: a, count: 256}` for a name of that many bytes. The golden keeps the text as written (no port in it).
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from pathlib import Path

import yaml

HERE = Path(__file__).resolve().parent
CASES_DIR = HERE / "cases"
GOLDEN_DIR = HERE.parents[1] / "apps" / "oxrtc" / "tests" / "data" / "paths_golden"
SCHEMA = 1
ID = re.compile(r"^[a-z0-9][a-z0-9-]{0,62}$")
KNOWN = {"id", "facts", "note", "paths", "pathDefaults", "config_raw", "names", "play", "actions", "differs", "timeout"}


@dataclass
class Case:
    id: str
    facts: list[str]
    note: str
    paths: dict | None = None
    path_defaults: dict | None = None
    config_raw: str | None = None
    names: list[str] = field(default_factory=list)
    play: bool = False
    actions: list[dict] = field(default_factory=list)
    differs: list[dict] = field(default_factory=list)
    timeout: float = 15.0
    source: str = ""

    @property
    def live(self) -> bool:
        return bool(self.names or self.actions)


def substitute(value, camera: str):
    """`{camera}` and `{camera_port}` in every string of a nested value; `$G1`-style text is never touched."""
    if isinstance(value, str):
        return value.replace("{camera}", camera).replace("{camera_port}", camera.rsplit(":", 1)[-1])
    if isinstance(value, list):
        return [substitute(v, camera) for v in value]
    if isinstance(value, dict):
        return {substitute(k, camera): substitute(v, camera) for k, v in value.items()}
    return value


def expand_name(entry) -> str:
    if isinstance(entry, dict):
        return str(entry["repeat"]) * int(entry["count"])
    return str(entry)


def parse_case(raw: dict, source: str = "") -> Case:
    if not isinstance(raw, dict):
        raise ValueError(f"{source}: a case is a mapping")
    unknown = set(raw) - KNOWN
    if unknown:
        raise ValueError(f"{source}: case {raw.get('id')!r}: unknown keys {sorted(unknown)}")
    cid = str(raw.get("id", ""))
    if not ID.match(cid):
        raise ValueError(f"{source}: bad case id {cid!r} (lower case letters, digits, dashes)")
    if not raw.get("facts"):
        raise ValueError(f"{source}: case {cid}: `facts` names what it pins")
    if raw.get("config_raw") is not None and (raw.get("paths") is not None or raw.get("pathDefaults") is not None):
        raise ValueError(f"{source}: case {cid}: config_raw excludes paths and pathDefaults")
    for d in raw.get("differs") or []:
        if not {"where", "decision", "why"} <= set(d):
            raise ValueError(f"{source}: case {cid}: a `differs` entry needs where, decision and why")
    return Case(
        id=cid,
        facts=[str(f) for f in raw["facts"]],
        note=str(raw.get("note", "")),
        paths=raw.get("paths"),
        path_defaults=raw.get("pathDefaults"),
        config_raw=raw.get("config_raw"),
        names=[expand_name(n) for n in raw.get("names") or []],
        play=bool(raw.get("play", False)),
        actions=list(raw.get("actions") or []),
        differs=list(raw.get("differs") or []),
        timeout=float(raw.get("timeout", 15.0)),
        source=source,
    )


def load_cases(directory: Path = CASES_DIR) -> list[Case]:
    cases: list[Case] = []
    for file in sorted(directory.glob("*.yaml")):
        data = yaml.safe_load(file.read_text(encoding="utf-8"))
        for raw in (data or {}).get("cases", []):
            cases.append(parse_case(raw, file.name))
    seen: set[str] = set()
    for case in cases:
        if case.id in seen:
            raise ValueError(f"duplicate case id {case.id!r}")
        seen.add(case.id)
    return cases


def golden_path(case_id: str, directory: Path = GOLDEN_DIR) -> Path:
    return directory / f"{case_id}.json"


def dump_golden(golden: dict) -> str:
    """Stable text: the order the runner built it in (names in the order they were asked: an earlier name can leave a
    source open for a later one), two-space indent, a final newline (a re-record changes only what changed)."""
    return json.dumps(golden, indent=2, sort_keys=False, ensure_ascii=False) + "\n"


def write_golden(golden: dict, directory: Path = GOLDEN_DIR) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    path = golden_path(golden["id"], directory)
    path.write_text(dump_golden(golden), encoding="utf-8", newline="\n")
    return path


def load_golden(case_id: str, directory: Path = GOLDEN_DIR) -> dict | None:
    path = golden_path(case_id, directory)
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else None
