"""O01: start-up - from the process's creation to a 200 on the API, and to the first RTSP DESCRIBE answered.

`cycles` starts of the server in a row (each from a stopped process, its configuration written first), the
first poll at once and one every `poll_ms`: the time to the first 200 of the API's own health URL, then to the
first `RTSP/1.0 200` for DESCRIBE of camera_1 (a stream whose source is the synthetic camera: the server dials it,
so the figure holds the camera's connection, for every server alike). The binary's size is recorded as an
information row. A run's figure is the mean of its cycles.

Neither URL is asked before its port accepts a connection (`listening`), each attempt abandoned after 20 ms: on
Windows a connect to a port nobody listens on is retried by the system and fails only after 2 s, and a poll that
waited for it read every server's start-up as the first retry, half a second (go2rtc 529, oxrtc 529, MediaMTX
550 ms in the first session of 2026-12-07).
"""

from __future__ import annotations

import os
import socket
import time

#: How long one attempt to connect waits: a listener on loopback accepts in well under a millisecond.
CONNECT_TIMEOUT_S = 0.02


def listening(port: int) -> bool:
    """True when the port accepts a connection now (a refusal costs `CONNECT_TIMEOUT_S`, not the system's retries)."""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=CONNECT_TIMEOUT_S):
            return True
    except OSError:
        return False


def describe_ok(port: int, stream: str, timeout: float = 5.0) -> bool:
    """True when a DESCRIBE of the stream is answered 200 (an unreachable port or any other status is False)."""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=timeout) as sock:
            sock.settimeout(timeout)
            sock.sendall(f"DESCRIBE rtsp://127.0.0.1:{port}/{stream} RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\n\r\n".encode())
            head = sock.recv(64)
        return head.startswith(b"RTSP/1.0 200")
    except OSError:
        return False


def drive(run, server, record) -> None:
    fam = run.fam
    cycles, poll_s = int(fam.get("cycles", 5)), float(fam.get("poll_ms", 5)) / 1000
    api_ms, describe_ms = [], []
    size = None
    for i in range(cycles):
        s = run.make_server(name=f"server-{i + 1}")
        size = size or (os.path.getsize(s.binary_path()) if s.binary_path() else None)
        t0 = time.perf_counter()
        s.spawn({"copy"})
        got_api = got_describe = None
        deadline = t0 + float(fam.get("timeout_s", 30))
        stream = s.stream(1)
        try:
            while time.perf_counter() < deadline and got_describe is None:
                if got_api is None and listening(s.api_port) and s.healthy():
                    got_api = (time.perf_counter() - t0) * 1000
                if got_api is not None and listening(s.rtsp_port) and describe_ok(s.rtsp_port, stream):
                    got_describe = (time.perf_counter() - t0) * 1000
                else:
                    time.sleep(poll_s)
        finally:
            s.stop()
        api_ms.append(got_api)
        describe_ms.append(got_describe)
        time.sleep(float(fam.get("pause_s", 1.5)))
    record["family"].update({"cycles": cycles, "api_ms": api_ms, "describe_ms": describe_ms,
                             "binary_mb": size / 2**20 if size else None})
    if not any(v is not None for v in api_ms):
        record["family"]["problem"] = "the API never answered 200"
    elif not any(v is not None for v in describe_ms):
        record["family"]["problem"] = "no DESCRIBE was ever answered 200"


MANAGES_SERVER = True
