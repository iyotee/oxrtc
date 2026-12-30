"""An app's `config.yaml`, read with the standard library.

Only what such a file holds: block maps and lists, one-line flow lists, plain or
quoted scalars, comments. Anything else (anchors, block scalars, flow maps,
tabs) is refused with its line, so that the harness never runs an app on a
guess.
"""

from __future__ import annotations

import json
import re

# Where the Supervisor mounts each `map` type in the app.
MOUNTS = {
    "app_config": "/config", "addon_config": "/config",
    "homeassistant_config": "/homeassistant", "config": "/config",
    "ssl": "/ssl", "share": "/share", "media": "/media", "backup": "/backup", "data": "/data",
    "addons": "/addons", "local_apps": "/addons", "all_app_configs": "/app_configs", "all_addon_configs": "/addon_configs",
}


def strip_comment(line: str) -> str:
    quote = None
    for index, char in enumerate(line):
        if quote:
            quote = None if char == quote else quote
        elif char in "\"'" and (index == 0 or line[index - 1] in " [,:"):
            quote = char
        elif char == "#" and (index == 0 or line[index - 1] == " "):
            return line[:index].rstrip()
    return line.rstrip()


def scalar(text: str, number: int):
    if text.startswith('"') and text.endswith('"') and len(text) > 1:
        return json.loads(text)
    if text.startswith("'") and text.endswith("'") and len(text) > 1:
        return text[1:-1].replace("''", "'")
    if text.startswith("[") and text.endswith("]"):
        inner = text[1:-1].strip()
        return [scalar(part.strip(), number) for part in inner.split(",")] if inner else []
    if text == "{}":
        return {}
    if text[:1] in "{&*|>!\"'[":
        raise ValueError(f"line {number}: {text!r} is outside the subset this reads")
    if text in ("true", "false"):
        return text == "true"
    if text in ("null", "~"):
        return None
    return int(text) if re.fullmatch(r"-?[0-9]+", text) else text


KEY = re.compile(r"""("[^"]*"|'[^']*'|[^:"'\[\]{}-][^:]*|-[^ :][^:]*):(?: +(.*))?$""")


def block(lines: list[tuple[int, int, str]], at: int, indent: int):
    """The map or list that starts at `lines[at]`, and the index after it."""
    is_list = lines[at][2] == "-" or lines[at][2].startswith("- ")
    result: list | dict = [] if is_list else {}
    while at < len(lines) and lines[at][1] == indent:
        number, _, text = lines[at]
        if is_list:
            if not (text == "-" or text.startswith("- ")):
                break
            item = text[2:].strip()
            if not item:
                raise ValueError(f"line {number}: an item on its own line is outside the subset this reads")
            if KEY.fullmatch(item):
                # `- key: value` opens a map whose keys sit two columns further.
                lines[at] = (number, indent + 2, item)
                value, at = block(lines, at, indent + 2)
                result.append(value)
            else:
                result.append(scalar(item, number))
                at += 1
            continue
        match = KEY.fullmatch(text)
        if not match:
            raise ValueError(f"line {number}: not a `key: value` line")
        key, value = scalar(match.group(1).strip(), number), (match.group(2) or "").strip()
        at += 1
        if value:
            result[key] = scalar(value, number)
        elif at < len(lines) and (lines[at][1] > indent or (lines[at][1] == indent and lines[at][2].startswith("- "))):
            result[key], at = block(lines, at, lines[at][1])
        else:
            result[key] = None
    if at < len(lines) and lines[at][1] > indent:
        raise ValueError(f"line {lines[at][0]}: indented under nothing")
    return result, at


def parse(text: str) -> dict:
    lines = []
    for number, raw in enumerate(text.splitlines(), 1):
        line = strip_comment(raw)
        if not line.strip() or line == "---":
            continue
        if "\t" in line:
            raise ValueError(f"line {number}: a tab")
        lines.append((number, len(line) - len(line.lstrip(" ")), line.strip()))
    if not lines:
        return {}
    result, at = block(lines, 0, lines[0][1])
    if at != len(lines):
        raise ValueError(f"line {lines[at][0]}: indented less than the first line")
    return result


def mounts(config: dict) -> list[tuple[str, str, bool]]:
    """`(map type, path in the app, read only)` for every `map` entry, and `/data`
    which every app has."""
    found = [("data", "/data", False)]
    for entry in config.get("map") or []:
        if isinstance(entry, str):
            kind, _, mode = entry.partition(":")
            path, read_only = MOUNTS.get(kind), mode != "rw"
        else:
            kind = entry["type"]
            path, read_only = entry.get("path") or MOUNTS.get(kind), entry.get("read_only", True)
        if path is None or kind not in MOUNTS:
            raise ValueError(f"map: {kind!r} is no type the Supervisor knows")
        if kind != "data":
            found.append((kind, path, read_only))
    return found
