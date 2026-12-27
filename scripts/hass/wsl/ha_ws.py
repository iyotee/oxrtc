"""Records a Home Assistant websocket conversation as a fixture, every secret replaced. Run INSIDE the WSL distribution.

    ha_ws.py <url> <token-file> <script.json> <out.json>

The script is a JSON list of steps: {"send": {...}, "wait": seconds, "name": "..."}; the command's id is set here and
the placeholders {session_id} (the last session event received) and {entity_id} (the `entity_id` given by
the HA_ENTITY environment variable) are filled in. After each send, messages are collected for `wait` seconds
(default 2). The fixture is {"ha_version", "steps": [{"name", "sent", "received": [{"dt_ms", "message"}]}]}.

Redaction: the long-lived token and the access token of the login are replaced by "<token>", every `access_token`,
`token` and `auth_token` field and every `?token=` / `/api/hls/<token>/` path piece by "<entity-token>", and the
`authSignature` of a signed path by "<signature>", and every IPv4 address of this PC's network by a documentation address
(198.51.100.n; 127.x and 192.0.2.x stay). A `real_*.json` fixture of the crates is this file's output.
"""

from __future__ import annotations

import asyncio
import json
import os
import re
import sys
import time

import aiohttp

SECRET_KEYS = {"access_token", "token", "auth_token", "refresh_token", "signature", "authSignature"}
QUERY_TOKEN = re.compile(r"([?&](?:token|authSig)=)[^&\"]+")
HLS_TOKEN = re.compile(r"(/api/hls/)[^/\"]+/")
IPV4 = re.compile(r"(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])")
KEEP = ("127.", "0.0.0.0", "192.0.2.", "198.51.100.", "203.0.113.")


def _address(match: re.Match, seen: dict[str, str]) -> str:
    """An address of this PC's network replaced by a documentation address (198.51.100.n), the same one everywhere."""
    text = match.group(0)
    if text.startswith(KEEP):
        return text
    return seen.setdefault(text, f"198.51.100.{len(seen) + 1}")


def redact(value, secrets: set[str], seen: dict[str, str] | None = None):
    """The same structure with the secrets replaced (a field by name, a known token by value, a URL piece by shape,
    every network address of this PC by a documentation address)."""
    seen = {} if seen is None else seen
    if isinstance(value, dict):
        return {k: ("<entity-token>" if k in SECRET_KEYS and isinstance(v, str) else redact(v, secrets, seen)) for k, v in value.items()}
    if isinstance(value, list):
        return [redact(v, secrets, seen) for v in value]
    if isinstance(value, str):
        for secret in secrets:
            value = value.replace(secret, "<token>")
        value = QUERY_TOKEN.sub(r"\1<entity-token>", value)
        return IPV4.sub(lambda m: _address(m, seen), HLS_TOKEN.sub(r"\1<entity-token>/", value))
    return value


async def record(url: str, token_file: str, script: list[dict], out: str) -> None:
    with open(token_file, encoding="utf-8") as handle:
        token = json.load(handle)["long_lived"]
    entity = os.environ.get("HA_ENTITY", "camera.cam1")
    fixture: dict = {"ha_version": None, "steps": []}
    session_id = ""
    async with aiohttp.ClientSession() as http, http.ws_connect(url + "/api/websocket", max_msg_size=8 * 1024 * 1024) as ws:
        hello = await ws.receive_json()
        fixture["ha_version"] = hello.get("ha_version")
        await ws.send_json({"type": "auth", "access_token": token})
        auth = await ws.receive_json()
        fixture["auth"] = {"type": auth.get("type")}
        for number, step in enumerate(script, start=1):
            text = json.dumps(step["send"]).replace("{session_id}", session_id).replace("{entity_id}", entity)
            sent = json.loads(text)
            sent["id"] = number
            await ws.send_json(sent)
            started = time.monotonic()
            received = []
            deadline = started + float(step.get("wait", 2))
            while (left := deadline - time.monotonic()) > 0:
                try:
                    message = await ws.receive_json(timeout=left)
                except (TimeoutError, asyncio.TimeoutError):
                    break
                received.append({"dt_ms": round((time.monotonic() - started) * 1000), "message": message})
                event = message.get("event") or {}
                if isinstance(event, dict) and event.get("type") == "session":
                    session_id = event["session_id"]
            fixture["steps"].append({"name": step.get("name", sent["type"]), "sent": sent, "received": received})
    clean = redact(fixture, {token})
    with open(out, "w", encoding="utf-8", newline="\n") as handle:
        json.dump(clean, handle, indent=1, sort_keys=True)
        handle.write("\n")
    print("recorded", len(clean["steps"]), "steps ->", out)


if __name__ == "__main__":
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    with open(sys.argv[3], encoding="utf-8") as handle:
        asyncio.run(record(sys.argv[1], sys.argv[2], json.load(handle), sys.argv[4]))
