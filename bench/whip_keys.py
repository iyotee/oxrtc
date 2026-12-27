"""The WHIP keys of an `ingest:` group (PW1-PW4; PLAN-F11-WHIP.md WHIPQ1; ingest_keys.py calls this).

A camera that publishes by WHIP is an `ingest:` group of `protocol: whip`, so that it takes the same road as an
RTMP one - an empty stream on every contender (go2rtc `camera_N:`, MediaMTX's `all_others`, oxrtc's `publisher:`),
the same readers by the same names, the same rows. Four keys say who publishes and how:

    client       who publishes (default `edge`)
                 edge     a headless Edge of the bench's own (clients/whip_publisher.mjs): the camera's file as
                          its fake camera and microphone, one RTCPeerConnection a camera, the offer POSTed to
                          the contender's WHIP address. The emitter's clock is read in the same browser
                 page     the contender's OWN publish page, opened in the same Edge and driven as a person
                          would (go2rtc's webrtc.html, MediaMTX's /<name>/publish, oxrtc's go2rtc-compatible
                          webrtc.html): PW4. A contender with no such page has no run
                 ffmpeg   FFmpeg's `-f whip` (the camera's own FFmpeg, as for RTMP; needs a WHIP-capable build,
                          OXRTC_FFMPEG_WHIP: this PC's FFmpeg 8.0.1 has no whip muxer, WHIPQ2)
    codec        h264 (default): the browser's video codec is pinned to H.264 where the page allows it, so that
                 a row compares the server and not the codec (MediaMTX's own page offers AV1 first in Edge,
                 and answers in the order of the offer); `any` leaves the browser's own preference alone
    bitrate_kbps the video sender is held to this rate (default 2500): one encoding to every contender
    fault        {at_s, down_s, delete}: the publisher of each camera of the group leaves `at_s` seconds into
                 the measured window (its session DELETEd when `delete` is true, its connection closed
                 either way), stays away `down_s` seconds and comes back on the same stream (PW3; `edge` only)
"""

from __future__ import annotations

CLIENTS = ("edge", "page", "ffmpeg")
DEFAULT_CLIENT = "edge"
CODECS = ("h264", "any")
KEYS = frozenset({"client", "codec", "bitrate_kbps", "fault"})
#: The one sound a WHIP publisher sends: WebRTC's Opus (FFmpeg's muxer takes no other).
AUDIOS = frozenset({"opus", "none"})
MAX_BITRATE_KBPS = 20000
MAX_FAULT_S = 120
_FAULT = {"at_s", "down_s", "delete"}


def client(group: dict) -> str:
    return group.get("client", DEFAULT_CLIENT)


def browser(group: dict) -> bool:
    """True when a browser publishes this group (`edge` or `page`): one Edge holds all of its cameras."""
    return group.get("protocol") == "whip" and client(group) in ("edge", "page")


def validate(group: dict, error) -> None:
    """Check the WHIP keys of one ingest group (`error` builds the exception to raise)."""
    present = KEYS & set(group)
    if group.get("protocol") != "whip":
        if present:
            raise error(f"ingest keys {sorted(present)} belong to protocol: whip")
        return
    if client(group) not in CLIENTS:
        raise error(f"ingest.client must be one of {list(CLIENTS)}")
    if group.get("codec", "h264") not in CODECS:
        raise error(f"ingest.codec must be one of {list(CODECS)}")
    rate = group.get("bitrate_kbps", 2500)
    if not isinstance(rate, int) or isinstance(rate, bool) or not 100 <= rate <= MAX_BITRATE_KBPS:
        raise error(f"ingest.bitrate_kbps must be 100..{MAX_BITRATE_KBPS}")
    if client(group) == "ffmpeg" and group.get("codec", "h264") != "h264":
        raise error("FFmpeg's WHIP muxer sends H.264: ingest.codec is h264 for client ffmpeg")
    if group.get("per_camera", 1) != 1 and browser(group):
        raise error("a browser publishes one stream a camera: ingest.per_camera is 1 for client edge and page")
    if "audio" in group and group["audio"] not in AUDIOS:
        raise error(f"a WHIP publication carries Opus: ingest.audio is one of {sorted(AUDIOS)}")
    if "fault" in group:
        fault = group["fault"]
        if client(group) != "edge":
            raise error("a publisher that leaves and returns is the bench's own browser: fault needs client edge")
        if not isinstance(fault, dict) or set(fault) - _FAULT or not {"at_s", "down_s"} <= set(fault):
            raise error("ingest.fault is {at_s, down_s, delete}")
        for key in ("at_s", "down_s"):
            value = fault[key]
            if not isinstance(value, (int, float)) or isinstance(value, bool) or not 0 <= value <= MAX_FAULT_S:
                raise error(f"ingest.fault.{key} must be 0..{MAX_FAULT_S}")
        if fault["down_s"] <= 0 or not isinstance(fault.get("delete", True), bool):
            raise error("ingest.fault: down_s > 0, delete true or false")


def feature_needs(group: dict) -> list[str]:
    """What a contender must offer besides the WHIP address: its own page for `page`."""
    return ["whip-page"] if group.get("protocol") == "whip" and client(group) == "page" else []
