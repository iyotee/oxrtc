//! A publishing session: `ANNOUNCE` on a registered token or, for an
//! authenticated client, on a stream's name (`recorder_named.rs`), `SETUP`
//! with `mode=record`, `RECORD`, then RTP depacketized into the sink.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{Admission, CancellationToken, Frame, Ingest, ProducerSink, PublishLease};
use rtsp_types::StatusCode;
use rtsp_types::headers::{SESSION, TRANSPORT};
use tokio::time::Instant;

use crate::Shared;
use crate::conn::{Reply, Req, is_loopback, target};
use crate::publish::PUBLISH_PREFIX;
use crate::recorder_dating::Dating;
use crate::recorder_udp::{PublisherLeg, SILENCE};
use crate::sdp::{Announced, Announcement, Medium, parse_announce_report};
use crate::transport::{self, LowerTransport, Role};
use crate::udp::{Datagram, SenderInfo};
use crate::wire::reply;
use oxrtc_depacketize::{Depacketized, TrackDepacketizer};

/// A media of the announcement.
pub(crate) struct Track {
    /// Its `a=control`, which names it in a `SETUP`.
    pub(crate) control: Option<String>,
    /// How it is carried; `None` for a media this server does not carry,
    /// whose `SETUP` is answered and whose data is dropped.
    pub(crate) carried: Option<Carried>,
    /// Interleaved RTP and RTCP channels, once set up.
    pub(crate) channels: Option<(u8, u8)>,
}

/// What a carried media needs to become frames.
pub(crate) struct Carried {
    pub(crate) announced: Announced,
    pub(crate) depacketizer: TrackDepacketizer,
}

/// A publishing session.
pub(crate) struct Recorder {
    /// Where the frames go: a token's sink from the `ANNOUNCE` on, a lease's
    /// from the `RECORD` on.
    pub(crate) sink: Option<ProducerSink>,
    /// What `RECORD` takes the stream with, for a client admitted by name.
    pub(crate) admitted: Option<(Arc<Ingest>, Admission)>,
    /// The hold on the stream, once `RECORD` took it; dropping it ends the
    /// publication.
    pub(crate) lease: Option<PublishLease>,
    /// Cancelled when the publication is over, whoever ended it.
    pub(crate) ended: CancellationToken,
    /// Whether dropping this cancels `ended` (a name's, which nobody else
    /// holds); a token's belongs to the registry.
    pub(crate) owns_ended: bool,
    pub(crate) tracks: Vec<Track>,
    /// Indexes into `tracks`, in `SETUP` order: the published track list.
    pub(crate) published: Vec<usize>,
    pub(crate) recording: bool,
    pub(crate) deadline: Option<Instant>,
    /// How long it may stay silent once recording, when the client asked
    /// (`?timeout=` on the `ANNOUNCE`, go2rtc's).
    pub(crate) idle: Option<Duration>,
    scratch: Vec<Depacketized>,
    errors: u64,
    /// Whether the tracks travel over UDP, once the first is set up (a
    /// session's tracks travel the same way).
    over_udp: Option<bool>,
    /// The sockets and queue of a publisher over UDP.
    pub(crate) udp: Option<PublisherLeg>,
    /// Packets out of a reorder buffer, on their way to the depacketizer.
    ordered: Vec<bytes::Bytes>,
    /// When `RECORD` was answered.
    recording_since: Option<Instant>,
    /// Where each track's first frame is placed (UDP publishers).
    dating: Dating,
    /// The RTP timestamp of each track's first packet, by position.
    first_rtp: Vec<Option<u32>>,
    /// The last sender report of each track over TCP, by position.
    tcp_senders: Vec<Option<SenderInfo>>,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.owns_ended {
            self.ended.cancel();
        }
        if self.errors > 0 {
            tracing::debug!(errors = self.errors, "rtsp: publication had depacketization errors");
        }
    }
}

/// The medias of an announced SDP as tracks to set up, in the order the SDP
/// listed them. A media whose depacketizer cannot be built is one that is
/// not carried.
pub(crate) fn tracks_of(announcement: Announcement, max_frame_bytes: usize) -> Vec<Track> {
    announcement
        .media
        .into_iter()
        .map(|medium| match medium {
            Medium::Carried(announced) => {
                let control = announced.control.clone();
                let depacketizer =
                    TrackDepacketizer::new(announced.spec.clone(), announced.info.codec, max_frame_bytes).ok();
                Track {
                    control,
                    carried: depacketizer.map(|depacketizer| Carried { announced, depacketizer }),
                    channels: None,
                }
            }
            Medium::Skipped(skipped) => Track { control: skipped.control, carried: None, channels: None },
        })
        .collect()
}

/// The path of a URL, without its scheme, authority, query and outer slashes
/// (`rtsp://h:554/live/trackID=1?x=1` is `live/trackID=1`); a bare path is
/// itself.
fn url_path(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest.split_once('/').map_or("", |(_, path)| path));
    rest.trim_matches('/')
}

impl Recorder {
    /// A session with its tracks and nothing held yet.
    pub(crate) fn new(tracks: Vec<Track>, ended: CancellationToken, owns_ended: bool, wait: Duration) -> Self {
        Self {
            sink: None,
            admitted: None,
            lease: None,
            ended,
            owns_ended,
            tracks,
            published: Vec::new(),
            recording: false,
            deadline: Instant::now().checked_add(wait),
            idle: None,
            scratch: Vec::new(),
            errors: 0,
            over_udp: None,
            udp: None,
            ordered: Vec::new(),
            recording_since: None,
            dating: Dating::default(),
            first_rtp: Vec::new(),
            tcp_senders: Vec::new(),
        }
    }

    /// Takes a registered token from a loopback peer and reads its SDP.
    pub(crate) fn announce(shared: &Shared, peer: SocketAddr, request: &Req) -> Result<(Self, Reply), Reply> {
        let fail = |status| reply(request, status).build(Vec::new());
        let (path, _) = target(request).ok_or_else(|| fail(StatusCode::BadRequest))?;
        let Some(token) = path.strip_prefix(PUBLISH_PREFIX) else { return Err(fail(StatusCode::Forbidden)) };
        if !is_loopback(peer.ip()) {
            return Err(fail(StatusCode::Forbidden));
        }
        let limits = shared.hub.limits();
        let announcement = parse_announce_report(request.body(), limits.max_tracks_per_source).map_err(|error| {
            tracing::debug!(%error, "rtsp: refused announce");
            fail(StatusCode::BadRequest)
        })?;
        let tracks = tracks_of(announcement, limits.max_frame_bytes);
        if !tracks.iter().any(|track| track.carried.is_some()) {
            return Err(fail(StatusCode::UnsupportedMediaType));
        }
        // Only once the request is known good: claiming ends the previous session.
        let claim = shared.publishers.claim(token).ok_or_else(|| fail(StatusCode::NotFound))?;
        let mut recorder = Self::new(tracks, claim.session, false, shared.config.setup_play_timeout);
        recorder.sink = Some(claim.sink);
        Ok((recorder, reply(request, StatusCode::Ok).build(Vec::new())))
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Cancelled when the publication is over: its token deregistered or
    /// claimed by a newer session, or its lease closed.
    pub(crate) fn session_token(&self) -> CancellationToken {
        self.ended.clone()
    }

    /// How long it may stay silent, when it said.
    pub(crate) fn idle(&self) -> Option<Duration> {
        self.idle
    }

    fn find(&self, uri: &str) -> Option<usize> {
        let wanted = url_path(uri);
        let controls = || self.tracks.iter().enumerate().filter_map(|(i, t)| Some((i, t.control.as_deref()?)));
        // The whole control, absolute or relative, then its last segment (an
        // encoder that wrote its own address in an absolute control is behind
        // another one by the time it reaches us), then the first media not
        // yet set up (no control at all: the URL itself, in order).
        let whole = controls().find(|(_, c)| {
            let c = if c.contains("://") || c.starts_with('/') { url_path(c) } else { c.trim_matches('/') };
            !c.is_empty() && (wanted == c || wanted.ends_with(&format!("/{c}")))
        });
        let last = || {
            let tail = wanted.rsplit('/').next().filter(|t| !t.is_empty())?;
            controls().find(|(_, c)| url_path(c).rsplit('/').next() == Some(tail))
        };
        whole.or_else(last).map(|(i, _)| i).or_else(|| self.tracks.iter().position(|t| t.channels.is_none()))
    }

    pub(crate) fn setup(&mut self, request: &Req, session: &str, shared: &Shared, ip: IpAddr) -> Reply {
        let fail = |status| reply(request, status).build(Vec::new());
        if self.recording {
            return fail(StatusCode::MethodNotValidInThisState);
        }
        let offers = match transport::offers(request) {
            Ok(Some(offers)) => offers,
            Ok(None) => return fail(StatusCode::UnsupportedTransport),
            Err(bad) => {
                tracing::debug!(why = bad.why(), "rtsp: publisher SETUP refused");
                return fail(StatusCode::BadRequest);
            }
        };
        // UDP runs when its sockets are bound and this client can be sent to.
        let mux = shared.udp.as_ref().filter(|mux| mux.serves(ip));
        let running: &[LowerTransport] =
            if mux.is_some() { &[LowerTransport::Tcp, LowerTransport::Udp] } else { &[LowerTransport::Tcp] };
        let Some(offer) = transport::choose_among(
            &offers,
            &transport::listed_for(&shared.config.transports, ip),
            running,
            Role::Publisher,
        ) else {
            return fail(StatusCode::UnsupportedTransport);
        };
        let over_udp = offer.lower == Some(LowerTransport::Udp);
        if self.over_udp.is_some_and(|first| first != over_udp) {
            return fail(StatusCode::BadRequest);
        }
        let uri = request.request_uri().map(|u| u.as_str().to_owned()).unwrap_or_default();
        let Some(index) = self.find(&uri) else { return fail(StatusCode::NotFound) };
        // A track is set up once.
        if self.tracks.get(index).is_some_and(|t| t.channels.is_some()) {
            return fail(StatusCode::BadRequest);
        }
        let taken: Vec<(u8, u8)> = self.tracks.iter().filter_map(|t| t.channels).collect();
        // Over UDP the channels are only names for the two sockets.
        let asked = if over_udp { None } else { offer.channels };
        let Some(channels) = transport::assign_channels(asked, &taken) else {
            return fail(StatusCode::BadRequest);
        };
        let carried_clock = self
            .tracks
            .get(index)
            .and_then(|t| t.carried.as_ref())
            .map(|c| (self.published.len(), c.announced.spec.clock_rate));
        let header = match (over_udp, mux, offer.client_ports) {
            (true, Some(mux), Some(client_ports)) => {
                let mut leg = self.udp.take().unwrap_or_else(|| PublisherLeg::new(mux.clone()));
                // The datagrams are believed from the address of this
                // connection, whatever a `destination=` says.
                let set = leg.setup(ip, client_ports, carried_clock);
                // A leg with nothing registered is dropped: a publisher that
                // turns to TCP after a refusal is not held to UDP's silence.
                self.udp = Some(leg).filter(|leg| !leg.is_empty());
                if let Err(status) = set {
                    return fail(status);
                }
                transport::udp_record_answer(client_ports, mux.ports())
            }
            // UDP without ports to send from is no offer.
            (true, _, _) => return fail(StatusCode::BadRequest),
            (false, _, _) => transport::tcp_answer(channels, None, Role::Publisher),
        };
        self.over_udp = Some(over_udp);
        let Some(track) = self.tracks.get_mut(index) else { return fail(StatusCode::NotFound) };
        track.channels = Some(channels);
        // A media that is not carried is set up and heard no further.
        if track.carried.is_some() {
            self.published.push(index);
        }
        reply(request, StatusCode::Ok).header(TRANSPORT, header).header(SESSION, session).build(Vec::new())
    }

    pub(crate) fn record(&mut self, request: &Req, session: &str) -> Reply {
        let fail = |status| reply(request, status).build(Vec::new());
        // Something carried must be set up: a publication of media nobody carries is nothing.
        if self.published.is_empty() {
            return fail(StatusCode::MethodNotValidInThisState);
        }
        let infos = self
            .published
            .iter()
            .filter_map(|&i| self.tracks.get(i)?.carried.as_ref())
            .map(|c| c.announced.info.clone().with_params(c.depacketizer.params()))
            .collect();
        let sink = match self.take_stream() {
            Ok(sink) => sink,
            Err(status) => return fail(status),
        };
        if let Err(error) = sink.set_tracks(infos) {
            tracing::debug!(%error, "rtsp: publication tracks refused");
            self.lease = None;
            return fail(StatusCode::BadRequest);
        }
        self.sink = Some(sink);
        self.recording = true;
        self.recording_since = Some(Instant::now());
        self.deadline = None;
        if let Some(leg) = &mut self.udp {
            leg.start();
        }
        reply(request, StatusCode::Ok).header(SESSION, session).build(Vec::new())
    }

    /// One interleaved packet. RTCP and unknown channels are ignored.
    pub(crate) fn on_data(&mut self, channel: u8, packet: &[u8]) {
        if !self.recording {
            return;
        }
        let Some(position) = self
            .published
            .iter()
            .position(|&i| self.tracks.get(i).and_then(|t| t.channels).map(|c| c.0) == Some(channel))
        else {
            // The odd channel of a track carries its sender reports, which
            // date it against the others.
            let Some(position) = self
                .published
                .iter()
                .position(|&i| self.tracks.get(i).and_then(|t| t.channels).map(|c| c.1) == Some(channel))
            else {
                return;
            };
            if let Some((_, info)) = crate::udp::sender_report(packet, std::time::Instant::now()) {
                if self.tcp_senders.len() <= position {
                    self.tcp_senders.resize(position + 1, None);
                }
                if let Some(slot) = self.tcp_senders.get_mut(position) {
                    *slot = Some(info);
                }
            }
            return;
        };
        self.depacketize(position, packet);
    }

    /// One RTP packet of the track at `position` in the publication, in order.
    fn depacketize(&mut self, position: usize, packet: &[u8]) {
        let Some(carried) =
            self.published.get(position).and_then(|&i| self.tracks.get_mut(i)).and_then(|t| t.carried.as_mut())
        else {
            return;
        };
        let Ok(track_id) = u8::try_from(position) else { return };
        let clock_rate = carried.announced.spec.clock_rate.get();
        if self.first_rtp.len() <= position {
            self.first_rtp.resize(position + 1, None);
        }
        if let Some(slot @ None) = self.first_rtp.get_mut(position) {
            *slot = crate::udp::rtp_header(packet).map(|(_, timestamp, _)| timestamp);
        }
        self.scratch.clear();
        if let Err(error) = carried.depacketizer.push(packet, &mut self.scratch) {
            if self.errors == 0 {
                tracing::debug!(%error, "rtsp: first depacketization error of a publication");
            }
            self.errors += 1;
        }
        let Some(sink) = &self.sink else { return };
        for frame in self.scratch.drain(..) {
            let mut published = Frame::new(track_id, frame.pts, frame.keyframe, frame.data);
            if let Some(Some(first)) = self.first_rtp.get(position) {
                // The RTP time of this frame: the first packet's and its distance.
                let rtp = first.wrapping_add(frame.pts as u32);
                let sender = match &self.udp {
                    Some(leg) => leg.sender(position),
                    None => self.tcp_senders.get(position).copied().flatten(),
                };
                published.received =
                    self.dating.received(position, sender.as_ref(), rtp, clock_rate, published.received);
            }
            if sink.publish(published).is_err() {
                self.errors += 1;
            }
        }
    }

    /// The next datagram of a publisher over UDP; pending for any other.
    pub(crate) async fn next_datagram(&mut self) -> Datagram {
        match &mut self.udp {
            Some(leg) => match leg.next().await {
                Some(datagram) => datagram,
                None => std::future::pending().await,
            },
            None => std::future::pending().await,
        }
    }

    /// A datagram of a publisher over UDP: put in sequence, then depacketized.
    pub(crate) fn on_datagram(&mut self, datagram: Datagram) {
        if !self.recording {
            return;
        }
        let Some(buffer) = self.udp.as_mut().and_then(|leg| leg.reorder(datagram.track)) else { return };
        let mut ordered = std::mem::take(&mut self.ordered);
        buffer.push(datagram.seq, datagram.packet, datagram.at, &mut ordered);
        for packet in ordered.drain(..) {
            self.depacketize(datagram.track, &packet);
        }
        self.ordered = ordered;
    }

    /// Lets go of the packets the reorder buffers have held long enough.
    pub(crate) fn flush_due(&mut self) {
        let Some(leg) = self.udp.as_mut() else { return };
        let now = std::time::Instant::now();
        let mut due = Vec::new();
        for (position, buffer) in leg.buffers() {
            let mut out = Vec::new();
            buffer.flush_due(now, &mut out);
            due.extend(out.into_iter().map(|packet| (position, packet)));
        }
        for (position, packet) in due {
            self.depacketize(position, &packet);
        }
    }

    /// When the oldest packet a reorder buffer holds must be let go.
    pub(crate) fn reorder_deadline(&self) -> Option<Instant> {
        self.udp.as_ref().and_then(PublisherLeg::deadline).map(Instant::from_std)
    }

    /// When a publisher over UDP that sends nothing has ended.
    pub(crate) fn silent_at(&self) -> Option<Instant> {
        let leg = self.udp.as_ref()?;
        let since = self.recording_since?;
        let heard = leg.last_heard().map(Instant::from_std).map_or(since, |at| at.max(since));
        heard.checked_add(SILENCE)
    }

    /// Cancelled when a publisher over UDP says goodbye.
    pub(crate) fn udp_goodbye(&self) -> Option<CancellationToken> {
        self.udp.as_ref().map(PublisherLeg::goodbye)
    }

    /// When the publisher was last heard on UDP.
    pub(crate) fn last_udp_heard(&self) -> Option<Instant> {
        self.udp.as_ref().and_then(PublisherLeg::last_heard).map(Instant::from_std)
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
