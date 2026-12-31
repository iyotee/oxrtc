//! An answer whose body is read as it comes, under three bounds: a byte cap
//! for the kind of resource, a stall timeout between two chunks, and one
//! deadline for the whole request. Go's `http.Client.Timeout` (MediaMTX
//! 10 s, go2rtc 5 s) is a single bound on the whole request, which cuts a
//! segment that is merely slow to download; here a segment that keeps
//! arriving is never cut before its own deadline.

use std::sync::Arc;
use std::time::Duration;

use bytes::{BufMut, Bytes, BytesMut};
use http::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, LAST_MODIFIED};
use http_body_util::BodyExt;
use hyper::body::{Body as _, Incoming};
use oxrtc_core::SourceError;
use tokio::time::Instant;

use crate::fetch::{Conn, unreachable};
use crate::pool::{Permits, Pool};
use crate::ranges::{ByteRange, ContentRange, Slicer, parse_content_range};

/// What a request fetches, which decides the largest body it may bring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A playlist (master or media).
    Playlist,
    /// An encryption key.
    Key,
    /// An initialisation section (`EXT-X-MAP`).
    Init,
    /// A media segment or part.
    Segment,
}

impl Kind {
    /// The most bytes a body of this kind may have. go2rtc reads with an
    /// unbounded `io.ReadAll`.
    #[must_use]
    pub const fn max_bytes(self) -> u64 {
        match self {
            Self::Playlist => 8 << 20,
            Self::Key => 4 << 10,
            Self::Init => 4 << 20,
            Self::Segment => 64 << 20,
        }
    }

    /// How long a request of this kind may take when its caller names no
    /// deadline of its own.
    #[must_use]
    pub const fn default_deadline(self) -> Duration {
        Duration::from_secs(match self {
            Self::Playlist => 20,
            Self::Key => 10,
            Self::Init => 30,
            Self::Segment => 60,
        })
    }
}

/// The parts of an answer's head a reader of HLS needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// `ETag`, to send back as `If-None-Match`.
    pub etag: Option<String>,
    /// `Last-Modified`, to send back as `If-Modified-Since`.
    pub last_modified: Option<String>,
    /// `Content-Type`.
    pub content_type: Option<String>,
    /// `Content-Length` as sent (of the part, for a `206`).
    pub content_length: Option<u64>,
    /// `Content-Range` of a `206`.
    pub content_range: Option<ContentRange>,
}

/// Holds a connection and the permits for it while a body is read.
pub(crate) struct Lease {
    pub(crate) conn: Option<Conn>,
    pub(crate) pool: Arc<Pool>,
    pub(crate) _permits: Permits,
}

impl Lease {
    /// The exchange is complete and the connection clean: keep it.
    pub(crate) fn release(mut self) {
        if let Some(conn) = self.conn.take() {
            self.pool.put(conn);
        }
    }
}

/// The body being read.
pub(crate) struct Streaming {
    pub(crate) incoming: Incoming,
    pub(crate) slicer: Slicer,
    /// Bytes read off the wire, and the most that may be.
    pub(crate) raw: u64,
    pub(crate) raw_cap: u64,
    /// Bytes handed out, and the most that may be.
    pub(crate) out: u64,
    pub(crate) cap: u64,
    pub(crate) stall: Duration,
    pub(crate) deadline: Instant,
    pub(crate) lease: Option<Lease>,
}

impl Streaming {
    async fn next(&mut self) -> Result<Option<Bytes>, SourceError> {
        loop {
            if self.slicer.done() {
                // Everything wanted has come. A connection whose body is
                // not at its end cannot be reused: it is closed.
                if self.incoming.is_end_stream() {
                    self.finish();
                }
                return Ok(None);
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(unreachable("the request took longer than its deadline"));
            }
            let wait = left.min(self.stall);
            let frame = match tokio::time::timeout(wait, self.incoming.frame()).await {
                Err(_) if wait == left => return Err(unreachable("the request took longer than its deadline")),
                Err(_) => return Err(unreachable(format!("no data for {} ms", self.stall.as_millis()))),
                Ok(frame) => frame,
            };
            match frame {
                None => {
                    if self.slicer.missing() > 0 {
                        return Err(SourceError::Protocol(format!(
                            "the body ended {} bytes short",
                            self.slicer.missing()
                        )));
                    }
                    self.finish();
                    return Ok(None);
                }
                Some(Err(error)) => return Err(unreachable(error)),
                Some(Ok(frame)) => {
                    let Ok(data) = frame.into_data() else { continue };
                    self.raw += data.len() as u64;
                    let piece = self.slicer.feed(data);
                    // A server that ignored Range sends more than the slice: that
                    // is not an excess once the slice is complete.
                    if self.raw > self.raw_cap && !self.slicer.done() {
                        return Err(SourceError::Protocol(format!(
                            "the body is larger than the {} byte limit",
                            self.cap
                        )));
                    }
                    self.out += piece.len() as u64;
                    if self.out > self.cap {
                        return Err(SourceError::Protocol(format!(
                            "the body is larger than the {} byte limit",
                            self.cap
                        )));
                    }
                    if !piece.is_empty() {
                        return Ok(Some(piece));
                    }
                }
            }
        }
    }

    fn finish(&mut self) {
        if let Some(lease) = self.lease.take() {
            lease.release();
        }
    }
}

/// The answer to a request: its status and head, and its body.
pub struct Reply {
    pub(crate) status: u16,
    pub(crate) head: Head,
    pub(crate) body: Option<Streaming>,
    pub(crate) peer: Option<oxrtc_net::Class>,
    url: Option<url::Url>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply").field("status", &self.status).field("head", &self.head).finish_non_exhaustive()
    }
}

fn text(headers: &http::HeaderMap, name: &http::HeaderName) -> Option<String> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned)
}

impl Reply {
    /// The reply to a `200`, `206` or `304` response: its head, and the body
    /// set up under the caps, cut to the range asked for.
    pub(crate) fn from_response(
        response: http::Response<Incoming>,
        lease: Lease,
        (range, kind): (Option<ByteRange>, Kind),
        (stall, deadline): (Duration, Instant),
    ) -> Result<Self, SourceError> {
        let status = response.status().as_u16();
        let peer = lease.conn.as_ref().and_then(|conn| conn.peer).map(|addr| oxrtc_net::classify(addr.ip()));
        let headers = response.headers();
        let content_range = text(headers, &CONTENT_RANGE).as_deref().and_then(parse_content_range);
        let head = Head {
            etag: text(headers, &ETAG),
            last_modified: text(headers, &LAST_MODIFIED),
            content_type: text(headers, &CONTENT_TYPE),
            content_length: text(headers, &CONTENT_LENGTH).and_then(|v| v.trim().parse().ok()),
            content_range,
        };
        if status == 304 {
            lease.release();
            return Ok(Self { status, head, body: None, peer, url: None });
        }
        let (skip, take) = match (status, range, content_range) {
            (206, None, _) => return Err(SourceError::Protocol("a partial answer to a request for all".into())),
            (206, Some(want), Some(ContentRange::Part { first, last, .. })) if first == want.start => {
                (0, Some(want.len.map_or(last - first + 1, |w| w.min(last - first + 1))))
            }
            (206, Some(_), _) => {
                return Err(SourceError::Protocol("a Content-Range that is not the one asked for".into()));
            }
            // The server ignored Range: the part is cut out of the whole.
            (_, Some(want), _) => (want.start, want.len),
            _ => (0, None),
        };
        let cap = take.map_or(kind.max_bytes(), |t| t.min(kind.max_bytes()));
        if head.content_length.is_some_and(|len| len > skip.saturating_add(cap) && status == 200 && take.is_none()) {
            return Err(SourceError::Protocol(format!(
                "a body of {} bytes, over the {cap} byte limit",
                head.content_length.unwrap_or(0)
            )));
        }
        let streaming = Streaming {
            incoming: response.into_body(),
            slicer: Slicer::new(skip, take),
            raw: 0,
            raw_cap: skip.saturating_add(cap),
            out: 0,
            cap,
            stall,
            deadline,
            lease: Some(lease),
        };
        Ok(Self { status, head, body: Some(streaming), peer, url: None })
    }
    /// The URL that answered, redirects followed: what a playlist's relative
    /// URIs resolve against.
    #[must_use]
    pub fn url(&self) -> Option<&url::Url> {
        self.url.as_ref()
    }

    pub(crate) fn at(mut self, url: url::Url) -> Self {
        self.url = Some(url);
        self
    }

    /// The class of the address this reply came from: what the next URLs this
    /// playlist names may reach (D238), as `Request::reference`. `None` for a
    /// client that does not look at addresses.
    #[must_use]
    pub fn peer_class(&self) -> Option<oxrtc_net::Class> {
        self.peer
    }

    /// The status code: `200`, `206` or `304`, the only ones given as a reply.
    #[must_use]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// `304`: what was asked with `If-None-Match` or `If-Modified-Since` has
    /// not changed, and there is no body.
    #[must_use]
    pub fn is_not_modified(&self) -> bool {
        self.status == 304
    }

    /// The head's parts.
    #[must_use]
    pub fn head(&self) -> &Head {
        &self.head
    }

    /// The next piece of the body; `None` once it has ended. An error ends it.
    pub async fn chunk(&mut self) -> Option<Result<Bytes, SourceError>> {
        let body = self.body.as_mut()?;
        match body.next().await {
            Ok(Some(piece)) => Some(Ok(piece)),
            Ok(None) => {
                self.body = None;
                None
            }
            Err(error) => {
                self.body = None;
                Some(Err(error))
            }
        }
    }

    /// The whole body, within the limits.
    ///
    /// # Errors
    ///
    /// The server stalls, the deadline passes, or the body is over the cap.
    pub async fn bytes(mut self) -> Result<Bytes, SourceError> {
        let mut whole = BytesMut::new();
        while let Some(piece) = self.chunk().await {
            whole.put(piece?);
        }
        Ok(whole.freeze())
    }
}

/// Reads and discards what is left of a response nobody wants, so that its
/// connection can be kept: at most 16 KiB and one second. Past that the
/// connection is closed instead.
pub(crate) async fn drain(mut incoming: Incoming, lease: Lease) {
    let drained = tokio::time::timeout(Duration::from_secs(1), async {
        let mut seen = 0usize;
        while let Some(frame) = incoming.frame().await {
            match frame {
                Ok(frame) => seen += frame.data_ref().map_or(0, Bytes::len),
                Err(_) => return false,
            }
            if seen > 16 * 1024 {
                return false;
            }
        }
        true
    })
    .await;
    if drained.unwrap_or(false) {
        lease.release();
    }
}
