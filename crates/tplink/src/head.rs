//! An HTTP/1.1 response's head (status line and headers, no body), read by
//! hand from a raw `TcpStream`: hyper is not on this crate's graph, and the
//! wire here is one request-response pair at a time (`session::open`'s two
//! requests), not a connection hyper would manage better than this.

use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::headers::{self, HeaderError, find_subslice};

/// Longest a response head (status line plus headers) may be before this
/// reader gives up: a camera is not trusted to send a bounded one.
const MAX_HEAD_BYTES: usize = 8 * 1024;
/// Longest a status line may be: `HTTP/1.1 200 <reason up to this>`.
const MAX_STATUS_LINE: usize = 256;
/// At most this many headers in a response head (realm, nonce, qop,
/// opaque, encrypt_type and the handful of ordinary ones fit well inside).
const MAX_HEADERS: usize = 32;

/// A response's status and headers, and the bytes already read past the
/// terminating blank line (the start of the body, if the caller reads one
/// right after - a session's first part often arrives in the same packet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResponseHead {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) leftover: Vec<u8>,
}

impl ResponseHead {
    /// The value of a header (case-insensitive), the first match.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        headers::get(&self.headers, name)
    }
}

/// Why a response's head could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum HeadError {
    /// The head is longer than [`MAX_HEAD_BYTES`], or the status line over
    /// [`MAX_STATUS_LINE`].
    #[error("a response head over {0} bytes")]
    TooLarge(usize),
    /// The status line is not `HTTP/1.1 <three digits> <reason>`.
    #[error("not an HTTP status line")]
    Malformed,
    /// The header block itself.
    #[error("{0}")]
    Headers(#[from] HeaderError),
    /// The connection closed before a full head arrived.
    #[error("connection closed before a full response head")]
    Eof,
    /// The read itself failed.
    #[error("{0}")]
    Io(String),
}

/// Reads one response head from `stream`, bytes read past it kept in
/// [`ResponseHead::leftover`].
pub(crate) async fn read_head<R: AsyncRead + Unpin>(stream: &mut R) -> Result<ResponseHead, HeadError> {
    let mut buf = Vec::new();
    loop {
        if let Some(end) = find_subslice(&buf, b"\r\n\r\n") {
            let head = buf.get(..end).unwrap_or(&[]);
            let leftover = buf.get(end + 4..).unwrap_or(&[]).to_vec();
            return parse_head(head, leftover);
        }
        if buf.len() >= MAX_HEAD_BYTES {
            return Err(HeadError::TooLarge(MAX_HEAD_BYTES));
        }
        let mut chunk = [0u8; 1024];
        let read = stream.read(&mut chunk).await.map_err(|error| HeadError::Io(error.to_string()))?;
        if read == 0 {
            return Err(HeadError::Eof);
        }
        buf.extend_from_slice(chunk.get(..read).unwrap_or(&[]));
    }
}

/// `head` is the bytes up to (excluding) the blank-line CRLF.
fn parse_head(head: &[u8], leftover: Vec<u8>) -> Result<ResponseHead, HeadError> {
    let text = String::from_utf8_lossy(head);
    let (status_line, rest) = text.split_once("\r\n").unwrap_or((text.as_ref(), ""));
    if status_line.len() > MAX_STATUS_LINE {
        return Err(HeadError::TooLarge(MAX_STATUS_LINE));
    }
    let status = parse_status(status_line)?;
    let headers = headers::parse(rest.as_bytes(), MAX_HEADERS)?;
    Ok(ResponseHead { status, headers, leftover })
}

/// `HTTP/1.1 200 OK` (or any reason text, or none): the status code alone.
fn parse_status(line: &str) -> Result<u16, HeadError> {
    let mut parts = line.split(' ');
    let version = parts.next().unwrap_or_default();
    let code = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(HeadError::Malformed);
    }
    code.parse::<u16>().map_err(|_| HeadError::Malformed)
}

#[cfg(test)]
#[path = "head_tests.rs"]
mod tests;
