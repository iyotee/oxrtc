//! A publishing session: `ANNOUNCE` on a registered token or, for an
//! authenticated client, on a stream's name (`recorder_named.rs`), `SETUP`
//! with `mode=record`, `RECORD`, then RTP depacketized into the sink.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{Admission, CancellationToken, Frame, Ingest, ProducerSink, PublishLease};
use rtsp_types::StatusCode;
use rtsp_types::headers::{SESSION, TRANSPORT};
use tokio::time::Instant;

use crate::Shared;
use crate::conn::{Reply, Req, is_loopback, target};
use crate::publish::PUBLISH_PREFIX;
use crate::sdp::{Announced, Announcement, Medium, parse_announce_report};
use crate::transport::{self, LowerTransport, Role};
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

    pub(crate) fn setup(&mut self, request: &Req, session: &str, allowed: &[LowerTransport]) -> Reply {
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
        let Some(offer) = transport::choose(&offers, allowed, Role::Publisher) else {
            return fail(StatusCode::UnsupportedTransport);
        };
        let uri = request.request_uri().map(|u| u.as_str().to_owned()).unwrap_or_default();
        let Some(index) = self.find(&uri) else { return fail(StatusCode::NotFound) };
        // A track is set up once.
        if self.tracks.get(index).is_some_and(|t| t.channels.is_some()) {
            return fail(StatusCode::BadRequest);
        }
        let taken: Vec<(u8, u8)> = self.tracks.iter().filter_map(|t| t.channels).collect();
        let Some(channels) = transport::assign_channels(offer.channels, &taken) else {
            return fail(StatusCode::BadRequest);
        };
        let Some(track) = self.tracks.get_mut(index) else { return fail(StatusCode::NotFound) };
        track.channels = Some(channels);
        // A media that is not carried is set up and heard no further.
        if track.carried.is_some() {
            self.published.push(index);
        }
        let header = transport::tcp_answer(channels, None, Role::Publisher);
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
        self.deadline = None;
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
            return;
        };
        let Some(carried) =
            self.published.get(position).and_then(|&i| self.tracks.get_mut(i)).and_then(|t| t.carried.as_mut())
        else {
            return;
        };
        let Ok(track_id) = u8::try_from(position) else { return };
        self.scratch.clear();
        if let Err(error) = carried.depacketizer.push(packet, &mut self.scratch) {
            if self.errors == 0 {
                tracing::debug!(%error, "rtsp: first depacketization error of a publication");
            }
            self.errors += 1;
        }
        let Some(sink) = &self.sink else { return };
        for frame in self.scratch.drain(..) {
            if sink.publish(Frame::new(track_id, frame.pts, frame.keyframe, frame.data)).is_err() {
                self.errors += 1;
            }
        }
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
