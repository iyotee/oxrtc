"""Home Assistant helpers of the oxrtc rig, run INSIDE the WSL distribution with Home Assistant's own venv python.

    ha_tools.py onboard <url> <token-file> <password>   first start: the owner account and a long-lived access token
    ha_tools.py flow <url> <token-file> <handler> <json>  a config flow: the steps are a JSON list of form answers
    ha_tools.py entries <url> <token-file>              the config entries (domain, state, title)
    ha_tools.py states <url> <token-file> [prefix]      the states of the entities starting with prefix (camera.)
    ha_tools.py get <url> <token-file> <path> [file]    an authenticated GET (the body to `file`, else printed)

Nothing here prints a token: the token file is written, never echoed. The aiohttp import is Home Assistant's own.
"""

from __future__ import annotations

import asyncio
import json
import sys

import aiohttp

TIMEOUT = aiohttp.ClientTimeout(total=60)


def _headers(token_file: str) -> dict[str, str]:
    with open(token_file, encoding="utf-8") as handle:
        return {"Authorization": "Bearer " + json.load(handle)["long_lived"]}


async def onboard(url: str, token_file: str, password: str) -> None:
    client_id = url + "/"
    async with aiohttp.ClientSession(timeout=TIMEOUT) as session:
        reply = await session.post(
            url + "/api/onboarding/users",
            json={"client_id": client_id, "name": "rig", "username": "rig", "password": password, "language": "en"},
        )
        print("users", reply.status)
        reply.raise_for_status()
        code = (await reply.json())["auth_code"]
        reply = await session.post(url + "/auth/token", data={"grant_type": "authorization_code", "code": code, "client_id": client_id})
        grant = await reply.json()
        print("token", reply.status)
        header = {"Authorization": "Bearer " + grant["access_token"]}
        for step, body in (
            ("core_config", {}),
            ("analytics", {}),
            ("integration", {"client_id": client_id, "redirect_uri": client_id + "?auth_callback=1"}),
        ):
            reply = await session.post(f"{url}/api/onboarding/{step}", json=body, headers=header)
            print(step, reply.status)
        async with session.ws_connect(url + "/api/websocket") as ws:
            await ws.receive_json()
            await ws.send_json({"type": "auth", "access_token": grant["access_token"]})
            print("ws", (await ws.receive_json())["type"])
            await ws.send_json({"id": 1, "type": "auth/long_lived_access_token", "client_name": "oxrtc-rig", "lifespan": 30})
            long_lived = (await ws.receive_json())["result"]
    with open(token_file, "w", encoding="utf-8") as handle:
        json.dump({"long_lived": long_lived, "hass_url": url}, handle)
    print("token file written")


async def flow(url: str, token_file: str, handler: str, steps: list[dict]) -> None:
    header = _headers(token_file)
    async with aiohttp.ClientSession(timeout=TIMEOUT) as session:
        reply = await session.post(
            url + "/api/config/config_entries/flow", json={"handler": handler, "show_advanced_options": True}, headers=header
        )
        result = await reply.json()
        print("start", reply.status, result.get("type"), result.get("step_id"))
        for answers in steps:
            if result.get("type") != "form":
                break
            reply = await session.post(f"{url}/api/config/config_entries/flow/{result['flow_id']}", json=answers, headers=header)
            result = await reply.json()
            print("step", reply.status, result.get("type"), result.get("step_id"), json.dumps(result.get("errors") or {}))
        print("result", result.get("type"), result.get("title"), result.get("reason") or "")


async def entries(url: str, token_file: str) -> None:
    async with aiohttp.ClientSession(timeout=TIMEOUT) as session:
        reply = await session.get(url + "/api/config/config_entries/entry", headers=_headers(token_file))
        for entry in await reply.json():
            print(entry["domain"], entry["state"], entry.get("reason") or "-", entry["title"])


async def states(url: str, token_file: str, prefix: str) -> None:
    async with aiohttp.ClientSession(timeout=TIMEOUT) as session:
        reply = await session.get(url + "/api/states", headers=_headers(token_file))
        for state in await reply.json():
            if state["entity_id"].startswith(prefix):
                attributes = {k: v for k, v in state["attributes"].items() if k != "access_token"}
                print(state["entity_id"], state["state"], json.dumps(attributes)[:300])


async def get(url: str, token_file: str, path: str, out: str | None) -> None:
    async with aiohttp.ClientSession(timeout=TIMEOUT) as session:
        reply = await session.get(url + path, headers=_headers(token_file))
        body = await reply.read()
        print(reply.status, reply.headers.get("Content-Type"), len(body))
        if out:
            with open(out, "wb") as handle:
                handle.write(body)
        elif body[:1] in (b"{", b"["):
            print(body[:3000].decode())


def main() -> None:
    command, url, token_file, *rest = sys.argv[1:]
    if command == "onboard":
        asyncio.run(onboard(url, token_file, rest[0]))
    elif command == "flow":
        # `@file` reads the steps from a file: wsl.exe mangles quotes and `$` on a command line
        raw = open(rest[1][1:], encoding="utf-8").read() if rest[1].startswith("@") else rest[1]
        asyncio.run(flow(url, token_file, rest[0], json.loads(raw)))
    elif command == "entries":
        asyncio.run(entries(url, token_file))
    elif command == "states":
        asyncio.run(states(url, token_file, rest[0] if rest else ""))
    elif command == "get":
        asyncio.run(get(url, token_file, rest[0], rest[1] if len(rest) > 1 else None))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
