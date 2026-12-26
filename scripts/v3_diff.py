"""MediaMTX's /v3 control API against oxrtc's, route by route (F21C3).

The same sequence on MediaMTX 1.21.3 and on oxrtc: FFmpeg publishing four cameras into MediaMTX, oxrtc pulling the
same four over RTSP, one RTSP reader on each, then every /v3 route this build binds, asked of both. For each route
the status code, the keys and the JSON type of each value are compared, and an error answer's words must be equal;
a difference is listed with its reason (EXPECTED) or it fails the run. With --openapi the answers of both servers are
also validated against MediaMTX's own api/openapi.yaml (jsonschema, in a scratch venv: pip install jsonschema).

  python scripts/v3_diff.py --oxrtc <exe> [--mediamtx <exe>] [--openapi <openapi.yaml>]

Ports are probed free, every listener is on 127.0.0.1, only the processes this run started are stopped.
"""

from __future__ import annotations

import argparse
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "bench"))
sys.path.insert(0, str(REPO / "scripts" / "paths_diff"))
sys.path.insert(0, str(REPO / "scripts"))

import paths_golden_diff as pgd  # noqa: E402
from common import Child, free_udp_port, wait_until  # noqa: E402
from gateway import DEFAULT_EXE, Gateway, probe_port  # noqa: E402

CAMERAS = ["h264_aac", "h264_alaw", "h265_opus", "mjpeg_l16"]
UUID = "0b4a6c1e-9d3f-4a2b-8c5d-123456789abc"
#: `route -> (schema of MediaMTX's openapi.yaml, or None)`; the routes asked of both servers, in order.
ROUTES: list[tuple[str, str | None]] = [
    ("/v3/info", "Info"),
    ("/v3/paths/list", "PathList"),
    ("/v3/paths/list?itemsPerPage=2&page=1", "PathList"),
    ("/v3/paths/list?itemsPerPage=2&page=99", "PathList"),
    ("/v3/paths/list?itemsPerPage=abc", None),
    ("/v3/paths/list?itemsPerPage=0", None),
    ("/v3/paths/list?itemsPerPage=-1", None),
    ("/v3/paths/list?itemsPerPage=2147483648", None),
    ("/v3/paths/list?page=abc", None),
    ("/v3/paths/list?page=-1", None),
    ("/v3/paths/list?itemsPerPage=%2B5", None),
    ("/v3/paths/get/h264_aac", "Path"),
    ("/v3/paths/get/h265_opus", "Path"),
    ("/v3/paths/get/nope", None),
    ("/v3/paths/get/", None),
    ("/v3/paths/get//h264_aac", None),
    ("/v3/paths/forward-dests/list?path=h264_aac", "ForwardDestList"),
    ("/v3/paths/forward-dests/list?path=nope", None),
    ("/v3/paths/forward-dests/list", None),
    ("/v3/paths/forward-dests/list?path=h264_aac&page=x", None),
    ("/v3/paths/forward/list?path=h264_aac", "ForwardDestList"),
    (f"/v3/paths/forward-dests/get?path=h264_aac&id={UUID}", None),
    (f"/v3/paths/forward-dests/get?path=nope&id={UUID}", None),
    (f"/v3/paths/forward-dests/get?id={UUID}", None),
    ("/v3/paths/forward-dests/get?path=h264_aac&id=abc", None),
    ("/v3/paths/forward-dests/get?path=h264_aac", None),
    (f"/v3/paths/forward-dests/get?path=h264_aac&id={UUID.replace('-', '')}", None),
    (f"/v3/paths/forward-dests/get?path=h264_aac&id=urn:uuid:{UUID}", None),
    (f"/v3/paths/forward-dests/get?path=h264_aac&id=urn:uuix:{UUID}", None),
    (f"/v3/paths/forward-dests/get?path=h264_aac&id={UUID.replace('-', '_')}", None),
    ("/v3/paths/static-sources/get/static", "StaticSource"),
    ("/v3/paths/static-sources/get/nope", None),
    ("/v3/paths/static-sources/get/", None),
]
#: Where oxrtc differs on purpose or for a lane that has not landed: `route prefix -> why`.
EXPECTED = {
    "/v3/paths/static-sources/get/static": "typeSpecific carries the bytes the hub counts, not MediaMTX's RTSP counters; "
    "created is the server's start while the hub does not date a source",
    "/v3/paths/list?itemsPerPage=2147483648": "MediaMTX takes 2^31-1 and over is out of range; same words here",
}
#: Routes MediaMTX binds that oxrtc answers 404 until the observatory (F21O1) gives every kind one record.
PENDING = ["/v3/rtsp/conns/list", "/v3/rtsp/sessions/list", "/v3/hls/muxers/list"]


def openapi_checker(path: str | None):
    if not path:
        return None
    import jsonschema
    import yaml

    spec = yaml.safe_load(Path(path).read_text(encoding="utf-8"))

    def plain(node):
        if isinstance(node, dict):
            node = {k: plain(v) for k, v in node.items()}
            if node.pop("nullable", False) and "type" in node:
                node["type"] = [node["type"], "null"]
            # The file's oneOf lists carry no discriminator, so two of its alternatives match the same object and a
            # strict oneOf refuses MediaMTX's own answers; anyOf says what the file means.
            if "oneOf" in node:
                node["anyOf"] = node.pop("oneOf")
        elif isinstance(node, list):
            node = [plain(v) for v in node]
        return node

    components = plain(spec.get("components", {}))

    def check(schema: str, value: object) -> str | None:
        name = f"{schema}"
        if name not in components.get("schemas", {}):
            return f"no schema {name} in the file"
        try:
            jsonschema.validate(value, {"$ref": f"#/components/schemas/{name}", "components": components})
        except jsonschema.ValidationError as e:
            where = "/".join(str(p) for p in e.absolute_path)
            return f"{where}: {e.message[:160]}"
        return None

    return check


def run(args: argparse.Namespace) -> int:
    notes: list[str] = []
    failures: list[str] = []
    check = openapi_checker(args.openapi)
    with tempfile.TemporaryDirectory(prefix="v3diff-", ignore_cleanup_errors=True) as tmp:
        work = Path(tmp)
        mtx = Gateway(args.mediamtx, work, "mediamtx", {"paths": {"all_others": None}})
        streams = {n: f"rtsp://127.0.0.1:{mtx.rtsp_port}/{n}" for n in CAMERAS}
        mtx.config["paths"]["static"] = {"source": streams["h264_aac"]}
        mtx.start()
        ox_http, ox_rtsp, ox_webrtc = probe_port(), probe_port(), free_udp_port()
        conf = work / "oxrtc.yaml"
        conf.write_text(
            "api:\n  listen: 127.0.0.1:%d\n  allow_unauthenticated: true\nrtsp:\n  listen: 127.0.0.1:%d\n"
            "webrtc:\n  listen: 127.0.0.1:%d\nstreams:\n%s  static: %s\n"
            % (ox_http, ox_rtsp, ox_webrtc, "".join(f"  {n}: {u}\n" for n, u in streams.items()), streams["h264_aac"]),
            encoding="utf-8",
        )
        children: list[Child] = []
        ox = None
        try:
            children = pgd.start_cameras(work, mtx, CAMERAS)
            ox = Child("oxrtc", [args.oxrtc, "-c", str(conf)], work / "oxrtc.log", cwd=work).start()
            if not wait_until(lambda: pgd.get_json(ox_http, "/v3/info")[0] == 200, 30.0):
                raise SystemExit("oxrtc did not answer /v3/info: " + ox.tail(8))
            children.append(pgd.reader(work, "mtx", streams["h264_aac"]))
            children.append(pgd.reader(work, "ox", f"rtsp://127.0.0.1:{ox_rtsp}/h264_aac"))
            ready = lambda: (  # noqa: E731
                len((mtx.api("GET", "/v3/paths/get/h264_aac")[1] or {}).get("readers", [])) >= 2
                and len((pgd.get_json(ox_http, "/v3/paths/get/h264_aac")[1] or {}).get("readers", [])) >= 1
            )
            if not wait_until(ready, 40.0):
                raise SystemExit("the readers never showed: " + "; ".join(c.tail(3) for c in children[-2:]))
            time.sleep(2.0)
            for route, schema in ROUTES:
                compare_route(mtx, ox_http, route, schema, check, notes, failures)
            for route in PENDING:
                m, o = mtx.api("GET", route)[0], pgd.get_json(ox_http, route)[0]
                notes.append(f"{route}: {m} on MediaMTX, {o} on oxrtc (a kind waits for F21O1's observatory)")
            api_off(args, work, failures)
        finally:
            for child in children:
                child.stop()
            if ox is not None:
                ox.stop()
            mtx.stop()
    for note in notes:
        print("difference listed:", note)
    for failure in failures:
        print("FAIL:", failure)
    print("v3_diff:", "no unexplained difference" if not failures else f"{len(failures)} failure(s)", f"({len(ROUTES)} routes)")
    return 1 if failures else 0


def compare_route(mtx, ox_http, route, schema, check, notes, failures) -> None:
    m_status, m_body = mtx.api("GET", route)
    o_status, o_body = pgd.get_json(ox_http, route)
    if m_status != o_status:
        failures.append(f"{route}: {m_status} {m_body} on MediaMTX, {o_status} {o_body} on oxrtc")
        return
    if m_status != 200:
        if not (isinstance(m_body, dict) and isinstance(o_body, dict)):
            failures.append(f"{route}: an error that is not JSON: {m_body!r} / {o_body!r}")
        elif m_body.get("error") != o_body.get("error"):
            # The value a refusal quotes may be cut by oxrtc (64 characters); the words are the same up to the quote.
            failures.append(f"{route}: {m_body} on MediaMTX, {o_body} on oxrtc")
        return
    if isinstance(m_body, dict) and "items" in m_body:
        pgd.compare({k: v for k, v in m_body.items() if k != "items"}, {k: v for k, v in o_body.items() if k != "items"}, route, notes, failures)
        for m, o in zip(m_body["items"], o_body["items"]):
            pgd.compare(m, o, route + " item", notes, failures)
    else:
        before = len(failures)
        pgd.compare(m_body, o_body, route, notes, failures)
        if len(failures) > before and route in EXPECTED:
            notes.append(f"{route}: {EXPECTED[route]}: " + "; ".join(failures[before:]))
            del failures[before:]
    if check and schema:
        for who, body in (("MediaMTX", m_body), ("oxrtc", o_body)):
            problem = check(schema, body)
            if problem and who == "MediaMTX":
                # The reference's own defect (its M-JPEG track has `codecProps: null`, which its file does not allow).
                notes.append(f"{route}: MediaMTX's own answer is not a {schema} of its openapi.yaml: {problem}")
            elif problem:
                failures.append(f"{route}: {who}'s answer is not a {schema} of openapi.yaml: {problem}")


def api_off(args, work: Path, failures: list[str]) -> None:
    """`api.v3: false` answers 404 on every /v3 route while /api/paths stays."""
    port, rtsp, webrtc = probe_port(), probe_port(), free_udp_port()
    conf = work / "oxrtc-off.yaml"
    conf.write_text(
        "api:\n  listen: 127.0.0.1:%d\n  allow_unauthenticated: true\n  v3: false\nrtsp:\n  listen: 127.0.0.1:%d\n"
        "webrtc:\n  listen: 127.0.0.1:%d\n" % (port, rtsp, webrtc),
        encoding="utf-8",
    )
    ox = Child("oxrtc-off", [args.oxrtc, "-c", str(conf)], work / "oxrtc-off.log", cwd=work).start()
    try:
        if not wait_until(lambda: pgd.get_json(port, "/api/paths")[0] == 200, 30.0):
            failures.append("api.v3: false: oxrtc did not start: " + ox.tail(5))
        elif pgd.get_json(port, "/v3/info")[0] != 404:
            failures.append("api.v3: false: /v3/info is not 404")
    finally:
        ox.stop()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--mediamtx", default=DEFAULT_EXE)
    parser.add_argument("--oxrtc", required=True)
    parser.add_argument("--openapi", help="MediaMTX's api/openapi.yaml, to validate both servers' answers against")
    return run(parser.parse_args())


if __name__ == "__main__":
    sys.exit(main())
