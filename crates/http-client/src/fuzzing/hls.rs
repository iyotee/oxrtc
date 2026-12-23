//! The harness of the `hls_http_head` fuzz target: what a hostile origin can
//! put in an answer to the HLS client. Three readers see the bytes: the
//! `Content-Range` parser, the cookie jar (the bytes as `Set-Cookie` lines),
//! and the whole client read path (response head, chunked framing, `Range`
//! slicing, byte caps) over an in-memory connection that writes the bytes
//! cut into pieces and closes.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::Empty;
use oxrtc_core::SourceError;
use tokio::io::AsyncWriteExt;
use tokio::time::Instant;

use crate::cookies::{Jar, MAX_COOKIE_BYTES, MAX_COOKIES, Site};
use crate::fetch::{Fetcher, Origin};
use crate::pool::{Budget, Pool};
use crate::ranges::{ByteRange, ContentRange, parse_content_range};
use crate::reply::{Kind, Lease, Reply};

const KINDS: [Kind; 4] = [Kind::Playlist, Kind::Key, Kind::Init, Kind::Segment];

/// `wire` as an origin's answer to a request for `range` of a `kind`,
/// written in pieces of `step` bytes: the body, or the error.
async fn exchange(wire: Vec<u8>, step: usize, range: Option<ByteRange>, kind: Kind) -> Result<Vec<u8>, SourceError> {
    let (client_io, mut server_io) = tokio::io::duplex(8192);
    tokio::spawn(async move {
        for piece in wire.chunks(step.max(1)) {
            if server_io.write_all(piece).await.is_err() {
                return;
            }
            tokio::task::yield_now().await;
        }
        let _ = server_io.shutdown().await;
    });
    let origin = Origin { tls: false, host: "fuzz".into(), port: 80 };
    let mut conn = Fetcher::handshake(origin.clone(), client_io).await?;
    let pool = Arc::new(Pool::new(Budget::new(1)));
    let permits = pool.acquire(&origin).await.map_err(|e| SourceError::Protocol(e.into()))?;
    let request = http::Request::get("/x")
        .header("host", "fuzz")
        .body(Empty::<bytes::Bytes>::new())
        .map_err(|e| SourceError::Protocol(e.to_string()))?;
    conn.sender.ready().await.map_err(|e| SourceError::Protocol(e.to_string()))?;
    let response = conn.sender.send_request(request).await.map_err(|e| SourceError::Protocol(e.to_string()))?;
    let lease = Lease { conn: Some(conn), pool, _permits: permits };
    let deadline = Instant::now() + Duration::from_secs(2);
    let reply = Reply::from_response(response, lease, (range, kind), (Duration::from_secs(1), deadline))?;
    reply.bytes().await.map(|b| b.to_vec())
}

fn run(wire: &[u8], step: usize, range: Option<ByteRange>, kind: Kind) -> Result<Result<Vec<u8>, SourceError>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().map_err(|e| e.to_string())?;
    Ok(runtime.block_on(exchange(wire.to_vec(), step, range, kind)))
}

/// The `Content-Range` parser keeps its promises on any text.
fn content_range(text: &str) -> Result<(), String> {
    match parse_content_range(text) {
        Some(ContentRange::Part { first, last, total }) => {
            if first > last || total.is_some_and(|t| last >= t) {
                return Err(format!("{text:?} gave a part {first}-{last}/{total:?}"));
            }
        }
        Some(ContentRange::Unsatisfied { .. }) | None => {}
    }
    Ok(())
}

/// The jar holds at most [`MAX_COOKIES`] cookies and sends back only what
/// fits, whatever the lines say.
fn cookies(text: &str) -> Result<(), String> {
    let mut jar = Jar::default();
    let now = 1_800_000_000;
    for (i, line) in text.lines().enumerate() {
        let tls = i % 2 == 0;
        let site = Site { host: if i % 3 == 0 { "a.example" } else { "b.example" }, port: 80, tls, path: "/x/y" };
        jar.store(&site, line, now);
        if jar.len() > MAX_COOKIES {
            return Err(format!("{} cookies kept", jar.len()));
        }
        if let Some(header) = jar.header(&site, now) {
            if header.len() > MAX_COOKIES * (MAX_COOKIE_BYTES + 2) {
                return Err(format!("a Cookie header of {} bytes", header.len()));
            }
            if !tls && header.contains("Secure") && jar.len() == 0 {
                return Err("inconsistent jar".into());
            }
        }
    }
    Ok(())
}

/// The three readers on `data`: the first byte picks the read size, the next
/// two the range and the kind, the rest is what the origin says.
pub fn hls_http_head_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&[step, a, b], rest)) = data.split_first_chunk::<3>() else { return Ok(()) };
    let text = String::from_utf8_lossy(rest);
    for line in text.lines().take(64) {
        content_range(line.trim_start_matches("Content-Range:"))?;
    }
    cookies(&text)?;
    let kind = KINDS.get(usize::from(b) % KINDS.len()).copied().unwrap_or(Kind::Segment);
    let range =
        (a % 3 != 0).then_some(ByteRange { start: u64::from(a), len: (a % 3 == 1).then_some(u64::from(b) + 1) });
    let split = run(rest, usize::from(step) + 1, range, kind)?;
    if let Ok(body) = &split {
        if body.len() as u64 > kind.max_bytes() {
            return Err(format!("a body of {} bytes over the {:?} cap", body.len(), kind));
        }
        if let Some(ByteRange { len: Some(len), .. }) = range
            && body.len() as u64 > len
        {
            return Err(format!("{} bytes for a range of {len}", body.len()));
        }
        // Cut elsewhere, the same body.
        if let Ok(whole) = run(rest, usize::MAX, range, kind)?
            && whole != *body
        {
            return Err("the body depends on how the bytes were cut".into());
        }
    }
    Ok(())
}
