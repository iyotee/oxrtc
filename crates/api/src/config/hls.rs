//! `hls:` (oxrtc only, D47): the bounds of HLS and DASH sessions, each left
//! out at the server's default ([`crate::HlsLimits::default`]).
//!
//! go2rtc 1.9.15 has no such section (its session's 5 s `keepalive` is a
//! constant, and it reads a file that carries one unchanged); MediaMTX
//! 1.21.3's nearest keys are `hlsMuxerCloseAfter` (60 s, its idle time) and
//! nothing for sessions or waits, which it does not bound.

use std::time::Duration;

use serde_norway::Value;

use super::ConfigError;
use super::timeouts::ranged;
use super::yaml::{bounded, count};
use crate::HlsLimits;

/// The longest `hls.max_wait_seconds`: a waiting request must be answered
/// before the slow routes' deadline ([`crate::SLOW_TIMEOUT`], 60 s) cuts it.
pub const MAX_HLS_WAIT_SECONDS: usize = 55;

/// The longest `hls.idle_seconds`: an hour, as the other times.
pub const MAX_HLS_IDLE_SECONDS: usize = super::MAX_SECONDS;

/// `hls:`; `None` is the server's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HlsSection {
    /// `hls.max_sessions`: HLS and DASH sessions at once, every client together.
    pub max_sessions: Option<usize>,
    /// `hls.max_sessions_per_ip`: sessions one address holds at once.
    pub max_sessions_per_ip: Option<usize>,
    /// `hls.max_waiting`: requests waiting at once (a blocking reload, a
    /// part or segment not complete yet, a first playlist).
    pub max_waiting: Option<usize>,
    /// `hls.max_waiting_per_ip`: requests waiting at once from one address.
    pub max_waiting_per_ip: Option<usize>,
    /// `hls.max_wait_seconds`: the longest a request waits, whatever the
    /// segments' length (1 to [`MAX_HLS_WAIT_SECONDS`]).
    pub max_wait_seconds: Option<usize>,
    /// `hls.idle_seconds`: a session no request has touched for this long
    /// ends (go2rtc's `keepalive`), or for three of its longest segments if
    /// that is longer (1 to [`MAX_HLS_IDLE_SECONDS`]).
    pub idle_seconds: Option<usize>,
    /// `hls.segment_ms`: how long a segment runs before the next keyframe
    /// closes it (MediaMTX's `hlsSegmentDuration`; [`MIN_HLS_SEGMENT_MS`] to
    /// [`MAX_HLS_SEGMENT_MS`]).
    pub segment_ms: Option<usize>,
    /// `hls.part_ms`: a part's target (MediaMTX's `hlsPartDuration`;
    /// [`MIN_HLS_PART_MS`] to [`MAX_HLS_PART_MS`], and at most the segment).
    pub part_ms: Option<usize>,
    /// `hls.segment_count`: segments a playlist keeps (MediaMTX's
    /// `hlsSegmentCount`; [`MIN_HLS_SEGMENT_COUNT`] to [`MAX_HLS_SEGMENT_COUNT`]).
    pub segment_count: Option<usize>,
}

/// The shortest `hls.segment_ms`.
pub const MIN_HLS_SEGMENT_MS: usize = 200;
/// The longest `hls.segment_ms`: a third of the 30 s past which a segment is
/// closed without a keyframe whatever the key says.
pub const MAX_HLS_SEGMENT_MS: usize = 10_000;
/// The shortest `hls.part_ms`.
pub const MIN_HLS_PART_MS: usize = 20;
/// The longest `hls.part_ms`.
pub const MAX_HLS_PART_MS: usize = 1000;
/// The fewest `hls.segment_count`: MediaMTX's own floor for its non-Low-Latency
/// variants (its Low-Latency one asks for 7); the playlist a player reads must
/// list more than the one it plays.
pub const MIN_HLS_SEGMENT_COUNT: usize = 3;
/// The most `hls.segment_count`: at the longest segment, five minutes.
pub const MAX_HLS_SEGMENT_COUNT: usize = 30;

impl HlsSection {
    /// The bounds the server runs with: each key over its default.
    pub fn limits(&self) -> HlsLimits {
        let defaults = HlsLimits::default();
        let seconds = |s: usize| Duration::from_secs(u64::try_from(s).unwrap_or(u64::MAX));
        let millis = |ms: usize| Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX));
        HlsLimits {
            max_sessions: self.max_sessions.unwrap_or(defaults.max_sessions),
            max_sessions_per_ip: self.max_sessions_per_ip.unwrap_or(defaults.max_sessions_per_ip),
            max_waiting: self.max_waiting.unwrap_or(defaults.max_waiting),
            max_waiting_per_ip: self.max_waiting_per_ip.unwrap_or(defaults.max_waiting_per_ip),
            max_wait: self.max_wait_seconds.map_or(defaults.max_wait, seconds),
            idle: self.idle_seconds.map_or(defaults.idle, seconds),
            segment: self.segment_ms.map_or(defaults.segment, millis),
            part: self.part_ms.map_or(defaults.part, millis),
            segments: self.segment_count.unwrap_or(defaults.segments),
        }
    }
}

/// Every key of `hls:`, in the order the documents list them.
pub const HLS_KEYS: [&str; 9] = [
    "max_sessions",
    "max_sessions_per_ip",
    "max_waiting",
    "max_waiting_per_ip",
    "max_wait_seconds",
    "idle_seconds",
    "segment_ms",
    "part_ms",
    "segment_count",
];

/// Reads `hls.<key>` into `hls`; whether it is one of its keys.
pub(super) fn key(hls: &mut HlsSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "max_sessions" => hls.max_sessions = count(value, path)?,
        "max_sessions_per_ip" => hls.max_sessions_per_ip = count(value, path)?,
        "max_waiting" => hls.max_waiting = count(value, path)?,
        "max_waiting_per_ip" => hls.max_waiting_per_ip = count(value, path)?,
        "max_wait_seconds" => hls.max_wait_seconds = bounded(value, path, MAX_HLS_WAIT_SECONDS)?,
        "idle_seconds" => hls.idle_seconds = bounded(value, path, MAX_HLS_IDLE_SECONDS)?,
        "segment_ms" => hls.segment_ms = ranged(value, path, MIN_HLS_SEGMENT_MS, MAX_HLS_SEGMENT_MS)?,
        "part_ms" => hls.part_ms = ranged(value, path, MIN_HLS_PART_MS, MAX_HLS_PART_MS)?,
        "segment_count" => hls.segment_count = ranged(value, path, MIN_HLS_SEGMENT_COUNT, MAX_HLS_SEGMENT_COUNT)?,
        _ => return Ok(false),
    }
    Ok(true)
}

impl HlsSection {
    /// Whether a part can be no longer than its segment, as the keys stand
    /// over the defaults (a part is cut from a segment).
    pub(super) fn check(&self) -> Result<(), ConfigError> {
        let defaults = HlsLimits::default();
        let part = self.part_ms.unwrap_or_else(|| usize::try_from(defaults.part.as_millis()).unwrap_or(usize::MAX));
        let segment =
            self.segment_ms.unwrap_or_else(|| usize::try_from(defaults.segment.as_millis()).unwrap_or(usize::MAX));
        if part > segment {
            return Err(ConfigError::Invalid(format!(
                "hls.part_ms: {part} is longer than hls.segment_ms ({segment}): a part is a piece of a segment"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_section_is_the_servers_default() {
        assert_eq!(HlsSection::default().limits(), HlsLimits::default());
    }

    #[test]
    fn each_key_reaches_its_bound_alone() {
        let section = HlsSection { max_wait_seconds: Some(12), idle_seconds: Some(60), ..HlsSection::default() };
        let limits = section.limits();
        assert_eq!(limits.max_wait, Duration::from_secs(12));
        assert_eq!(limits.idle, Duration::from_secs(60));
        assert_eq!(limits.max_sessions, HlsLimits::default().max_sessions);
    }

    #[test]
    fn the_longest_wait_is_answered_before_the_slow_routes_deadline() {
        let seconds = u64::try_from(MAX_HLS_WAIT_SECONDS).unwrap_or(u64::MAX);
        assert!(Duration::from_secs(seconds) < crate::SLOW_TIMEOUT);
    }
}
