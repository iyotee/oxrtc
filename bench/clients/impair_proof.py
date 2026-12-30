"""The impairment relay against a real client (WQ3, PLAN-F29-WEBRTCSRC.md): headless Edge views a go2rtc camera server
through the relay and the signalling proxy, and what the relay counted is set against what the browser's own
`getStats()` counted, for a stream of RTP that crossed it.

    python bench/clients/impair_proof.py [--loss 0.02] [--seconds 20] [--out proof.json]

Near the end of the run the relay holds the media (`Relay.hold`): no RTP is forwarded or counted from then on, so the
browser's counters, read a few seconds later, and the relay's cover the same packets. Then:

    received  the browser's `packetsReceived` (video + audio) equals the RTP the relay delivered (media direction)
    lost      the browser's `packetsLost` equals the RTP the relay dropped that no retransmission made up (a sequence
              number dropped and sent later), but for the packets lost after the last one the browser saw

The run prints both sides and exits 1 when `received` or `lost` differs by more than 2 packets."""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]

import scenario as scenarios  # noqa: E402
from cams import media  # noqa: E402
from common import lan_address  # noqa: E402
from cams.publisher import CameraServer, Publisher, stream_names  # noqa: E402
from clients.browser import BrowserProbe, Viewer  # noqa: E402
from impair_model import Impairment  # noqa: E402
from impair_signal import Proxy  # noqa: E402
from udp_impair import Relay  # noqa: E402

TOLERANCE = 2
#: How long the browser is given to connect (it starts Edge, offers, ICE, DTLS, the first keyframe), and how long it
#: keeps reading its counters after the relay held the media.
START_S, AFTER_S = 45.0, 6.0


def compare(down: dict, dropped: list[dict], sent: dict[int, set], rows: dict[str, dict]) -> dict:
    """The relay's numbers set against the browser's last `inbound-rtp` row of each kind."""
    unrepaired = {(x["ssrc"], x["seq"]) for x in dropped if x["seq"] not in sent.get(x["ssrc"], ())}
    received = sum(r.get("packetsReceived") or 0 for r in rows.values())
    lost = sum(r.get("packetsLost") or 0 for r in rows.values())
    delivered = down["delivered_kinds"].get("rtp", 0)
    return {"relay_delivered_rtp": delivered, "browser_received": received,
            "received_difference": received - delivered,
            "relay_dropped_rtp": len(dropped), "relay_dropped_unrepaired": len(unrepaired),
            "browser_lost": lost, "lost_difference": lost - len(unrepaired),
            "retransmitted_received": sum(r.get("retransmittedPacketsReceived") or 0 for r in rows.values()),
            "nacks_sent": sum(r.get("nackCount") or 0 for r in rows.values())}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--loss", type=float, default=0.02)
    ap.add_argument("--burst", type=float, default=1.0)
    ap.add_argument("--seconds", type=float, default=20.0, help="how long the media crosses before it is held")
    ap.add_argument("--out", type=Path, default=Path("impair_proof.json"))
    ap.add_argument("--workdir", type=Path, default=HERE.parent / "results" / "impair_proof")
    args = ap.parse_args()
    data = {"cameras": {"count": 1, "profile": {"codec": "h264", "width": 1920, "height": 1080, "fps": "25", "gop": 25}}}
    profile = scenarios.profile(data)
    media_path = media.build(profile)
    work = args.workdir
    # as the pulled scenarios do (pull_run.camera_server): the WebRTC listener on the LAN address, with no STUN, so that
    # the answer carries a host candidate the relay can reach (go2rtc on the loopback offers its public one only)
    lan = lan_address()
    if lan is None:
        print("no LAN address (set OXRTC_BENCH_LAN_ADDRESS)", file=sys.stderr)
        return 2
    server = CameraServer(work / "cams", 1, host=lan).start()
    pub = Publisher(1, media_path, profile, server, work / "cams").start()
    relay = proxy = probe = None
    try:
        pub.wait_ready()
        relay = Relay(Impairment(loss=args.loss, burst=args.burst, seed=1), "both", work / "drops.jsonl", track_seqs=True)
        proxy = Proxy(f"127.0.0.1:{server.signalling_port}", relay, media_host=lan)
        viewer = Viewer("proof", f"/api/webrtc?src={stream_names(1)[0]}", {}, profile.width, decode=False)
        # the browser's start and the first picture take a while on a loaded machine: the media is held `seconds` after
        # the first RTP crossed, and the browser keeps reading its counters for `AFTER_S` more
        probe = BrowserProbe(work / "clients", f"http://127.0.0.1:{proxy.port}", [viewer],
                             START_S + args.seconds + AFTER_S).start()
        deadline = time.monotonic() + START_S
        while time.monotonic() < deadline and not ((relay.stats().get("down") or {}).get("kinds") or {}).get("rtp"):
            time.sleep(0.5)
        time.sleep(args.seconds)
        relay.hold()
        out = probe.wait()
    finally:
        if probe is not None:
            probe.stop()
        counted = relay.stop() if relay is not None else None
        answered = (proxy.answers, proxy.refused, proxy.last, proxy.last_error) if proxy is not None else None
        if proxy is not None:
            proxy.stop()
        pub.stop()
        server.stop()
    rows: dict[str, dict] = {}
    for v in out.get("viewers") or []:
        for row in v.get("stats") or []:
            rows[row["kind"]] = row  # the last reading of each kind
    log = [json.loads(x) for x in (work / "drops.jsonl").read_text(encoding="utf-8").splitlines()]
    dropped = [x for x in log if x["kind"] == "rtp" and x["dir"] == "down"]
    report = compare(counted["down"], dropped, relay.sent_seqs(), rows)
    report["loss"] = args.loss
    report["answers"], report["refused"] = answered[0], answered[1]
    if not report["answers"]:
        report["last_answer"] = [answered[2][0], answered[2][1].decode("utf-8", "replace"), answered[3]]
    report["ok"] = (report["browser_received"] > 0 and abs(report["received_difference"]) <= TOLERANCE
                    and abs(report["lost_difference"]) <= TOLERANCE)
    report["sessions"] = [{k: v for k, v in x.items() if k not in ("up", "down")} | {
        "up_kinds": x["up"]["kinds"], "down_kinds": x["down"]["kinds"]} for x in counted["sessions"]]
    args.out.write_text(json.dumps(report, indent=1), encoding="utf-8")
    print(json.dumps(report, indent=1))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
