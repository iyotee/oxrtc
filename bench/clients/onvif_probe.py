"""Asks a server what ONVIF devices it found (`GET /api/onvif`) and times the answer (OV03; PLAN-F18-ONVIF.md OVD3).

go2rtc and oxrtc have the route: the server probes the network itself and answers with what it heard, as
`{"sources": [{"name", "url", "info"}]}`. A contender with no discovery client is not asked: its row says so
(onvif_keys.py), and the fixture's devices are the only thing the bench has to compare with.

    python clients/onvif_probe.py http://127.0.0.1:1984/api/onvif [user:password]
"""

from __future__ import annotations

import base64
import json
import sys
import time
import urllib.error
import urllib.request

TIMEOUT_S = 60.0


def ask(url: str, credential: str | None = None, timeout: float = TIMEOUT_S) -> dict:
    """`{status, ms, body}`: the HTTP status (0 when nothing answered), the milliseconds the answer took, its bytes."""
    headers = {"Authorization": "Basic " + base64.b64encode(credential.encode()).decode()} if credential else {}
    began = time.perf_counter()
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=timeout) as resp:  # noqa: S310
            status, body = resp.status, resp.read()
    except urllib.error.HTTPError as err:
        status, body = err.code, err.read()
    except (urllib.error.URLError, OSError):
        status, body = 0, b""
    return {"status": status, "ms": round((time.perf_counter() - began) * 1000, 1), "body": body}


if __name__ == "__main__":
    got = ask(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None)
    print(json.dumps({"status": got["status"], "ms": got["ms"], "bytes": len(got["body"])}))
