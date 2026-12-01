//! `GET /api/stream.aac` (P7), go2rtc's: a stream's AAC sound as ADTS over a
//! chunked response, for `ffplay`, VLC, a Sonos or a Home Assistant media
//! player: every access unit behind its seven-byte header
//! ([`oxrtc_mpegts::Adts`], the header HLS's MPEG-TS writes too).
//!
//! The sound is the stream's own AAC when one of its sources has it. go2rtc
//! stops there (`500 streams: codecs not matched` for a camera with G.711 or
//! Opus sound); here the stream's derived `ffmpeg:<stream>#audio=aac`
//! (`oxrtc_core::derived`) encodes it, one process for every reader of the
//! stream, started by the first and stopped after a transcode's idle grace
//! when the last leaves, as the Motion JPEG transcode is ([`crate::mjpeg`]).
//!
//! Each reader's subscription is pooled: its queue is bounded by its share of
//! the output memory budget (D45), a reader slower than the stream loses
//! frames and the log says so, and a response holds one of the slots
//! `stream.mp4` and `stream.mjpeg` share (in all and per address). Nothing is
//! sent before the first access unit, so a stream with no sound is an error,
//! not an empty file. A response that writes nothing for the listener's idle
//! time ends.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use bytes::Bytes;
use oxrtc_core::{
    CancellationToken, Codec, ConsumerClass, ConsumerTag, Event, Hub, MediaWant, Refusals, Stream, SubscribeError,
    Subscription, Want,
};
use oxrtc_mpegts::Adts;

use crate::ApiState;
use crate::fmp4::LOSS_REPORT_EVERY;
use crate::routes::{Fail, Query, Reply, text};
use crate::slots::Slot;

/// go2rtc's name for these consumers, which `/api/streams` lists.
pub const CONSUMER_KIND: &str = "adts";

/// The `Content-Type` of `stream.aac`, go2rtc's.
pub const CONTENT_TYPE: &str = "audio/aac";

/// The key a stream's AAC transcode is kept under.
pub const DERIVED_KEY: &str = "aac";

/// The source that encodes the sound of a stream with no AAC of its own.
#[must_use]
pub fn transcode_source(stream: &str) -> String {
    format!("ffmpeg:{stream}#audio=aac")
}

/// A reader's wish: AAC, no picture.
fn sound() -> Want {
    Want { video: MediaWant::Skip, audio: MediaWant::OneOf(vec![Codec::Aac]) }
}

/// go2rtc's words where it has them.
fn subscribe_error(error: &SubscribeError) -> String {
    match error {
        SubscribeError::NoMatchingSource | SubscribeError::NothingWanted => "codecs not matched".to_owned(),
        other => format!("streams: {other}"),
    }
}

/// One reader's access units.
pub(crate) struct Units {
    subscription: Subscription,
    /// The header maker of the AAC track now flowing, and its index.
    adts: Option<(usize, Adts)>,
    stream: String,
    remote: String,
    losses: Refusals,
}

impl Units {
    /// The stream's own AAC, else its transcode.
    pub(crate) async fn start(hub: &Hub, stream: Arc<Stream>, tag: ConsumerTag) -> Result<Self, String> {
        let name = stream.name().to_owned();
        let remote = tag.remote.clone().unwrap_or_else(|| "-".to_owned());
        let subscription = match stream.subscribe(&sound(), tag.clone()).await {
            Ok(subscription) => subscription,
            Err(SubscribeError::NoMatchingSource) => {
                let derived = hub.derived(&stream, DERIVED_KEY, &transcode_source(&name)).map_err(|error| {
                    tracing::debug!(stream = %name, %error, "api: aac: no transcode");
                    "codecs not matched".to_owned()
                })?;
                tracing::debug!(stream = %name, "api: aac: no AAC source, encoded by FFmpeg");
                derived.subscribe(&sound(), tag).await.map_err(|e| subscribe_error(&e))?
            }
            Err(error) => return Err(subscribe_error(&error)),
        };
        Ok(Self { subscription, adts: None, stream: name, remote, losses: Refusals::every(LOSS_REPORT_EVERY) })
    }

    /// The next access unit with its header. Cancel-safe: an event is handled
    /// whole between two awaits.
    pub(crate) async fn next(&mut self) -> Result<Bytes, String> {
        loop {
            match self.subscription.recv().await {
                Ok(Event::Frame { track, frame }) => {
                    let Some((index, adts)) = &self.adts else { continue };
                    if *index != track {
                        continue;
                    }
                    match adts.frame(&frame.data) {
                        Ok(bytes) => return Ok(Bytes::from(bytes)),
                        Err(error) => tracing::debug!(stream = %self.stream, %error, "api: aac: a frame is left out"),
                    }
                }
                Ok(Event::Tracks(tracks)) => {
                    // A track list again: the sound may have a new rate or layout,
                    // which every header says.
                    self.adts = tracks
                        .iter()
                        .enumerate()
                        .find(|(_, t)| t.codec == Codec::Aac)
                        .map(|(i, t)| Adts::of(t).map(|adts| (i, adts)))
                        .transpose()
                        .map_err(|e| format!("the sound cannot be written as ADTS: {e}"))?;
                    if self.adts.is_none() {
                        return Err("codecs not matched".to_owned());
                    }
                }
                Ok(Event::Discontinuity) => {
                    if let Some(losses) = self.losses.refused() {
                        tracing::info!(
                            stream = %self.stream,
                            remote = %self.remote,
                            losses,
                            "api: aac reader fell behind the stream: access units dropped"
                        );
                    }
                }
                Err(end) => return Err(format!("streams: {end}")),
            }
        }
    }
}

/// The consumer tag of a request: its address and `User-Agent`, and the
/// queue class its `queue` names.
fn tag_of(request: &Request) -> Result<ConsumerTag, Fail> {
    let raw = request.uri().query().unwrap_or_default();
    let class =
        ConsumerClass::from_query(raw).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?.unwrap_or_default();
    let mut tag = ConsumerTag::new(CONSUMER_KIND).with_class(class).pooled();
    if let Some(remote) = crate::mp4::remote(request.extensions()) {
        tag = tag.with_remote(remote.to_string());
    }
    if let Some(agent) = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()) {
        tag = tag.with_user_agent(agent);
    }
    Ok(tag)
}

fn failed(name: &str, reason: &str) -> Fail {
    let fail = text(StatusCode::INTERNAL_SERVER_ERROR, reason);
    tracing::warn!(stream = %name, "api: stream.aac failed: {}", fail.message());
    fail
}

/// `GET /api/stream.aac`: answered once the first access unit is there.
pub(crate) async fn stream_aac(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let stream = query.stream(&state)?;
    let tag = tag_of(&request)?;
    let remote = crate::mp4::remote(request.extensions());
    let slot = state
        .mp4
        .try_open_as(remote, "aac response")
        .ok_or_else(|| text(StatusCode::SERVICE_UNAVAILABLE, "too many aac responses"))?;
    let shutdown =
        request.extensions().get::<crate::ws::Shutdown>().map_or_else(CancellationToken::new, |s| s.0.clone());
    let name = stream.name().to_owned();
    let first = async {
        let mut units = Units::start(&state.hub, stream, tag).await?;
        let unit = units.next().await?;
        Ok::<_, String>((units, unit))
    };
    let (units, unit) = tokio::select! {
        () = shutdown.cancelled() => return Err(failed(&name, "the server is stopping")),
        made = first => made.map_err(|reason| failed(&name, &reason))?,
    };
    tracing::debug!(stream = %name, "api: stream.aac started");
    let body =
        Chunks { units, first: Some(unit), silence: state.mp4_limits.silence, shutdown, stream: name, _slot: slot };
    let chunks = futures_util::stream::unfold(body, Chunks::next);
    let mut response = Body::from_stream(chunks).into_response();
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE));
    Ok(response)
}

/// A `stream.aac` body. Dropped (the client gone, the server stopping), it
/// ends the subscription.
struct Chunks {
    units: Units,
    first: Option<Bytes>,
    silence: Duration,
    shutdown: CancellationToken,
    stream: String,
    _slot: Slot,
}

impl Chunks {
    async fn next(mut self) -> Option<(Result<Bytes, Infallible>, Self)> {
        if let Some(first) = self.first.take() {
            return Some((Ok(first), self));
        }
        let unit = tokio::select! {
            () = self.shutdown.cancelled() => return None,
            next = tokio::time::timeout(self.silence, self.units.next()) => match next {
                Ok(Ok(unit)) => unit,
                Ok(Err(reason)) => return self.end(&reason),
                Err(_) => return self.end("nothing to write for too long"),
            },
        };
        Some((Ok(unit), self))
    }

    fn end<T>(self, why: &str) -> Option<T> {
        tracing::debug!(stream = %self.stream, "api: stream.aac ended: {why}");
        None
    }
}
