//! What the raw byte routes of the HTTP API share (`stream.mp4`, `stream.aac`
//! and the ones of the same family to come): the request read to a consumer,
//! the response's slot, and the body that carries bytes out.
//!
//! A raw response is a chunked body the client pulls as fast as it reads: it
//! holds no buffer of its own beyond the piece being written, and the
//! reader's subscription queue is the only one (a reader slower than the
//! stream loses frames there, and `dropped` says so). Each response holds one
//! slot of the bound of `stream.mp4`'s ([`crate::Mp4Limits`]: in all and per
//! address), and ends when
//!
//! - the client goes away or the server stops (the body is dropped, and its
//!   subscription and slot with it);
//! - the response has written nothing for [`crate::Mp4Limits::silence`];
//! - the `duration` its query gave has passed, on the media or, a second
//!   later, on the wall clock ([`LATE_GRACE`]);
//! - its producer says it cannot go on.
//!
//! The query is read as go2rtc reads it: `src`, the `video` and `audio`
//! filters ([`filtered`]), `duration` and `filename` ([`crate::mp4::duration`],
//! [`crate::mp4::disposition`]); and oxrtc's `start` and `queue`.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use oxrtc_core::{CancellationToken, Codec, ConsumerClass, ConsumerTag, MediaWant, Start, Stream, Want};
use tokio::time::Instant;

use crate::ApiState;
use crate::routes::{Fail, Query, text};
use crate::slots::Slot;
use crate::ws::Shutdown;

/// How much later than `duration` on the wall clock a response ends, if its
/// media has not reached `duration` by then: a live picture arrives a
/// little after its time, and the last ones must not be cut for it.
pub const LATE_GRACE: Duration = Duration::from_secs(1);

/// What a raw route reads from its request.
pub(crate) struct Asked {
    pub(crate) stream: Arc<Stream>,
    pub(crate) tag: ConsumerTag,
    pub(crate) remote: Option<SocketAddr>,
    pub(crate) filename: Option<HeaderValue>,
    pub(crate) shutdown: CancellationToken,
}

/// The request of a consumer called `kind` in the stream's listing.
/// `patch`: `src` may be a source, go2rtc's `GetOrPatch` (`stream.mp4`
/// alone, as go2rtc 1.9.15).
pub(crate) fn asked(
    state: &ApiState,
    request: &Request,
    query: &Query,
    patch: bool,
    kind: &'static str,
) -> Result<Asked, Fail> {
    let stream = if patch { query.stream_or_patch(state, request)? } else { query.stream_read(state, request)? };
    let remote = crate::mp4::remote(request.extensions());
    let raw = request.uri().query().unwrap_or_default();
    let class =
        ConsumerClass::from_query(raw).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?.unwrap_or_default();
    // oxrtc's `start`: the cached keyframe (`cache`, the default: a picture
    // at once) or the next one (`next`: go2rtc's start, then the live edge).
    let start = Start::from_query(raw).map_err(|e| text(StatusCode::BAD_REQUEST, e))?.unwrap_or_default();
    let mut tag = ConsumerTag::new(kind).with_class(class).with_start(start).pooled();
    if let Some(remote) = remote {
        tag = tag.with_remote(remote.to_string());
    }
    if let Some(agent) = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()) {
        tag = tag.with_user_agent(agent);
    }
    let filename = query.first("filename").map(crate::mp4::disposition);
    let shutdown = request.extensions().get::<Shutdown>().map_or_else(CancellationToken::new, |s| s.0.clone());
    Ok(Asked { stream, tag, remote, filename, shutdown })
}

/// A slot of the responses' bound for an answer of kind `what` (`mp4
/// response`, `aac response`: what the log and the refusal call it).
pub(crate) fn slot(state: &ApiState, remote: Option<SocketAddr>, what: &str) -> Result<Slot, Fail> {
    state
        .mp4
        .try_open_as(remote, what)
        .ok_or_else(|| text(StatusCode::SERVICE_UNAVAILABLE, format!("too many {what}s")))
}

/// The `video` and `audio` filters of a query, as go2rtc reads them,
/// narrowed to the codecs `can` carries (`video`, `video=h264`,
/// `audio=aac`, `audio=pcma,pcmu`): the wish a response asks for. `default`
/// when the query names neither.
pub(crate) fn filtered(query: &str, can: &Want, default: &Want) -> Result<Want, String> {
    let media: Vec<String> = form_urlencoded::parse(query.trim_start_matches('?').as_bytes())
        .take(crate::routes::MAX_QUERY_PAIRS)
        .filter(|(k, _)| k == "video" || k == "audio")
        .map(|(k, v)| if v.is_empty() { k.into_owned() } else { format!("{k}={v}") })
        .collect();
    if media.is_empty() {
        return Ok(default.clone());
    }
    let asked = Want::from_query(&media.join("&")).map_err(|e| e.to_string())?;
    Ok(Want { video: asked.video.narrow(&can.video), audio: asked.audio.narrow(&can.audio), ..Want::default() })
}

/// The audio of a response that is sound alone, from the codecs it can write.
pub(crate) fn sound_only(codecs: &[Codec]) -> Want {
    Want { video: MediaWant::Skip, audio: MediaWant::OneOf(codecs.to_vec()), ..Want::default() }
}

/// Sets what a response says of its body.
pub(crate) fn headers(mut response: Response, mime: &str, filename: Option<HeaderValue>) -> Response {
    let headers = response.headers_mut();
    if let Ok(mime) = HeaderValue::from_str(mime) {
        headers.insert(header::CONTENT_TYPE, mime);
    }
    if let Some(filename) = filename {
        headers.insert(header::CONTENT_DISPOSITION, filename);
    }
    response
}

/// An error answer, logged as `what` failed.
pub(crate) fn failed(name: &str, what: &str, status: StatusCode, reason: &str) -> Fail {
    let fail = text(status, reason);
    tracing::warn!(stream = %name, "api: {what} failed: {}", fail.message());
    fail
}

/// Bytes a response writes, with where in the media they begin.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(crate) bytes: Bytes,
    /// The media time of the piece from the response's zero, which
    /// `duration` counts.
    pub(crate) at: Duration,
}

/// What a producer gives its body next.
#[derive(Debug)]
pub(crate) enum Next {
    /// To write, in order.
    Pieces(Vec<Piece>),
    /// The response ends, for this reason (logged at debug level).
    End(String),
}

/// What makes a response's bytes: a subscription and the writer of one
/// container or codec.
pub(crate) trait Producer: Send + 'static {
    /// The next pieces. Cancel-safe: it is dropped when the silence rule or
    /// the server's stop wins.
    fn next(&mut self) -> impl Future<Output = Next> + Send;
}

/// A raw response's body. Dropped (the client gone, the server stopping), it
/// ends the subscription and frees the slot.
pub(crate) struct RawBody<P> {
    producer: P,
    queued: VecDeque<Bytes>,
    /// `duration`: the media this response carries at most.
    until: Option<Duration>,
    /// `duration` again on the wall clock, from the first piece, with
    /// [`LATE_GRACE`]: for a stream whose media runs slower than the clock.
    ends_at: Option<Instant>,
    silence: Duration,
    shutdown: CancellationToken,
    /// The route, as the log names it (`stream.mp4`).
    route: &'static str,
    stream: String,
    _slot: Slot,
}

impl<P: Producer> RawBody<P> {
    pub(crate) fn new(
        producer: P,
        state: &ApiState,
        asked: &Asked,
        route: &'static str,
        slot: Slot,
        until: Option<Duration>,
    ) -> Self {
        Self {
            producer,
            queued: VecDeque::new(),
            until,
            ends_at: None,
            silence: state.mp4_limits.silence,
            shutdown: asked.shutdown.clone(),
            route,
            stream: asked.stream.name().to_owned(),
            _slot: slot,
        }
    }

    /// Bytes written before any piece and outside `duration` (an init
    /// segment).
    pub(crate) fn head(&mut self, bytes: Bytes) {
        self.queued.push_back(bytes);
    }

    /// Queues `piece`; `false` when it is at or past `duration`, which the
    /// response then ends before.
    pub(crate) fn piece(&mut self, piece: Piece) -> bool {
        if let Some(until) = self.until {
            if piece.at >= until {
                return false;
            }
            self.ends_at.get_or_insert_with(|| Instant::now() + until + LATE_GRACE);
        }
        self.queued.push_back(piece.bytes);
        true
    }

    /// The response: chunked, pulled as the client reads, under `mime`.
    pub(crate) fn response(self, mime: &str, filename: Option<HeaderValue>) -> Response {
        let chunks = futures_util::stream::unfold(self, Self::next);
        headers(Body::from_stream(chunks).into_response(), mime, filename)
    }

    async fn next(mut self) -> Option<(Result<Bytes, Infallible>, Self)> {
        loop {
            if let Some(bytes) = self.queued.pop_front() {
                return Some((Ok(bytes), self));
            }
            let ends_at = self.ends_at;
            let ended = async move {
                match ends_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let step = tokio::select! {
                () = self.shutdown.cancelled() => return None,
                () = ended => return self.end("its duration passed"),
                step = tokio::time::timeout(self.silence, self.producer.next()) => match step {
                    Ok(step) => step,
                    Err(_) => return self.end("nothing to write for too long"),
                },
            };
            match step {
                Next::End(reason) => return self.end(&reason),
                Next::Pieces(pieces) => {
                    for piece in pieces {
                        if !self.piece(piece) {
                            return self.end("its duration was written");
                        }
                    }
                }
            }
        }
    }

    fn end<T>(self, why: &str) -> Option<T> {
        tracing::debug!(stream = %self.stream, "api: {} ended: {why}", self.route);
        None
    }
}
