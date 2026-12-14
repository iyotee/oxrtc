"""A camera that answers camera/webrtc/offer itself, as a Nest, Ring or Matter camera does.

Home Assistant 2026.11 (components/camera/webrtc.py) hands a browser's offer to the camera entity when the entity
overrides async_handle_async_webrtc_offer: the integration owns the whole exchange (a session event, an answer
event, candidate events) and its client configuration may name a data channel. The cloud cameras that need this
path cannot be had on this PC, so this entity forwards the offer to a WHEP address (a go2rtc or an oxrtc, from the
configuration) and answers with what that server returns: the contract Home Assistant sees is the same.

Every call is appended as one JSON line to `log_file`, so the rig can check what Home Assistant (and the client that
called it) did: the offer's SDP lines are counted, never copied whole, and nothing secret goes in.
"""

from __future__ import annotations

import json
import logging
import time
from pathlib import Path
from typing import Any

import aiohttp
from homeassistant.components.camera import (
    Camera,
    CameraEntityFeature,
    WebRTCAnswer,
    WebRTCClientConfiguration,
    WebRTCSendMessage,
)
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from webrtc_models import RTCIceCandidateInit
from yarl import URL

_LOGGER = logging.getLogger(__name__)

DATA_CHANNEL = "oxrtc-probe"
WHEP_TIMEOUT_S = 10


async def async_setup_platform(hass: HomeAssistant, config: dict[str, Any], async_add_entities, discovery_info=None) -> None:
    """Set the probe camera up from `camera: - platform: oxrtc_probe_cam`."""
    async_add_entities([ProbeCamera(hass, config)])


class ProbeCamera(Camera):
    """The probe camera: a native WebRTC provider with a data channel."""

    # STREAM + a native offer handler = frontend_stream_types {web_rtc}, as a Nest camera reports (camera/entity.py).
    _attr_supported_features = CameraEntityFeature.STREAM
    _attr_should_poll = False

    def __init__(self, hass: HomeAssistant, config: dict[str, Any]) -> None:
        super().__init__()
        self._hass = hass
        self._attr_name = config.get("name", "oxrtc probe")
        self._attr_unique_id = "oxrtc_probe_cam_1"
        self._whep_url: str = config["whep_url"]
        self._log_file = Path(config["log_file"]) if config.get("log_file") else None
        self._resources: dict[str, str] = {}

    def _record(self, event: str, **fields: Any) -> None:
        line = json.dumps({"t": round(time.time(), 3), "event": event, **fields}, sort_keys=True)
        _LOGGER.info("oxrtc_probe_cam %s", line)
        if self._log_file is not None:
            with self._log_file.open("a", encoding="utf-8") as out:
                out.write(line + "\n")

    async def async_camera_image(self, width: int | None = None, height: int | None = None) -> bytes | None:
        return None

    def _async_get_webrtc_client_configuration(self) -> WebRTCClientConfiguration:
        """The browser is told to open a data channel (Nest and Ring cameras do)."""
        self._record("client_configuration", data_channel=DATA_CHANNEL)
        return WebRTCClientConfiguration(data_channel=DATA_CHANNEL)

    async def async_handle_async_webrtc_offer(self, offer_sdp: str, session_id: str, send_message: WebRTCSendMessage) -> None:
        """Forward the offer to the WHEP address and answer with the session's answer."""
        lines = offer_sdp.splitlines()
        self._record(
            "offer",
            session_id=session_id,
            sdp_lines=len(lines),
            data_channel_offered=any(line.startswith("m=application") for line in lines),
            sdp_bytes=len(offer_sdp),
        )
        client = async_get_clientsession(self._hass)
        try:
            async with client.post(
                self._whep_url,
                data=offer_sdp,
                headers={"Content-Type": "application/sdp"},
                timeout=aiohttp.ClientTimeout(total=WHEP_TIMEOUT_S),
            ) as response:
                body = await response.text()
                if response.status not in (200, 201):
                    self._record("whep_refused", session_id=session_id, status=response.status)
                    raise HomeAssistantError(f"the WHEP server answered {response.status}")
                location = response.headers.get("Location")
                if location:
                    self._resources[session_id] = str(response.url.join(URL(location)))
        except (aiohttp.ClientError, TimeoutError) as err:
            self._record("whep_failed", session_id=session_id, error=type(err).__name__)
            raise HomeAssistantError(f"the WHEP server is unreachable: {type(err).__name__}") from err
        self._record("answer", session_id=session_id, sdp_lines=len(body.splitlines()))
        send_message(WebRTCAnswer(body))

    async def async_on_webrtc_candidate(self, session_id: str, candidate: RTCIceCandidateInit) -> None:
        """A candidate of the browser; the WHEP answer already carries the server's, so it is only logged."""
        self._record("candidate", session_id=session_id, length=len(candidate.candidate))

    def close_webrtc_session(self, session_id: str) -> None:
        """The subscription ended: release the WHEP resource."""
        self._record("close", session_id=session_id, had_resource=session_id in self._resources)
        resource = self._resources.pop(session_id, None)
        if resource:
            self._hass.async_create_task(self._delete(resource))

    async def _delete(self, resource: str) -> None:
        try:
            async with async_get_clientsession(self._hass).delete(resource, timeout=aiohttp.ClientTimeout(total=WHEP_TIMEOUT_S)):
                pass
        except (aiohttp.ClientError, TimeoutError):
            self._record("delete_failed")

