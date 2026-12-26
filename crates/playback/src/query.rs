//! What a request for `list` or `get` asks, read as MediaMTX 1.21.3's
//! playback server reads it, with its words when it cannot.
//!
//! The order of the checks is MediaMTX's, so that a request wrong twice gets
//! the same answer: the name first ([`Params::name`]), then for `list` whether
//! there is such a stream before the times ([`Params::range`]), for `get` the
//! times, the duration and the format ([`Params::get`]) before it.
//!
//! The stream is `path`, MediaMTX's key, or `src`, oxrtc's own. A name that
//! passes is MediaMTX's alphabet; [`recordable`] says whether it can be a
//! stream of oxrtc, and only such a name ever reaches the catalog: no value of
//! a request is ever a path of the file system.

use crate::duration::seconds_or_go;
use crate::go::{self, Pair};
use crate::time::WallTime;

/// Most pairs of a query that are read; more is refused.
pub const MAX_PAIRS: usize = 64;
/// Longest value quoted back in an error, in bytes.
pub const MAX_ECHO: usize = 256;

/// The words of a stream, or a range, with nothing recorded.
pub const NO_SEGMENTS: &str = "no recording segments found";

/// The form of a `get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// Fragmented MP4, as the recording is (the default).
    #[default]
    Fmp4,
    /// An MP4 with its `moov` first.
    Mp4,
}

/// The times of a `list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Range {
    /// Nothing before this.
    pub start: Option<WallTime>,
    /// Nothing from this on.
    pub end: Option<WallTime>,
}

/// The part of a list asked for (oxrtc only: MediaMTX answers it whole).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Page {
    /// Entries left out at the start.
    pub offset: usize,
    /// Most entries answered.
    pub limit: Option<usize>,
}

/// What a `get` asks besides the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    /// Where it begins.
    pub start: WallTime,
    /// How long, in nanoseconds; negative asks for nothing.
    pub duration_ns: i64,
    /// Its form.
    pub format: Format,
    /// `filename` (oxrtc only): the download's name, as it was written.
    pub filename: Option<String>,
}

/// A query's pairs.
#[derive(Debug)]
pub struct Params(Vec<Pair>);

impl Params {
    /// Reads a query, as Go reads it.
    pub fn parse(query: &str) -> Result<Self, String> {
        go::parse_query(query, MAX_PAIRS).map(Self).ok_or_else(|| "too many query parameters".to_owned())
    }

    /// The first value of `key`, empty or not.
    fn first(&self, key: &str) -> Option<&[u8]> {
        self.0.iter().find(|(k, _)| k.as_slice() == key.as_bytes()).map(|(_, v)| v.as_slice())
    }

    fn value(&self, key: &str) -> &[u8] {
        self.first(key).unwrap_or_default()
    }

    /// The stream asked for: `src`, else `path`, held to MediaMTX's rule of a
    /// path's name.
    pub fn name(&self) -> Result<String, String> {
        let name = self.first("src").filter(|v| !v.is_empty()).unwrap_or_else(|| self.value("path"));
        let refused = |why: &str| Err(format!("invalid path name: {why} ({})", echo(name)));
        if name.is_empty() {
            return refused("cannot be empty");
        }
        if name.first() == Some(&b'/') {
            return refused("can't begin with a slash");
        }
        if name.last() == Some(&b'/') {
            return refused("can't end with a slash");
        }
        if !name.iter().all(|b| b.is_ascii_alphanumeric() || b"_-/.".contains(b)) {
            return refused("can contain only alphanumeric characters, underscore, dot, minus, slash");
        }
        if name.split(|b| *b == b'/').any(|part| part == b"." || part == b"..") {
            return refused("can't contain dot path segments");
        }
        Ok(echo(name))
    }

    /// `start` and `end` of a `list`, each left out when empty.
    pub fn range(&self) -> Result<Range, String> {
        let time = |key: &str| match self.value(key) {
            [] => Ok(None),
            value => time(key, value).map(Some),
        };
        Ok(Range { start: time("start")?, end: time("end")? })
    }

    /// `offset` and `limit` of a `list`.
    pub fn page(&self) -> Result<Page, String> {
        let count = |key: &str, least: usize| match self.value(key) {
            [] => Ok(None),
            value => std::str::from_utf8(value)
                .ok()
                .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|text| text.parse::<usize>().ok())
                .filter(|n| *n >= least)
                .map(Some)
                .ok_or_else(|| format!("invalid {key}: a whole number from {least}")),
        };
        Ok(Page { offset: count("offset", 0)?.unwrap_or(0), limit: count("limit", 1)? })
    }

    /// `start`, `duration`, `format` and `filename` of a `get`.
    pub fn get(&self) -> Result<Cut, String> {
        let start = time("start", self.value("start"))?;
        let duration = duration_of(self.value("duration")).map_err(|why| format!("invalid duration: {why}"))?;
        let format = match self.value("format") {
            b"" | b"fmp4" => Format::Fmp4,
            b"mp4" => Format::Mp4,
            other => return Err(format!("invalid format: {}", echo(other))),
        };
        let filename = match self.value("filename") {
            [] => None,
            value => Some(echo(value)),
        };
        Ok(Cut { start, duration_ns: duration, format, filename })
    }
}

/// Whether `name`, one [`Params::name`] took, can be a stream of oxrtc: the
/// hub's own rule (1 to 256 bytes, go2rtc's freedom, a slash inside it as
/// MediaMTX's paths have, no `.` or `..` segment), so that what reaches a
/// catalog is a name the store turns into file names itself, never a path.
pub fn recordable(name: &str) -> bool {
    oxrtc_core::hub::validate_name(name).is_ok() && name != "." && name != ".."
}

/// The words for a stream there is not.
pub fn not_configured(name: &str) -> String {
    format!("path '{name}' is not configured")
}

fn bounded(value: &[u8]) -> &[u8] {
    value.get(..MAX_ECHO).unwrap_or(value)
}

/// A duration's nanoseconds; a value past [`MAX_ECHO`] bytes is none.
fn duration_of(value: &[u8]) -> Result<i64, String> {
    if value.len() > MAX_ECHO {
        return Err(format!("time: invalid duration {}", go::quote(bounded(value))));
    }
    seconds_or_go(value)
}

/// A value as an error quotes it: at most [`MAX_ECHO`] bytes.
fn echo(value: &[u8]) -> String {
    String::from_utf8_lossy(bounded(value)).into_owned()
}

fn time(key: &str, value: &[u8]) -> Result<WallTime, String> {
    // A value past `MAX_ECHO` bytes is no time: what is read of it is
    // refused with the same words, bounded.
    let read = if value.len() > MAX_ECHO {
        let mut cut = bounded(value).to_vec();
        cut.push(b'x');
        WallTime::parse(&cut)
    } else {
        WallTime::parse(value)
    };
    read.map_err(|why| format!("invalid {key}: {why}"))
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
