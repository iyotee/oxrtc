//! The str0m side of one pulled session, with no socket and no task: the
//! `Rtc`, its SDP exchange, what its events mean, and the keyframe requests.
//! [`super::io`] drives it.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use oxrtc_core::{LocalCandidate, PeerConfig, PeerError, PeerMedia, ProducerSink};
use str0m::RtcError;
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::media::{Direction, KeyframeRequestKind, MediaData, Mid};
use str0m::net::{Protocol, Receive, TcpType, Transmit};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::{mpsc, watch};

use super::admit::Admission;
use super::frames::{Incoming, Publisher};
use super::keyframe::Keyframes;
use super::offer::{
    active_line, answer_config, check_sdp, host_line, offer_config, remote_lines, rtc_direction, rtc_kind,
};
use super::remote::Remotes;
use super::session::Shared;
use super::stats::Reception;
use super::timing::Report;
use crate::candidates::readable;

pub(crate) struct Engine {
    pub(crate) shared: Arc<Shared>,
    pub(crate) connected: watch::Sender<Option<Result<(), PeerError>>>,
    candidates: mpsc::Sender<LocalCandidate>,
    hosts: Vec<SocketAddr>,
    tcp_hosts: Vec<IpAddr>,
    /// What the ICE servers gave before the SDP was made.
    relayed: Vec<SocketAddr>,
    reflexive: Vec<(SocketAddr, SocketAddr)>,
    config: PeerConfig,
    pub(crate) publisher: Publisher,
    rtc: Option<Rtc>,
    pending: Option<SdpPendingOffer>,
    mids: Vec<Mid>,
    /// Transmits waiting for the socket.
    pub(crate) out: Vec<Transmit>,
    handshake_at: Option<Instant>,
    keyframes: Keyframes,
    reception: Reception,
    is_connected: bool,
    last_seq: HashMap<Mid, u64>,
    admission: Admission,
    pub(crate) remotes: Remotes,
}

impl Engine {
    pub(crate) fn new(
        config: PeerConfig,
        sink: ProducerSink,
        hosts: Vec<SocketAddr>,
        tcp_hosts: Vec<IpAddr>,
        candidates: mpsc::Sender<LocalCandidate>,
        connected: watch::Sender<Option<Result<(), PeerError>>>,
        shared: Arc<Shared>,
    ) -> Self {
        let publisher = Publisher::new(sink, config.timeouts.tracks_gather);
        let admission = Admission::new(config.signalling_ip, config.candidates_any);
        Self {
            shared,
            connected,
            candidates,
            hosts,
            tcp_hosts,
            relayed: Vec::new(),
            reflexive: Vec::new(),
            config,
            publisher,
            rtc: None,
            pending: None,
            mids: Vec::new(),
            out: Vec::new(),
            handshake_at: None,
            keyframes: Keyframes::default(),
            reception: Reception::default(),
            is_connected: false,
            last_seq: HashMap::new(),
            admission,
            remotes: Remotes::default(),
        }
    }

    /// Builds the `Rtc` of this session with its host candidates, and tells
    /// the candidate stream about them.
    fn build(&mut self, config: str0m::RtcConfig) -> Result<&mut Rtc, PeerError> {
        if self.rtc.is_some() {
            return Err(PeerError::Protocol("this session already took a role".to_owned()));
        }
        let mut rtc = config.set_ice_lite(false).set_stats_interval(Some(super::stats::INTERVAL)).build(Instant::now());
        for addr in &self.hosts {
            let Some((candidate, line)) = host_line(*addr) else { continue };
            if rtc.add_local_candidate(candidate).is_some() {
                let _ = self.candidates.try_send(LocalCandidate::Line(line));
            }
        }
        let servers = self.reflexive.iter().map(|(mapped, base)| Candidate::server_reflexive(*mapped, *base, "udp"));
        let relays = self.relayed.iter().map(|relayed| {
            let base = self.hosts.iter().find(|h| h.is_ipv4() == relayed.is_ipv4()).copied().unwrap_or(*relayed);
            Candidate::relayed(*relayed, base, "udp")
        });
        for candidate in servers.chain(relays).filter_map(Result::ok) {
            if let Some(added) = rtc.add_local_candidate(candidate) {
                let line = added.to_sdp_string();
                let _ =
                    self.candidates.try_send(LocalCandidate::Line(line.strip_prefix("a=").unwrap_or(&line).to_owned()));
            }
        }
        // The TCP active candidates are said to the peer, not given to ICE:
        // their port is not known until a connection opens (RFC 6544).
        for line in self.tcp_hosts.iter().filter_map(|ip| active_line(*ip)) {
            let _ = self.candidates.try_send(LocalCandidate::Line(line));
        }
        let _ = self.candidates.try_send(LocalCandidate::End);
        Ok(self.rtc.insert(rtc))
    }

    /// The offerer's first step: the SDP offer for `media`.
    pub(crate) fn offer(&mut self, media: &[PeerMedia]) -> Result<String, PeerError> {
        let config = offer_config(media)?;
        let channel = self.config.data_channel.clone();
        let rtc = self.build(config)?;
        let mut api = rtc.sdp_api();
        let mut mids = Vec::new();
        for line in media {
            let kind = rtc_kind(line.kind)
                .ok_or_else(|| PeerError::Unsupported("a data track is not carried over WebRTC yet".into()))?;
            mids.push(api.add_media(kind, rtc_direction(line.direction), None, None, None));
        }
        if let Some(label) = channel {
            api.add_channel(label);
        }
        let (offer, pending) = api.apply().ok_or_else(|| PeerError::Protocol("str0m made no offer".to_owned()))?;
        self.pending = Some(pending);
        self.mids = mids;
        Ok(offer.to_sdp_string())
    }

    /// The offerer's second step.
    pub(crate) fn accept_answer(&mut self, sdp: &str, now: Instant) -> Result<(), PeerError> {
        check_sdp(sdp)?;
        let sdp = self.admission.filter_sdp(sdp);
        self.count_refused();
        let sdp = sdp.as_str();
        let pending = self.pending.take().ok_or_else(|| PeerError::Protocol("an answer without an offer".into()))?;
        self.remotes.note_sdp(sdp);
        let answer =
            SdpAnswer::from_sdp_string(&readable(sdp)).map_err(|e| PeerError::Protocol(format!("the answer: {e}")))?;
        let rtc = self.rtc.as_mut().ok_or_else(|| PeerError::Protocol("an answer without an offer".into()))?;
        rtc.sdp_api().accept_answer(pending, answer).map_err(|e| PeerError::Protocol(format!("the answer: {e}")))?;
        self.handshake_at = Some(now + self.config.timeouts.handshake);
        Ok(())
    }

    /// The answerer's only step.
    pub(crate) fn accept_offer(&mut self, sdp: &str, now: Instant) -> Result<String, PeerError> {
        check_sdp(sdp)?;
        let sdp = self.admission.filter_sdp(sdp);
        self.count_refused();
        let sdp = sdp.as_str();
        self.remotes.note_sdp(sdp);
        let offer =
            SdpOffer::from_sdp_string(&readable(sdp)).map_err(|e| PeerError::Protocol(format!("the offer: {e}")))?;
        let rtc = self.build(answer_config())?;
        let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| PeerError::Protocol(format!("the offer: {e}")))?;
        self.handshake_at = Some(now + self.config.timeouts.handshake);
        Ok(answer.to_sdp_string())
    }

    /// One trickle message from the peer: each candidate that passes the
    /// admission rule is given to ICE, the others are counted and dropped.
    pub(crate) fn remote_candidate(&mut self, message: &str) -> Result<(), PeerError> {
        let lines = remote_lines(message)?;
        let rtc = self.rtc.as_mut().ok_or_else(|| PeerError::Protocol("a candidate before the SDP".into()))?;
        for line in lines {
            if let Err(why) = self.admission.admit(line) {
                tracing::debug!(why = why.as_str(), "a trickled candidate was not taken");
                continue;
            }
            let candidate = Candidate::from_sdp_string(line).map_err(|e| PeerError::Protocol(format!("{e}")))?;
            rtc.add_remote_candidate(candidate);
            self.remotes.note(line);
        }
        self.count_refused();
        Ok(())
    }

    /// The name to resolve for the admission rule, while the signalling
    /// host's address is unknown.
    pub(crate) fn signalling_name(&self) -> Option<&str> {
        self.admission.signalling_unknown().then_some(()).and(self.config.signalling_name.as_deref())
    }

    pub(crate) fn set_signalling(&mut self, ip: std::net::IpAddr) {
        self.admission.set_signalling(ip);
    }

    fn count_refused(&self) {
        self.shared.candidates_refused.store(self.admission.refused(), Ordering::Relaxed);
    }

    /// The relayed addresses, and the reflexive ones with the socket's own,
    /// that the SDP and the candidate stream are to carry.
    pub(crate) fn gathered(&mut self, relayed: Vec<SocketAddr>, reflexive: Vec<(SocketAddr, SocketAddr)>) {
        self.relayed = relayed;
        self.reflexive = reflexive;
    }

    /// A TCP connection opened from `local`: a local candidate of ICE from
    /// now on.
    pub(crate) fn tcp_open(&mut self, local: SocketAddr) {
        let candidate = Candidate::builder().tcp().host(local).tcptype(TcpType::Active).build();
        if let (Some(rtc), Ok(candidate)) = (self.rtc.as_mut(), candidate) {
            rtc.add_local_candidate(candidate);
        }
    }

    /// Whether the SDP is exchanged and the peer connection is not up yet.
    pub(crate) fn connecting(&self) -> bool {
        self.handshake_at.is_some()
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.is_connected
    }

    /// A datagram or a TCP frame from the network, at `now`.
    pub(crate) fn receive(
        &mut self,
        now: Instant,
        proto: Protocol,
        source: SocketAddr,
        destination: SocketAddr,
        data: &[u8],
    ) -> Result<(), PeerError> {
        let Some(rtc) = self.rtc.as_mut() else { return Ok(()) };
        let Ok(contents) = data.try_into() else { return Ok(()) };
        rtc.handle_input(Input::Receive(now, Receive { proto, source, destination, contents }))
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
        if self.keyframes.next_due().is_some_and(|at| now >= at) {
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
        let own = [self.publisher.deadline(), self.handshake_at, self.keyframes.next_due()];
        Ok(own.into_iter().flatten().chain(next).min())
    }

    fn event(&mut self, event: Event, now: Instant) -> Result<(), PeerError> {
        match event {
            Event::Connected => {
                self.is_connected = true;
                self.handshake_at = None;
                self.count_lines();
                self.connected.send_replace(Some(Ok(())));
                self.want_pictures(now, false);
            }
            // Before the peer connection is up, "no pair can work" is not the
            // end: a TCP connection that opens brings a new one, and the
            // handshake's time limit bounds the wait.
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) if self.is_connected => {
                return Err(PeerError::Unreachable("ICE disconnected".to_owned()));
            }
            Event::Closed => return Err(PeerError::Unreachable("closed by the peer".to_owned())),
            Event::MediaAdded(added) => {
                if self.mids.len() < super::frames::MAX_LINES && !self.mids.contains(&added.mid) {
                    self.mids.push(added.mid);
                }
                // The lines an answerer follows are known when the offer is
                // applied, before it connects: the track list must not wait
                // out its gathering time for a line count it could have had.
                self.count_lines();
            }
            Event::MediaData(data) => self.media(&data, now),
            Event::MediaIngressStats(stats) => {
                self.reception.ingress(&stats, &self.shared);
                self.reception.bitrate(now, self.shared.bytes.load(Ordering::Relaxed), &self.shared);
            }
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
            sender: data.last_sender_info.as_ref().map(|info| Report {
                ntp: info.ntp_time,
                rtp: u32::try_from(info.rtp_time.numer() & u64::from(u32::MAX)).unwrap_or(0),
            }),
            data: &data.data,
        };
        self.reception.clock(data.mid, unit.clock_rate);
        let video = spec.codec.is_video();
        if self.publisher.push(&unit, now).keyframe_wanted && video {
            self.keyframes.want(data.mid, now);
        } else if video && !self.publisher.video_waiting(data.mid) {
            self.keyframes.done(data.mid);
        }
        if self.keyframes.next_due().is_some_and(|at| now >= at) {
            self.ask_for_pictures(now);
        }
    }

    /// A picture is wanted on every video line (the session connected, or a
    /// consumer asked: `hurry` puts the request ahead of the schedule, within
    /// the rate bound of [`super::keyframe`]).
    pub(crate) fn want_pictures(&mut self, now: Instant, hurry: bool) {
        let Some(rtc) = self.rtc.as_ref() else { return };
        for mid in &self.mids {
            if rtc.media(*mid).is_none_or(|m| m.kind() != str0m::media::MediaKind::Video) {
                continue;
            }
            if hurry {
                self.keyframes.hurry(*mid, now);
            } else {
                self.keyframes.want(*mid, now);
            }
        }
        self.ask_for_pictures(now);
    }

    /// Sends the requests that are due: a `PLI`, or a `FIR` where the answer
    /// negotiated one and the schedule says so.
    fn ask_for_pictures(&mut self, now: Instant) {
        let Some(rtc) = self.rtc.as_mut() else { return };
        for mid in &self.mids {
            let Some(mut writer) = rtc.writer(*mid) else { continue };
            let fir = writer.is_request_keyframe_possible(KeyframeRequestKind::Fir);
            let Some(kind) = self.keyframes.take(*mid, now, fir) else { continue };
            match writer.request_keyframe(None, kind) {
                Ok(()) => {
                    let counter = match kind {
                        KeyframeRequestKind::Pli => &self.shared.pli_sent,
                        KeyframeRequestKind::Fir => &self.shared.fir_sent,
                    };
                    counter.fetch_add(1, Ordering::Relaxed);
                }
                // The peer's stream is known from its first packet: until
                // then there is no SSRC to ask about.
                Err(RtcError::NoReceiverSource(_)) => self.keyframes.unsent(*mid, now),
                // Not negotiated for this line (audio, or no PLI in its
                // answer): the line is not asked again.
                Err(_) => self.keyframes.done(*mid),
            }
        }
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
