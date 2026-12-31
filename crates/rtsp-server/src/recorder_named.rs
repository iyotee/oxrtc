//! A client that publishes into a stream by its name (F13P2, D182):
//! `ANNOUNCE rtsp://host/<stream>` from any peer the ingest's authorizer lets
//! in, under the policy of `rtsp.publish`.
//!
//! go2rtc's `ANNOUNCE` needs the stream declared and asks the reader's
//! credential; MediaMTX's takes any path its `paths:` allows and asks its
//! users. Here the ingest decides (policy, authorizer, name, bounds), the
//! stream is taken at `RECORD`, when the client's tracks are known and set
//! up, and a client that never records costs the previous publisher nothing.

use std::net::SocketAddr;
use std::time::Duration;

use oxrtc_core::{CancellationToken, ProducerSink, PublishPolicy, PublishRefusal, PublishRequest};
use rtsp_types::StatusCode;
use rtsp_types::headers::CONTENT_TYPE;

use crate::Shared;
use crate::auth::Gate;
use crate::conn::{Reply, Req, target};
use crate::recorder::Recorder;
use crate::recorder_tracks::tracks_of;
use crate::sdp::parse_announce_report;
use crate::wire::reply;

/// The protocol's name in the ingest's policies and in a publisher's identity.
pub(crate) const PROTOCOL: &str = "rtsp";

/// Shortest and longest `?timeout=` an `ANNOUNCE` may ask for, in seconds.
const MIN_TIMEOUT_SECONDS: u64 = 1;
const MAX_TIMEOUT_SECONDS: u64 = 600;

/// Why an `ANNOUNCE` did not make a session.
pub(crate) enum Rejected {
    /// Answer and keep the connection (the client may try again).
    Answer(Reply),
    /// Answer after a pause and close: a wrong credential (D24).
    Refuse(Reply),
}

fn answer(request: &Req, status: StatusCode) -> Rejected {
    Rejected::Answer(reply(request, status).build(Vec::new()))
}

/// What the client is told of a refusal of the ingest's.
pub(crate) fn status_of(refusal: &PublishRefusal) -> StatusCode {
    match refusal {
        PublishRefusal::Disabled | PublishRefusal::Forbidden => StatusCode::Forbidden,
        PublishRefusal::NeedCredentials | PublishRefusal::BadCredentials => StatusCode::Unauthorized,
        PublishRefusal::BadName(_) | PublishRefusal::AlreadyPublishing => StatusCode::BadRequest,
        PublishRefusal::NoSuchStream => StatusCode::NotFound,
        PublishRefusal::TooManyPublishers
        | PublishRefusal::TooManyFromAddress
        | PublishRefusal::TooManyStreams
        | PublishRefusal::TooManySources
        | PublishRefusal::Unavailable => StatusCode::ServiceUnavailable,
    }
}

/// `timeout=N` of an `ANNOUNCE`'s query: how long the publisher may stay
/// silent, held between a second and ten minutes.
fn timeout_of(query: &str) -> Option<Duration> {
    let value = query.split('&').find_map(|pair| pair.strip_prefix("timeout="))?;
    let seconds: u64 = value.parse().ok()?;
    Some(Duration::from_secs(seconds.clamp(MIN_TIMEOUT_SECONDS, MAX_TIMEOUT_SECONDS)))
}

/// Whether the request says its body is an SDP.
fn is_sdp(request: &Req) -> bool {
    request
        .header(&CONTENT_TYPE)
        .and_then(|value| value.as_str().split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/sdp"))
}

impl Recorder {
    /// An `ANNOUNCE` on a stream's name: who it is, whether the policy and the
    /// name allow it, and what it announces. Nothing is taken yet.
    pub(crate) fn announce_named(
        shared: &Shared,
        gate: &mut Gate,
        peer: SocketAddr,
        request: &Req,
    ) -> Result<(Self, Reply), Rejected> {
        let Some(ingest) = &shared.ingest else { return Err(answer(request, StatusCode::Forbidden)) };
        // Closed means closed: nothing is challenged, so nothing is learnt.
        if ingest.policy(PROTOCOL) == PublishPolicy::Off {
            return Err(answer(request, StatusCode::Forbidden));
        }
        let Some((path, query)) = target(request) else { return Err(answer(request, StatusCode::BadRequest)) };
        let credentials = gate.publisher(shared, request)?;
        let admission = ingest
            .check(&PublishRequest { protocol: PROTOCOL, path: &path, peer, credentials: credentials.as_ref() })
            .map_err(|refusal| match refusal {
                PublishRefusal::NeedCredentials => Rejected::Answer(gate.challenge(request, false)),
                PublishRefusal::BadCredentials => Rejected::Refuse(gate.challenge(request, false)),
                other => {
                    tracing::debug!(%peer, %path, %other, "rtsp: publication refused");
                    answer(request, status_of(&other))
                }
            })?;
        if !is_sdp(request) {
            return Err(answer(request, StatusCode::UnsupportedMediaType));
        }
        let limits = shared.hub.limits();
        let report = parse_announce_report(request.body(), limits.max_tracks_per_source).map_err(|error| {
            tracing::debug!(%error, "rtsp: refused announce");
            answer(request, StatusCode::BadRequest)
        })?;
        if !report.repaired.is_empty() {
            tracing::info!(%peer, %path, repaired = ?report.repaired, "rtsp: the announced SDP was put right before it was read");
        }
        let mut skipped: Vec<String> = report.skipped().into_iter().map(str::to_owned).collect();
        let (tracks, unusable) = tracks_of(report, limits.max_frame_bytes);
        skipped.extend(unusable);
        if !tracks.iter().any(|track| track.carried.is_some()) {
            tracing::debug!(%peer, %path, refused = ?skipped, "rtsp: announce with no track this server carries");
            let body = format!("unsupported: {}", skipped.join(", ")).into_bytes();
            return Err(Rejected::Answer(
                reply(request, StatusCode::UnsupportedMediaType).header(CONTENT_TYPE, "text/plain").build(body),
            ));
        }
        if !skipped.is_empty() {
            tracing::info!(%peer, %path, skipped = ?skipped, "rtsp: publication carries part of what it announced");
        }
        let mut recorder = Self::new(tracks, CancellationToken::new(), true, shared.config.setup_play_timeout);
        recorder.admitted = Some((ingest.clone(), admission));
        recorder.idle = timeout_of(&query);
        Ok((recorder, reply(request, StatusCode::Ok).build(Vec::new())))
    }

    /// The sink to publish into: the token's, or the stream the client's
    /// admission takes now (the previous publisher, if any, is replaced).
    pub(crate) fn take_stream(&mut self) -> Result<ProducerSink, StatusCode> {
        if let Some(sink) = &self.sink {
            return Ok(sink.clone());
        }
        let (ingest, admission) = self.admitted.take().ok_or(StatusCode::MethodNotValidInThisState)?;
        let lease = ingest.claim(admission).map_err(|refusal| {
            tracing::debug!(%refusal, "rtsp: publication not taken");
            status_of(&refusal)
        })?;
        // The connection reads its end as a token beside its socket.
        let closed = lease.closed_owned();
        let ended = self.ended.clone();
        tokio::spawn(async move {
            tokio::select! {
                reason = closed => {
                    tracing::debug!(%reason, "rtsp: publication ended");
                    ended.cancel();
                }
                () = ended.cancelled() => {}
            }
        });
        let sink = lease.sink().clone();
        self.lease = Some(lease);
        Ok(sink)
    }
}

#[cfg(test)]
#[path = "recorder_named_tests.rs"]
mod tests;
