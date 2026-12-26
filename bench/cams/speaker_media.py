"""What the speaker camera does with the packets that come back: record, stall, close, end.

A mixin of speaker.Camera (kept apart so that neither file passes about 400 lines):
it needs the camera's config, capture, formats, sessions, connections, video and flush.
"""

from __future__ import annotations

import asyncio
import time

from cams.speaker_capture import Packet, Talk, parse_rtp
from cams.speaker_session import Connection, Session, Track


class MediaMixin:
    # -- the media -----------------------------------------------------------

    def on_frame(self, conn: Connection, channel: int, payload: bytes, t: int, w: int) -> None:
        session = conn.session
        if session is None:
            return
        session.last_activity = time.monotonic()
        for track in session.tracks.values():
            if channel == track.rtp_ch and track.kind == "backchannel":
                self.on_audio(session, track, payload, t, w)
                return
            if channel == track.rtcp_ch and track.kind == "backchannel" and session.talk is not None:
                session.talk.add_rtcp(t, w, payload)
                return

    def on_audio(self, session: Session, track: Track, data: bytes, t: int, w: int) -> None:
        talk = session.talk
        if talk is None or session.ended:
            return
        parsed = parse_rtp(data)
        if parsed is None:
            talk.counts["malformed"] += 1
            return
        _, seq, ts, ssrc, marker, pt, payload = parsed
        if pt not in {f.pt for f in self.formats}:
            talk.counts["unknown_pt"] += 1
        if self.config.profile == "reolink" and not (len(payload) == 1024 and ts == 0 and marker):
            talk.counts["off_profile"] += 1
            if self.config.profile_strict:
                return
        if talk.add_packet(Packet(t, w, seq, ts, ssrc, marker, pt, payload)):
            self._after_packet(session, track, talk)

    def _after_packet(self, session: Session, track: Track, talk: Talk) -> None:
        c = self.config
        n = len(talk.packets)
        loop = asyncio.get_running_loop()
        if c.stall_after_packets is not None and n == c.stall_after_packets:
            self.capture.event("stall", talk=talk.index)
            session.stalled = True
            if track.transport == "tcp":
                session.conn.transport.pause_reading()  # the client's sends back up in its socket, as a stuck camera's do
            if c.stall_s is not None:
                loop.call_later(c.stall_s, self._resume, session)
        if c.close_after_packets is not None and n == c.close_after_packets:
            self.close_mid_talk(session)  # now: what the same read still holds is not recorded
        if c.close_after_s is not None and n == 1:
            loop.call_later(c.close_after_s, self.close_mid_talk, session)

    def _resume(self, session: Session) -> None:
        session.stalled = False
        if not session.conn.transport.is_closing():
            session.conn.transport.resume_reading()  # a no-op when the stalled talk was on UDP
            session.conn.resume()

    def close_mid_talk(self, session: Session) -> None:
        if session.ended:
            return
        self.capture.event("close_mid_talk", talk=session.talk.index if session.talk else None)
        self.end_session(session, "close_mid_talk")
        if self.config.close_kind == "rst":
            session.conn.transport.abort()
        else:
            session.conn.transport.close()

    def end_session(self, session: Session, reason: str) -> None:
        if session.ended:
            return
        session.ended = True
        self.sessions.pop(session.id, None)
        if session.video_sub is not None and self.video is not None:
            self.video.subscribers.discard(session.video_sub)
        for track in session.tracks.values():
            for udp in (track.udp_rtp, track.udp_rtcp):
                if udp is not None:
                    udp.close()
        talk = session.talk
        if talk is not None and talk.end_reason is None:
            talk.end_t_ns, talk.end_wall_ns, talk.end_reason = time.perf_counter_ns(), time.time_ns(), reason
            self.capture.event("talk_end", talk=talk.index, reason=reason, packets=len(talk.packets))
            if self.config.out_dir:
                asyncio.get_running_loop().run_in_executor(None, self.flush)

    def connection_lost(self, conn: Connection) -> None:
        self.connections.discard(conn)
        if conn.session is not None:
            self.end_session(conn.session, "closed")
