//! `GET /api/stream.mp4` and `GET /api/frame.mp4` (M5 F4), as go2rtc serves
//! them: a stream as one progressive fragmented MP4 over HTTP (chunked), for
//! a `<video src>`, VLC, ffplay, FFmpeg, or a Home Assistant service that
//! records a few seconds; and one keyframe as a short MP4.
//!
//! Both are written by [`crate::fmp4`]'s feed, the one MSE uses: the same
//! init segment, one fragment per frame from a keyframe on (the cached group
//! of pictures' when the source runs), the media moved to start at zero,
//! the subscription's live queue as the reader's (a reader slower than the
//! stream loses frames and resumes at a keyframe, `dropped` in the listing).
//!
//! The query, as go2rtc reads it ([`stream_wish`]): `src`; `mp4` (H.264 or
//! H.265 and AAC), `mp4=flac` (and the PCM family, as FLAC), `mp4=all` or
//! any other value (and Opus); without `mp4`, go2rtc's `video` and `audio`
//! filters, and with neither its default, H.264 or H.265 and AAC;
//! `duration` (seconds: the response ends after that much media, or that
//! long and [`crate::rawout::LATE_GRACE`] after its first fragment); `filename` (`Content-Disposition`); and
//! oxrtc's `queue` (`live` or `recorder`, as an RTSP reader names it).
//!
//! Each response holds a slot of its own bound, in all and per address
//! ([`Mp4Limits`]); one that writes nothing for [`Mp4Limits::silence`] ends,
//! and every one ends when the server stops or the client goes away (the
//! body is dropped, and its subscription with it).

use std::net::SocketAddr;
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{Extensions, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use bytes::{Bytes, BytesMut};
use oxrtc_core::{CancellationToken, Codec, MediaWant, Want};
use oxrtc_mp4::HevcEntry;

use crate::ApiState;
use crate::counted::PeerAddr;
use crate::fmp4::muxer::Out;
use crate::fmp4::{Feed, Step, Wish};
use crate::rawout::{self, Next, Piece, Producer, RawBody};
use crate::routes::{Fail, Query, Reply, text};
use crate::slots::Slots;
use crate::unread::{Ignored, Route, whole};

/// go2rtc's name for these consumers, which `/api/streams` lists.
pub const CONSUMER_KIND: &str = "mp4";

/// Longest `filename` kept, in characters.
pub const MAX_FILENAME_CHARS: usize = 128;

/// The bounds of `stream.mp4` and `frame.mp4`, which share them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mp4Limits {
    /// Responses open at once, every address together: a quarter of the
    /// listener's connections, so that they never take those of plain
    /// requests or of the WebSocket API.
    pub max_responses: usize,
    /// Responses one address keeps open at once (an IPv6 peer by its `/64`).
    pub max_responses_per_ip: usize,
    /// A `stream.mp4` that writes nothing for this long ends (a source gone
    /// silent): the listener's idle rule, for a response.
    pub silence: Duration,
    /// Longest a `frame.mp4` waits for its keyframe, from the request: past
    /// the 28 s a subscription waits for a source still starting (D27).
    pub frame_timeout: Duration,
}

/// Default [`Mp4Limits::max_responses`].
pub const MAX_RESPONSES: usize = crate::MAX_CONNECTIONS / 4;
/// Default [`Mp4Limits::max_responses_per_ip`].
pub const MAX_RESPONSES_PER_IP: usize = 16;

impl Default for Mp4Limits {
    fn default() -> Self {
        Self {
            max_responses: MAX_RESPONSES,
            max_responses_per_ip: MAX_RESPONSES_PER_IP,
            silence: crate::IDLE_TIMEOUT,
            frame_timeout: Duration::from_secs(30),
        }
    }
}

/// The responses open, against those bounds.
pub(crate) fn responses(limits: &Mp4Limits) -> Slots {
    Slots::new("mp4 response", limits.max_responses, limits.max_responses_per_ip)
}

/// Every codec the writer takes, in the order every egress shares.
fn writable() -> Want {
    Want::preferred(crate::outputs::MP4_WRITABLE)
}

/// What a `stream.mp4` query asks for, as go2rtc reads it: `mp4` (its first
/// value) chooses among its three codec sets; without it, `video` and
/// `audio` filter as for any reader, among the codecs the writer takes;
/// with neither, go2rtc's default. The sources are then chosen in the order
/// every egress shares (a camera's own H.265 before an H.264 transcode).
pub fn stream_wish(query: &str) -> Result<Wish, String> {
    let pairs: Vec<(String, String)> = form_urlencoded::parse(query.trim_start_matches('?').as_bytes())
        .take(crate::routes::MAX_QUERY_PAIRS)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let mut sound = vec![Codec::Aac];
    let mp4 = pairs.iter().find(|(k, _)| k == "mp4").map(|(_, v)| v.as_str());
    let want = match mp4 {
        Some(mode) => {
            if !mode.is_empty() {
                sound.extend([Codec::Pcma, Codec::Pcmu, Codec::L16]);
            }
            if !mode.is_empty() && mode != "flac" {
                sound.push(Codec::Opus);
            }
            Want::preferred(&[[Codec::H264, Codec::H265].as_slice(), &sound].concat())
        }
        None => crate::rawout::filtered(query, &writable(), &Want::preferred(&[Codec::H264, Codec::H265, Codec::Aac]))?,
    };
    Ok(Wish { want, hevc: HevcEntry::Hvc1, receivers: None })
}

/// `frame.mp4`'s wish: the picture alone, H.264 or H.265 (go2rtc's).
fn frame_wish() -> Wish {
    Wish {
        want: Want {
            video: MediaWant::OneOf(vec![Codec::H265, Codec::H264]),
            audio: MediaWant::Skip,
            ..Want::default()
        },
        hevc: HevcEntry::Hvc1,
        receivers: None,
    }
}

/// `duration`: whole seconds (`+5` too, as Go's `Atoi` reads it), held to
/// [`u32::MAX`]; 0 is none, as go2rtc reads it, and so is what is not a whole
/// number (`-1`, `1.5`, `abc`: go2rtc's `Atoi` reads 0 or below, measured:
/// the response runs on), set aside with its reason.
pub(crate) fn duration(value: Option<&str>) -> (Option<Duration>, Option<Ignored>) {
    let Some(value) = value.filter(|v| !v.is_empty()) else { return (None, None) };
    let Some(seconds) = whole(value) else {
        return (None, Some(Ignored::new("duration", value, "ignored, no limit (whole seconds)")));
    };
    let held = seconds.min(u64::from(u32::MAX));
    let ignored = (held != seconds).then(|| Ignored::new("duration", value, format!("read as {held} seconds")));
    ((held > 0).then(|| Duration::from_secs(held)), ignored)
}

/// `Content-Disposition: attachment` for `filename`: the name in quotes with
/// what cannot stand there (a quote, a backslash, a slash, a control or
/// non-ASCII character) replaced by `_`, and RFC 6266's `filename*` beside it
/// when the name is not ASCII. At most [`MAX_FILENAME_CHARS`] characters.
pub fn disposition(filename: &str) -> HeaderValue {
    let name: String =
        filename.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\')).take(MAX_FILENAME_CHARS).collect();
    let plain: String =
        name.chars().map(|c| if c == ' ' || (c.is_ascii_graphic() && c != '"') { c } else { '_' }).collect();
    let mut value = format!("attachment; filename=\"{plain}\"");
    if !name.is_ascii() {
        value.push_str("; filename*=UTF-8''");
        for byte in name.bytes() {
            if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
                value.push(char::from(byte));
            } else {
                value.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// The peer the listener accepted the request from.
pub(crate) fn remote(extensions: &Extensions) -> Option<SocketAddr> {
    extensions
        .get::<ConnectInfo<PeerAddr>>()
        .and_then(|c| c.0.addr)
        .or_else(|| extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0))
}

/// Whether the request came over a TLS connection of this server
/// (`api.tls_listen`).
pub(crate) fn is_tls(extensions: &Extensions) -> bool {
    extensions.get::<ConnectInfo<PeerAddr>>().is_some_and(|c| c.0.tls)
}

/// The feed until its first fragment, with the MIME type and the init
/// segment that fragment is written under. Nothing is sent before it, so
/// tracks that come again first replace both: a camera whose parameter sets
/// in band are not its description's has its track list published again at
/// its first keyframe, and a file headed by the description's would be
/// that init segment alone (another init segment ends a file) or, for
/// `frame.mp4`, a picture under parameter sets it does not use.
/// It ends when the server stops: a head can wait a long while for its
/// source (60 s, 30 s), and the stop must neither wait for it nor leave its
/// subscription running.
async fn head(feed: &mut Feed, shutdown: &CancellationToken) -> Result<(String, Bytes, Bytes), String> {
    tokio::select! {
        () = shutdown.cancelled() => Err("the server is stopping".to_owned()),
        made = first_fragment(feed) => made,
    }
}

async fn first_fragment(feed: &mut Feed) -> Result<(String, Bytes, Bytes), String> {
    let (mut mime, mut init) = (None, None);
    loop {
        let out = match feed.next().await {
            Step::Failed(reason) => return Err(reason),
            Step::Send(out) => out,
        };
        for item in out {
            match item {
                Out::Mime(told) => {
                    mime = Some(told);
                    feed.untell();
                }
                Out::Init(segment) => init = Some(segment),
                Out::Binary(fragment) => {
                    if let (Some(mime), Some(init)) = (mime.take(), init.take()) {
                        return Ok((mime, init, fragment));
                    }
                }
            }
        }
    }
}

fn failed(name: &str, what: &str, reason: &str) -> Fail {
    rawout::failed(name, what, StatusCode::INTERNAL_SERVER_ERROR, reason)
}

/// `GET /api/stream.mp4`.
pub(crate) async fn stream_mp4(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let raw = request.uri().query().unwrap_or_default();
    // Safari plays no progressive MP4: go2rtc sends it to HLS (D69).
    if let Some(redirect) = crate::mp4_picture::safari_redirect(request.headers(), raw, &query) {
        return Ok(redirect);
    }
    let asked = rawout::asked(&state, &request, &query, true, CONSUMER_KIND)?;
    let wish = stream_wish(raw).map_err(|e| text(StatusCode::BAD_REQUEST, e))?;
    let (until, ignored) = duration(query.first("duration"));
    // `rotate` and `scale` patch the init segment, as go2rtc does (D69).
    let (retouch, unread) = crate::mp4_picture::Retouch::of(&query);
    let ignored: Vec<Ignored> = ignored.into_iter().chain(unread).collect();
    let slot = rawout::slot(&state, asked.remote, "mp4 response")?;
    let name = asked.stream.name().to_owned();
    state.unread.report(Route::StreamMp4, &name, &ignored);
    let mut feed = Feed::start(asked.stream.clone(), wish, asked.tag.clone(), "mp4");
    let (mime, init, first) =
        head(&mut feed, &asked.shutdown).await.map_err(|reason| failed(&name, "stream.mp4", &reason))?;
    tracing::debug!(stream = %name, %mime, "api: stream.mp4 started");
    let at = feed.latest();
    let mut body = RawBody::new(Fragments { feed }, &state, &asked, "stream.mp4", slot, until);
    body.head(retouch.apply(init));
    // The first fragment is at zero, before any `duration`.
    body.piece(Piece { bytes: first, at });
    Ok(body.response(&mime, asked.filename))
}

/// The fragments of a `stream.mp4`, as the feed gives them. One file has one
/// init segment: tracks that change end it, as a whole file.
struct Fragments {
    feed: Feed,
}

impl Producer for Fragments {
    async fn next(&mut self) -> Next {
        match self.feed.next().await {
            Step::Failed(reason) => Next::End(reason),
            Step::Send(out) => {
                let mut pieces = Vec::with_capacity(out.len());
                for item in out {
                    match item {
                        Out::Binary(bytes) => pieces.push(Piece { bytes, at: self.feed.latest() }),
                        Out::Init(_) | Out::Mime(_) => return Next::End("the stream's tracks changed".to_owned()),
                    }
                }
                Next::Pieces(pieces)
            }
        }
    }
}

/// `GET /api/frame.mp4`: the stream's latest keyframe (at once from the
/// cached group of pictures when the source runs, else its next one) as an
/// init segment and one fragment, with its length.
pub(crate) async fn frame_mp4(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let asked = rawout::asked(&state, &request, &query, false, CONSUMER_KIND)?;
    let _slot = rawout::slot(&state, asked.remote, "mp4 response")?;
    let name = asked.stream.name().to_owned();
    let mut feed = Feed::start(asked.stream, frame_wish(), asked.tag, "mp4");
    let wait = state.mp4_limits.frame_timeout;
    let made = tokio::time::timeout(wait, head(&mut feed, &asked.shutdown)).await;
    drop(feed);
    let (mime, init, fragment) = match made {
        Ok(Ok(made)) => made,
        Ok(Err(reason)) => return Err(failed(&name, "frame.mp4", &reason)),
        Err(_) => return Err(failed(&name, "frame.mp4", &format!("no keyframe within {wait:?}"))),
    };
    let mut file = BytesMut::with_capacity(init.len() + fragment.len());
    file.extend_from_slice(&init);
    file.extend_from_slice(&fragment);
    Ok(rawout::headers(file.freeze().into_response(), &mime, asked.filename))
}

#[cfg(test)]
#[path = "mp4_tests.rs"]
mod tests;
