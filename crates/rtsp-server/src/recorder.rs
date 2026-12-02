//! A publishing session: `ANNOUNCE` on a registered token, `SETUP` with
//! `mode=record`, `RECORD`, then RTP depacketized into the token's sink.

use std::net::SocketAddr;

use oxrtc_core::{CancellationToken, Frame};
use rtsp_types::StatusCode;
use rtsp_types::headers::{SESSION, TRANSPORT};
use tokio::time::Instant;

use crate::Shared;
use crate::conn::{Reply, Req, is_loopback, target};
use crate::publish::{Claim, PUBLISH_PREFIX};
use crate::sdp::{Announced, parse_announce};
use crate::transport::{self, LowerTransport, Role};
use crate::wire::reply;
use oxrtc_depacketize::{Depacketized, TrackDepacketizer};

struct Track {
    announced: Announced,
    depacketizer: TrackDepacketizer,
    /// Interleaved RTP and RTCP channels, once set up.
    channels: Option<(u8, u8)>,
}

/// A publishing session.
pub(crate) struct Recorder {
    claim: Claim,
    tracks: Vec<Track>,
    /// Indexes into `tracks`, in `SETUP` order: the published track list.
    published: Vec<usize>,
    recording: bool,
    deadline: Option<Instant>,
    scratch: Vec<Depacketized>,
    errors: u64,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.errors > 0 {
            tracing::debug!(errors = self.errors, "rtsp: publication had depacketization errors");
        }
    }
}

impl Recorder {
    /// Takes a registered token from a loopback peer and reads its SDP.
    pub(crate) fn announce(shared: &Shared, peer: SocketAddr, request: &Req) -> Result<(Self, Reply), Reply> {
        let fail = |status| reply(request, status).build(Vec::new());
        let (path, _) = target(request).ok_or_else(|| fail(StatusCode::BadRequest))?;
        let Some(token) = path.strip_prefix(PUBLISH_PREFIX) else { return Err(fail(StatusCode::Forbidden)) };
        if !is_loopback(peer.ip()) {
            return Err(fail(StatusCode::Forbidden));
        }
        let limits = shared.hub.limits();
        let announced = parse_announce(request.body(), limits.max_tracks_per_source).map_err(|error| {
            tracing::debug!(%error, "rtsp: refused announce");
            fail(StatusCode::BadRequest)
        })?;
        let tracks: Vec<Track> = announced
            .into_iter()
            .filter_map(|announced| {
                let depacketizer =
                    TrackDepacketizer::new(announced.spec.clone(), announced.info.codec, limits.max_frame_bytes)
                        .ok()?;
                Some(Track { announced, depacketizer, channels: None })
            })
            .collect();
        if tracks.is_empty() {
            return Err(fail(StatusCode::UnsupportedMediaType));
        }
        // Only once the request is known good: claiming ends the previous session.
        let claim = shared.publishers.claim(token).ok_or_else(|| fail(StatusCode::NotFound))?;
        let recorder = Self {
            claim,
            tracks,
            published: Vec::new(),
            recording: false,
            deadline: Instant::now().checked_add(shared.config.setup_play_timeout),
            scratch: Vec::new(),
            errors: 0,
        };
        Ok((recorder, reply(request, StatusCode::Ok).build(Vec::new())))
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Cancelled when the token is deregistered or claimed by a newer session.
    pub(crate) fn session_token(&self) -> CancellationToken {
        self.claim.session.clone()
    }

    fn find(&self, uri: &str) -> Option<usize> {
        let by_control = self.tracks.iter().position(|t| {
            t.announced
                .control
                .as_deref()
                .is_some_and(|c| !c.is_empty() && (uri == c || uri.ends_with(&format!("/{c}"))))
        });
        by_control.or_else(|| self.tracks.iter().position(|t| t.channels.is_none()))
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
        self.published.push(index);
        let header = transport::tcp_answer(channels, None, Role::Publisher);
        reply(request, StatusCode::Ok).header(TRANSPORT, header).header(SESSION, session).build(Vec::new())
    }

    pub(crate) fn record(&mut self, request: &Req, session: &str) -> Reply {
        let fail = |status| reply(request, status).build(Vec::new());
        if self.published.is_empty() {
            return fail(StatusCode::MethodNotValidInThisState);
        }
        let infos = self
            .published
            .iter()
            .filter_map(|&i| self.tracks.get(i))
            .map(|t| t.announced.info.clone().with_params(t.depacketizer.params()))
            .collect();
        if let Err(error) = self.claim.sink.set_tracks(infos) {
            tracing::debug!(%error, "rtsp: publication tracks refused");
            return fail(StatusCode::BadRequest);
        }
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
        let Some(track) = self.published.get(position).and_then(|&i| self.tracks.get_mut(i)) else { return };
        let Ok(track_id) = u8::try_from(position) else { return };
        self.scratch.clear();
        if track.depacketizer.push(packet, &mut self.scratch).is_err() {
            self.errors += 1;
        }
        for frame in self.scratch.drain(..) {
            if self.claim.sink.publish(Frame::new(track_id, frame.pts, frame.keyframe, frame.data)).is_err() {
                self.errors += 1;
            }
        }
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
