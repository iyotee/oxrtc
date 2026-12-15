//! The str0m side of one pulled session, with no socket and no task: the
//! `Rtc`, its SDP exchange, what its events mean, and the keyframe requests.
//! [`super::io`] drives it.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use oxrtc_core::{LocalCandidate, PeerConfig, PeerError, PeerMedia, ProducerSink};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::media::{Direction, KeyframeRequestKind, MediaData, Mid};
use str0m::net::{Protocol, Receive, Transmit};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::{mpsc, watch};

use super::frames::{Incoming, Publisher};
use super::offer::{answer_config, check_sdp, host_line, offer_config, remote_lines, rtc_direction, rtc_kind};
use super::session::Shared;

/// How often a picture that has not started is asked for again (WP2 refines
/// this: FIR, repair, a consumer's own request).
const KEYFRAME_EVERY: Duration = Duration::from_secs(1);

pub(crate) struct Engine {
    pub(crate) shared: Arc<Shared>,
    pub(crate) connected: watch::Sender<Option<Result<(), PeerError>>>,
    candidates: mpsc::Sender<LocalCandidate>,
    hosts: Vec<SocketAddr>,
    config: PeerConfig,
    pub(crate) publisher: Publisher,
    rtc: Option<Rtc>,
    pending: Option<SdpPendingOffer>,
    mids: Vec<Mid>,
    /// Transmits waiting for the socket.
    pub(crate) out: Vec<Transmit>,
    handshake_at: Option<Instant>,
    keyframe_at: Option<Instant>,
    is_connected: bool,
    last_seq: HashMap<Mid, u64>,
    peer: Option<SocketAddr>,
}

impl Engine {
    pub(crate) fn new(
        config: PeerConfig,
        sink: ProducerSink,
        hosts: Vec<SocketAddr>,
        candidates: mpsc::Sender<LocalCandidate>,
        connected: watch::Sender<Option<Result<(), PeerError>>>,
        shared: Arc<Shared>,
    ) -> Self {
        let publisher = Publisher::new(sink, config.timeouts.tracks_gather);
        Self {
            shared,
            connected,
            candidates,
            hosts,
            config,
            publisher,
            rtc: None,
            pending: None,
            mids: Vec::new(),
            out: Vec::new(),
            handshake_at: None,
            keyframe_at: None,
            is_connected: false,
            last_seq: HashMap::new(),
            peer: None,
        }
    }

    /// Builds the `Rtc` of this session with its host candidates, and tells
    /// the candidate stream about them.
    fn build(&mut self, config: str0m::RtcConfig) -> Result<&mut Rtc, PeerError> {
        if self.rtc.is_some() {
            return Err(PeerError::Protocol("this session already took a role".to_owned()));
        }
        let mut rtc = config.set_ice_lite(false).set_stats_interval(None).build(Instant::now());
        for addr in &self.hosts {
            let Some((candidate, line)) = host_line(*addr) else { continue };
            if rtc.add_local_candidate(candidate).is_some() {
                let _ = self.candidates.try_send(LocalCandidate::Line(line));
            }
        }
        let _ = self.candidates.try_send(LocalCandidate::End);
        Ok(self.rtc.insert(rtc))
    }

    /// The offerer's first step: the SDP offer for `media`.
    pub(crate) fn offer(&mut self, media: &[PeerMedia]) -> Result<String, PeerError> {
        let config = offer_config(media)?;
        let rtc = self.build(config)?;
        let mut api = rtc.sdp_api();
        let mut mids = Vec::new();
        for line in media {
            let kind = rtc_kind(line.kind)
                .ok_or_else(|| PeerError::Unsupported("a data track is not carried over WebRTC yet".into()))?;
            mids.push(api.add_media(kind, rtc_direction(line.direction), None, None, None));
        }
        let (offer, pending) = api.apply().ok_or_else(|| PeerError::Protocol("str0m made no offer".to_owned()))?;
        self.pending = Some(pending);
        self.mids = mids;
        Ok(offer.to_sdp_string())
    }

    /// The offerer's second step.
    pub(crate) fn accept_answer(&mut self, sdp: &str, now: Instant) -> Result<(), PeerError> {
        check_sdp(sdp)?;
        let pending = self.pending.take().ok_or_else(|| PeerError::Protocol("an answer without an offer".into()))?;
        let answer = SdpAnswer::from_sdp_string(sdp).map_err(|e| PeerError::Protocol(format!("the answer: {e}")))?;
        let rtc = self.rtc.as_mut().ok_or_else(|| PeerError::Protocol("an answer without an offer".into()))?;
        rtc.sdp_api().accept_answer(pending, answer).map_err(|e| PeerError::Protocol(format!("the answer: {e}")))?;
        self.handshake_at = Some(now + self.config.timeouts.handshake);
        Ok(())
    }

    /// The answerer's only step.
    pub(crate) fn accept_offer(&mut self, sdp: &str, now: Instant) -> Result<String, PeerError> {
        check_sdp(sdp)?;
        let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| PeerError::Protocol(format!("the offer: {e}")))?;
        let rtc = self.build(answer_config())?;
        let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| PeerError::Protocol(format!("the offer: {e}")))?;
        self.handshake_at = Some(now + self.config.timeouts.handshake);
        Ok(answer.to_sdp_string())
    }

    /// One trickle message from the peer.
    pub(crate) fn remote_candidate(&mut self, message: &str) -> Result<(), PeerError> {
        let lines = remote_lines(message)?;
        let rtc = self.rtc.as_mut().ok_or_else(|| PeerError::Protocol("a candidate before the SDP".into()))?;
        for line in lines {
            let candidate = Candidate::from_sdp_string(line).map_err(|e| PeerError::Protocol(format!("{e}")))?;
            rtc.add_remote_candidate(candidate);
        }
        Ok(())
    }

    /// A datagram from the network, at `now`.
    pub(crate) fn receive(
        &mut self,
        now: Instant,
        source: SocketAddr,
        destination: SocketAddr,
        data: &[u8],
    ) -> Result<(), PeerError> {
        let Some(rtc) = self.rtc.as_mut() else { return Ok(()) };
        let Ok(contents) = data.try_into() else { return Ok(()) };
        if self.is_connected && self.peer != Some(source) {
            self.peer = Some(source);
            *self.shared.peer.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(source.to_string());
        }
        rtc.handle_input(Input::Receive(now, Receive { proto: Protocol::Udp, source, destination, contents }))
            .map_err(|e| PeerError::Protocol(e.to_string()))
    }

    /// The time has come that [`Self::poll`] last said.
    pub(crate) fn timeout(&mut self, now: Instant) -> Result<(), PeerError> {
        if let Some(rtc) = self.rtc.as_mut() {
            rtc.handle_input(Input::Timeout(now)).map_err(|e| PeerError::Protocol(e.to_string()))?;
        }
        self.publisher.tick(now);
        if self.handshake_at.is_some_and(|at| now >= at) {
            return Err(PeerError::Unreachable(format!(
                "ICE and DTLS did not connect within {} s",
                self.config.timeouts.handshake.as_secs()
            )));
        }
        if self.keyframe_at.is_some_and(|at| now >= at) {
            self.ask_for_pictures(now);
        }
        Ok(())
    }

    /// Runs str0m until it has nothing to do, and returns when it next needs
    /// the clock (or one of this engine's own timers does).
    pub(crate) fn poll(&mut self, now: Instant) -> Result<Option<Instant>, PeerError> {
        let mut next: Option<Instant> = None;
        while let Some(rtc) = self.rtc.as_mut() {
            match rtc.poll_output().map_err(|e| PeerError::Protocol(e.to_string()))? {
                Output::Timeout(at) => {
                    next = Some(at);
                    break;
                }
                Output::Transmit(transmit) => self.out.push(transmit),
                Output::Event(event) => self.event(event, now)?,
            }
        }
        let own = [self.publisher.deadline(), self.handshake_at, self.keyframe_at];
        Ok(own.into_iter().flatten().chain(next).min())
    }

    fn event(&mut self, event: Event, now: Instant) -> Result<(), PeerError> {
        match event {
            Event::Connected => {
                self.is_connected = true;
                self.handshake_at = None;
                self.count_lines();
                self.connected.send_replace(Some(Ok(())));
                self.keyframe_at = Some(now);
                self.ask_for_pictures(now);
            }
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                return Err(PeerError::Unreachable("ICE disconnected".to_owned()));
            }
            Event::Closed => return Err(PeerError::Unreachable("closed by the peer".to_owned())),
            Event::MediaAdded(added) => {
                if self.mids.len() < super::frames::MAX_LINES && !self.mids.contains(&added.mid) {
                    self.mids.push(added.mid);
                }
            }
            Event::MediaData(data) => self.media(&data, now),
            _ => {}
        }
        Ok(())
    }

    /// How many lines carry media this session follows, once the negotiation
    /// is complete.
    fn count_lines(&mut self) {
        let Some(rtc) = self.rtc.as_ref() else { return };
        let lines = self
            .mids
            .iter()
            .filter_map(|mid| rtc.media(*mid))
            .filter(|m| !m.disabled() && matches!(m.direction(), Direction::RecvOnly | Direction::SendRecv))
            .count();
        self.publisher.expect(lines);
    }

    fn media(&mut self, data: &MediaData, now: Instant) {
        let spec = data.params.spec();
        let (first, last) = (**data.seq_range.start(), **data.seq_range.end());
        let packets = last.saturating_sub(first).saturating_add(1);
        let missing = match self.last_seq.insert(data.mid, last) {
            Some(before) if first > before.saturating_add(1) && first - before < 1 << 15 => first - before - 1,
            _ => 0,
        };
        let counters = &self.shared;
        counters.packets.fetch_add(packets, Ordering::Relaxed);
        counters.bytes.fetch_add(data.data.len() as u64, Ordering::Relaxed);
        counters.lost.fetch_add(missing, Ordering::Relaxed);
        let unit = Incoming {
            mid: data.mid,
            codec: spec.codec,
            clock_rate: spec.clock_rate.get(),
            channels: u16::from(spec.channels.unwrap_or(1)),
            time: data.time.numer(),
            at: data.network_time,
            contiguous: data.contiguous,
            keyframe: data.is_keyframe(),
            data: &data.data,
        };
        if self.publisher.push(&unit, now).keyframe_wanted {
            self.keyframe_at.get_or_insert(now);
        }
    }

    /// Asks for a keyframe on every video line that has none yet, and again
    /// in a second if some still has not.
    fn ask_for_pictures(&mut self, now: Instant) {
        let Some(rtc) = self.rtc.as_mut() else { return };
        let mut waiting = false;
        for mid in &self.mids {
            if rtc.media(*mid).is_none_or(|m| m.kind() != str0m::media::MediaKind::Video) {
                continue;
            }
            if !self.publisher.video_waiting(*mid) {
                continue;
            }
            waiting = true;
            if let Some(mut writer) = rtc.writer(*mid)
                && writer.request_keyframe(None, KeyframeRequestKind::Pli).is_ok()
            {
                self.shared.pli_sent.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.keyframe_at = waiting.then_some(now + KEYFRAME_EVERY);
    }

    /// Closes the session properly (DTLS close_notify, RTCP BYE) and leaves
    /// what that sends in [`Self::out`].
    pub(crate) fn close(&mut self) {
        let Some(rtc) = self.rtc.as_mut() else { return };
        let _ = rtc.close();
        for _ in 0..32 {
            match rtc.poll_output() {
                Ok(Output::Transmit(transmit)) => self.out.push(transmit),
                Ok(Output::Event(_)) => {}
                _ => break,
            }
        }
    }
}
