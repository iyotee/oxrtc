//! The name an RTSP request URI asks for: one function for every RTSP entry
//! point, so that `rtsp://host/live/cam1`, `rtsp://host/a%20b` and
//! `rtsp://host/cam/trackID=0` mean the same thing to a reader, a publisher
//! and the credential check (decision D(A) of the paths programme).
//!
//! go2rtc and MediaMTX both read the path of the URI percent-decoded, with the
//! slashes at its edges dropped, and a SETUP URL carries the control of a
//! track after the name (`/trackID=1`, `/streamid=1`). A stream may itself be
//! called `a/trackID=0` on go2rtc, so the suffix is never stripped here: the
//! caller asks for the whole path first and only then for
//! [`RtspTarget::without_control`].

use super::{NameError, StreamName};

/// What a request URI asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspTarget {
    path: String,
    query: String,
}

/// Why no target was read from a URI. The text never contains the URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TargetError {
    /// A `%` not followed by two hexadecimal digits.
    #[error("the path holds a bad percent escape")]
    BadEscape,
    /// The decoded path is not UTF-8.
    #[error("the path is not UTF-8")]
    NotUtf8,
}

fn hex(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// `text` with its `%XX` escapes decoded. A `+` stays a plus: this is a path.
fn percent_decode(text: &str) -> Result<String, TargetError> {
    if !text.contains('%') {
        return Ok(text.to_owned());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%' {
            let high = bytes.get(at + 1).copied().and_then(hex).ok_or(TargetError::BadEscape)?;
            let low = bytes.get(at + 2).copied().and_then(hex).ok_or(TargetError::BadEscape)?;
            out.push(high << 4 | low);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8(out).map_err(|_| TargetError::NotUtf8)
}

/// The control a SETUP URL appends to a name: `trackID=<digits>` or
/// `streamid=<digits>`, the whole last segment.
fn is_control(segment: &str) -> bool {
    ["trackID=", "streamid="]
        .iter()
        .filter_map(|key| segment.strip_prefix(key))
        .any(|digits| !digits.is_empty() && digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Reads the target of a request URI from its path and its query as the URI
/// holds them (`path` percent-encoded, as `url::Url::path` gives it). The path
/// is decoded and loses the slashes at its edges; the query is kept as written
/// (`Want` and the templates read it). The name is not checked here: `_publish/<token>`
/// is a path a publisher uses and no stream name; [`RtspTarget::stream_name`] checks.
pub fn rtsp_target(path: &str, query: Option<&str>) -> Result<RtspTarget, TargetError> {
    let decoded = percent_decode(path)?;
    Ok(RtspTarget { path: decoded.trim_matches('/').to_owned(), query: query.unwrap_or_default().to_owned() })
}

impl RtspTarget {
    /// The decoded path without the slashes at its edges.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The query as the URI wrote it, without the `?`.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The path as a configured stream's name, or why it is none.
    pub fn stream_name(&self) -> Result<StreamName, NameError> {
        StreamName::parse(&self.path)
    }

    /// The path without a trailing track control, when it ends with one and
    /// something is left (`cam/trackID=1` is `cam`; `trackID=1` alone is not
    /// stripped). The caller asks for [`path`](Self::path) first: a stream may
    /// be named `a/trackID=0`.
    pub fn without_control(&self) -> Option<&str> {
        strip_control(&self.path)
    }
}

/// [`RtspTarget::without_control`] on a decoded path.
pub(super) fn strip_control(path: &str) -> Option<&str> {
    let (head, last) = path.rsplit_once('/')?;
    let head = head.trim_end_matches('/');
    (!head.is_empty() && is_control(last)).then_some(head)
}

/// A web route read in MediaMTX's layout: `/<name>/<action>`, or
/// `/<name>/<action>/<id>` for a session's resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteTail<'a> {
    /// The stream's name: one segment or several, none empty, `.` or `..`.
    pub name: &'a str,
    /// One of the actions asked for.
    pub action: &'a str,
    /// The resource's id, for a session route.
    pub id: Option<&'a str>,
}

/// Whether `name` is segments that may name a stream in a URL.
fn plain_segments(name: &str) -> bool {
    !name.is_empty() && name.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
}

/// The name, action and id of `path`, as MediaMTX reads its web routes
/// (`^/(.+?)/(whip|whep)$`, then `^/(.+?)/(whip|whep)/(.+?)$`): the last
/// segment as one of `actions`, else the one before it as one of
/// `session_actions` with the last as the id. The name takes every segment
/// before, so `/a/b/c/whep` is `a/b/c`. Nothing is decoded: the caller holds
/// the path to the characters a name may have.
pub fn split_route_tail<'a>(path: &'a str, actions: &[&str], session_actions: &[&str]) -> Option<RouteTail<'a>> {
    let (head, last) = path.strip_prefix('/')?.rsplit_once('/')?;
    if actions.contains(&last) && plain_segments(head) {
        return Some(RouteTail { name: head, action: last, id: None });
    }
    let (name, action) = head.rsplit_once('/')?;
    let session = session_actions.contains(&action) && plain_segments(name) && !matches!(last, "" | "." | "..");
    session.then_some(RouteTail { name, action, id: Some(last) })
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
