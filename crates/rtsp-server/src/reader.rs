//! A reading session: `DESCRIBE` subscribes, `SETUP` chooses the tracks,
//! `PLAY` starts sending.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use oxrtc_core::paths::{Action, Resolve, ResolveError};
use oxrtc_core::{
    CancellationToken, ConsumerClass, ConsumerTag, Event, MediaKind, SubEnd, SubscribeError, Subscription, TrackInfo,
    Want,
};
use rtsp_types::StatusCode;
use rtsp_types::headers::{CONTENT_BASE, CONTENT_TYPE, RANGE, RTP_INFO, SESSION, TRANSPORT, USER_AGENT};
use tokio::time::Instant;

use crate::Shared;
use crate::conn::{Reply, Req, request_target};
use crate::egress::Egress;
use crate::outbox::Outbox;
use crate::pace::{pace_wait, pace_within, reads_for_a_transcode};
use crate::packetize::{Packetizer, payload_type};
use crate::publish::PUBLISH_PREFIX;
use crate::sdp::describe_with;
use crate::talk::{self, Talk};
use crate::talk_sdp;
use crate::transport::{self, LowerTransport, Role};
use crate::udp_leg::UdpLeg;
use crate::wire::reply;

/// Longest wait for a stream's tracks on `DESCRIBE`.
pub(crate) const DESCRIBE_WAIT: Duration = Duration::from_secs(29);

/// What a session waited for.
pub(crate) enum Next {
    /// An event of its subscription.
    Media(Result<Event, SubEnd>),
    /// Its back channel ended: why, for the connection's last words.
    Talk(&'static str),
    /// A datagram of a publisher over UDP.
    Datagram(crate::udp::Datagram),
}

/// A reading session.
pub(crate) struct Reader {
    sub: Subscription,
    base: String,
    egress: Egress,
    playing: bool,
    deadline: Option<Instant>,
    /// Whether the tracks travel over UDP (`Some(true)`) or interleaved in the
    /// connection; none until the first `SETUP`.
    over_udp: Option<bool>,
    /// The UDP half, from the first `SETUP` that chose it.
    udp: Option<UdpLeg>,
    /// The back channel, when `DESCRIBE` asked for it and a speaker takes sound.
    talk: Option<Talk>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        if self.egress.dropped() > 0 {
            tracing::debug!(stream = self.sub.stream().name(), dropped = self.egress.dropped(), "rtsp: slow reader");
        }
    }
}

fn status_of(error: &SubscribeError) -> StatusCode {
    match error {
        SubscribeError::NothingWanted => StatusCode::BadRequest,
        SubscribeError::NoMatchingSource | SubscribeError::Closed => StatusCode::NotFound,
        SubscribeError::TooManyConsumers => StatusCode::ServiceUnavailable,
    }
}

/// The answer to a name that gives no stream: `404`, or `503` when the
/// server has made all the streams of `paths:` it may for now.
fn status_of_resolve(error: &ResolveError) -> StatusCode {
    match error {
        ResolveError::TooManyDynamic | ResolveError::RateLimited => StatusCode::ServiceUnavailable,
        ResolveError::Source(_) | ResolveError::Hub(_) => {
            tracing::warn!(%error, "rtsp: a path's stream could not be made");
            StatusCode::NotFound
        }
        _ => StatusCode::NotFound,
    }
}

/// The track a `SETUP` URL names: the number after the last `trackID=`.
fn track_of(uri: &str) -> Option<usize> {
    let (_, rest) = uri.rsplit_once("trackID=")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).take(3).collect();
    digits.parse().ok()
}

impl Reader {
    /// Subscribes to the stream the URL names and describes its tracks.
    pub(crate) async fn describe(shared: &Shared, peer: SocketAddr, request: &Req) -> Result<(Self, Reply), Reply> {
        let fail = |status| reply(request, status).build(Vec::new());
        let asked = Instant::now();
        let asked_for = request_target(request).ok_or_else(|| fail(StatusCode::BadRequest))?;
        let (name, query) = (asked_for.path().to_owned(), asked_for.query().to_owned());
        if name.starts_with(PUBLISH_PREFIX) {
            return Err(fail(StatusCode::Forbidden));
        }
        // The whole path first (a stream may be called `a/trackID=0`), then the path
        // without the control a SETUP URL appends to a name.
        let at = if shared.hub.get(&name).is_some() {
            name.as_str()
        } else {
            asked_for.without_control().filter(|bare| shared.hub.get(bare).is_some()).unwrap_or(&name)
        };
        // A name with no stream may be one a `paths:` pattern serves: the
        // connection authenticated the client before this request reached here.
        let request_of = Resolve { action: Action::Read, peer: Some(peer.ip()), query: &query };
        let stream = shared.hub.resolve(at, &request_of).map_err(|e| fail(status_of_resolve(&e)))?;
        let want = Want::from_query(&query).map_err(|_| fail(StatusCode::BadRequest))?;
        // A reader writes what it reads (the NVR's segmenter, a sound
        // transcode): the deep queue by default, so a pause of a few seconds
        // costs no frame. One that shows what it reads (a detector, a video
        // transcode: the `ffmpeg:` driver says it for one) says `queue=live`,
        // and is cut to a keyframe rather than left seconds behind.
        let class = ConsumerClass::from_query(&query).map_err(|_| fail(StatusCode::BadRequest))?;
        let asks_to_talk = talk_sdp::requires(request).backchannel || talk_sdp::query_asks(&query);
        let mut tag = ConsumerTag::new("rtsp")
            .with_remote(peer.to_string())
            .with_class(class.unwrap_or(ConsumerClass::Recorder))
            .evictable();
        if let Some(agent) = request.header(&USER_AGENT) {
            tag = tag.with_user_agent(agent.as_str());
        }
        // A transcode of this server reads the stream's other sources, never
        // the stream's own transcodes of itself (Home Assistant's
        // `ffmpeg:<camera>#audio=opus` beside the camera: D48).
        if reads_for_a_transcode(&query) {
            tag = tag.feeding_a_transcode();
        }
        let talk_tag = tag.clone();
        let wait = async {
            let mut sub = stream.subscribe(&want, tag).await.map_err(|e| status_of(&e))?;
            loop {
                match sub.recv().await {
                    Ok(Event::Tracks(tracks)) => return Ok((sub, tracks)),
                    Ok(_) => {}
                    Err(SubEnd::Closed) => return Err(StatusCode::NotFound),
                    Err(SubEnd::NoTracks) => return Err(StatusCode::ServiceUnavailable),
                }
            }
        };
        let (mut sub, tracks) = match tokio::time::timeout(DESCRIBE_WAIT, wait).await {
            Ok(Ok(found)) => found,
            Ok(Err(status)) => return Err(fail(status)),
            Err(_) => return Err(fail(StatusCode::ServiceUnavailable)),
        };
        if tracks.is_empty() {
            return Err(fail(StatusCode::UnsupportedMediaType));
        }
        let uri = request.request_uri().map(|u| u.as_str().to_owned()).unwrap_or_default();
        let base = if uri.ends_with('/') { uri } else { format!("{uri}/") };
        // One of this server's transcodes encodes at the rate this answer
        // says: it is held until the pace of the pictures is known, for as
        // long as its FFmpeg can still wait (`pace`).
        let wait = if reads_for_a_transcode(&query) && tracks.iter().any(|t| t.kind == MediaKind::Video) {
            pace_wait(&query, asked.elapsed(), shared.config.transcode_timeout)
        } else {
            Duration::ZERO
        };
        let interval = pace_within(&mut sub, wait, &tracks).await;
        // The back channel: the speaker formats of the stream, as extra lines of the description.
        let lines = if asks_to_talk && talk::enabled(shared) {
            talk::offered(sub.stream(), &shared.hub).await
        } else {
            Vec::new()
        };
        let sdp = describe_with(
            &tracks,
            interval,
            sub.picture_rate_interval(),
            sub.picture_grid(),
            talk_sdp::medias(&lines, tracks.len()),
        );
        let talk = (!lines.is_empty()).then(|| Talk::new(sub.stream().clone(), talk_tag, lines, tracks.len()));
        let response = reply(request, StatusCode::Ok)
            .header(CONTENT_TYPE, "application/sdp")
            .header(CONTENT_BASE, base.as_str())
            .build(sdp);
        let deadline = Instant::now().checked_add(shared.config.setup_play_timeout);
        let egress = Egress::new(tracks).with_max_payload(shared.config.max_payload);
        Ok((Self { sub, base, egress, playing: false, deadline, over_udp: None, udp: None, talk }, response))
    }

    /// When the session is dropped for not reaching `PLAY`.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Cancelled when the stream lets this reader go for a newcomer (it is full, and this reader's address holds
    /// the most of its places).
    pub(crate) fn eviction(&self) -> oxrtc_core::CancellationToken {
        self.sub.eviction()
    }

    /// When this session's client last reported over UDP, if it did.
    pub(crate) fn last_udp_report(&self) -> Option<Instant> {
        self.udp.as_ref().and_then(UdpLeg::last_report).map(Instant::from_std)
    }

    /// Cancelled when the client says goodbye over RTCP.
    pub(crate) fn udp_goodbye(&self) -> Option<CancellationToken> {
        self.udp.as_ref().map(UdpLeg::goodbye)
    }

    /// What happens next to a session: a frame of the stream (only while it
    /// plays and `room` is left in the write queue), or the end of its back
    /// channel's line.
    pub(crate) async fn next(&mut self, room: bool) -> Next {
        let playing = self.playing && room;
        let Self { sub, talk, .. } = self;
        tokio::select! {
            event = sub.recv(), if playing => Next::Media(event),
            reason = async {
                match talk {
                    Some(talk) => talk.ended().await,
                    None => std::future::pending().await,
                }
            } => Next::Talk(reason),
        }
    }

    /// One interleaved packet from the client: its back channel's, if it set one up.
    pub(crate) fn on_data(&mut self, channel: u8, packet: &[u8]) {
        if let Some(talk) = &mut self.talk {
            talk.on_data(channel, packet, std::time::Instant::now());
        }
    }

    pub(crate) fn setup(&mut self, request: &Req, session: &str, shared: &Shared, ip: IpAddr) -> Reply {
        let fail = |status| reply(request, status).build(Vec::new());
        let uri = request.request_uri().map(|u| u.as_str().to_owned()).unwrap_or_default();
        if let Some(reply) = self.setup_talk(request, session, &uri, shared) {
            return reply;
        }
        let offers = match transport::offers(request) {
            Ok(Some(offers)) => offers,
            Ok(None) => return fail(StatusCode::UnsupportedTransport),
            Err(bad) => {
                tracing::debug!(why = bad.why(), "rtsp: SETUP refused");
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
            Role::Reader,
        ) else {
            return fail(StatusCode::UnsupportedTransport);
        };
        let over_udp = offer.lower == Some(LowerTransport::Udp);
        // The sender's destinations are taken at PLAY: a track set up over
        // UDP after it would be answered and never sent (gortsplib refuses
        // any SETUP then).
        if over_udp && self.playing {
            return fail(StatusCode::MethodNotValidInThisState);
        }
        // A session's tracks travel the same way (gortsplib refuses a mix).
        if self.over_udp.is_some_and(|first| first != over_udp) {
            return fail(StatusCode::BadRequest);
        }
        let index = match track_of(&uri) {
            Some(index) => index,
            // No control in the URL: the first track not yet set up.
            None => match self.egress.packetizers.iter().position(Option::is_none) {
                Some(index) => index,
                None => return fail(StatusCode::NotFound),
            },
        };
        let Some(track) = self.egress.tracks.get(index) else {
            return fail(StatusCode::NotFound);
        };
        // A track is set up once.
        if self.egress.packetizers.get(index).is_some_and(Option::is_some) {
            return fail(StatusCode::BadRequest);
        }
        // Two tracks on one channel could not be told apart by the client.
        let taken: Vec<(u8, u8)> =
            self.egress.packetizers.iter().flatten().map(|p| (p.channel(), p.rtcp_channel())).collect();
        // Over UDP the channels are only the packetizers' own names for
        // the two sockets: the client's `interleaved` is not asked for.
        let asked = if over_udp { None } else { offer.channels };
        let Some(channels) = transport::assign_channels(asked, &taken) else {
            return fail(StatusCode::BadRequest);
        };
        let mut max_payload = self.egress.max_payload;
        if let (true, Some(mux)) = (over_udp, mux) {
            max_payload = max_payload.min(mux.max_datagram().saturating_sub(crate::packetize::RTP_HEADER));
        }
        let packetizer = Packetizer::new(track, payload_type(index, track), channels.0)
            .with_rtcp_channel(channels.1)
            .with_max_payload(max_payload);
        let header = match (over_udp, mux, offer.client_ports) {
            (true, Some(mux), Some(client_ports)) => {
                let mut leg = self.udp.take().unwrap_or_else(|| UdpLeg::new(mux.clone()));
                // The datagrams go to the address of this connection, whatever
                // a `destination=` says: the offer's address is never read.
                let set = leg.setup(ip, client_ports, &packetizer, channels);
                // A leg with nothing registered is dropped: a session that
                // turns to TCP after a refusal must not send into it.
                self.udp = Some(leg).filter(|leg| !leg.is_empty());
                if let Err(status) = set {
                    return fail(status);
                }
                transport::udp_answer(client_ports, mux.ports(), packetizer.ssrc())
            }
            // UDP without ports to send to is no offer.
            (true, _, _) => return fail(StatusCode::BadRequest),
            (false, _, _) => transport::tcp_answer(channels, Some(packetizer.ssrc()), Role::Reader),
        };
        self.over_udp = Some(over_udp);
        if let Some(slot) = self.egress.packetizers.get_mut(index) {
            *slot = Some(packetizer);
        }
        reply(request, StatusCode::Ok).header(TRANSPORT, header).header(SESSION, session).build(Vec::new())
    }

    pub(crate) fn play(&mut self, request: &Req, session: &str) -> Reply {
        let talks = self.talk.as_ref().is_some_and(Talk::is_set_up);
        if self.egress.packetizers.iter().all(Option::is_none) && !talks {
            return reply(request, StatusCode::MethodNotValidInThisState).build(Vec::new());
        }
        let rtp_info: Vec<String> = self
            .egress
            .packetizers
            .iter()
            .enumerate()
            .filter_map(|(index, p)| {
                p.as_ref().map(|p| format!("url={}{};seq={}", self.base, crate::sdp::control(index), p.initial_seq()))
            })
            .collect();
        self.playing = true;
        if let Some(leg) = &mut self.udp {
            leg.start();
        }
        self.deadline = None;
        if let Some(talk) = &mut self.talk {
            talk.play();
        }
        let response = reply(request, StatusCode::Ok).header(SESSION, session).header(RANGE, "npt=0.000-");
        let response = if rtp_info.is_empty() { response } else { response.header(RTP_INFO, rtp_info.join(",")) };
        response.build(Vec::new())
    }

    /// `SETUP` of a back channel line: the answer, when the URL names one.
    fn setup_talk(&mut self, request: &Req, session: &str, uri: &str, shared: &Shared) -> Option<Reply> {
        let talk = self.talk.as_mut()?;
        let line = talk.line_of(track_of(uri)?)?;
        let taken: Vec<(u8, u8)> =
            self.egress.packetizers.iter().flatten().map(|p| (p.channel(), p.rtcp_channel())).collect();
        Some(talk.setup(request, session, shared, line, &taken))
    }

    /// Handles one subscription event. An error ends the connection.
    pub(crate) fn on_event(&mut self, event: Result<Event, SubEnd>, outbox: &Outbox) -> Result<(), &'static str> {
        match event {
            Ok(Event::Frame { track, frame }) => {
                let out = self.udp.as_ref().and_then(UdpLeg::outbox).unwrap_or(outbox);
                self.egress.send(track, &frame, out);
            }
            Ok(Event::Tracks(tracks)) => {
                // Same media, codecs, clock rates and channels: the
                // description still holds (new parameter sets are inserted in
                // band). Otherwise the reader must describe again: a packetizer
                // keeps the clock rate it was set up with, and the timeline
                // continues a track in its new one.
                let shape =
                    |t: &[TrackInfo]| t.iter().map(|t| (t.kind, t.codec, t.clock_rate, t.channels)).collect::<Vec<_>>();
                if shape(&tracks) != shape(&self.egress.tracks) {
                    return Err("stream tracks changed");
                }
                self.egress.tracks = tracks;
            }
            Ok(Event::Discontinuity) => {}
            Err(SubEnd::Closed) => return Err("stream closed"),
            Err(SubEnd::NoTracks) => return Err("no tracks"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_numbers_from_setup_urls() {
        assert_eq!(track_of("rtsp://h/cam?video/trackID=0"), Some(0));
        assert_eq!(track_of("rtsp://h/cam/trackID=12"), Some(12));
        assert_eq!(track_of("rtsp://h/trackID=1/x"), Some(1));
        assert_eq!(track_of("rtsp://h/cam"), None);
        assert_eq!(track_of("rtsp://h/cam/trackID=99999999999"), Some(999));
    }
}
