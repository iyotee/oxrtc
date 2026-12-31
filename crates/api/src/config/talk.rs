//! `talk:` (oxrtc only, D66): the bounds of two-way audio, each left out at
//! the core's default ([`oxrtc_core::talk::TalkLimits::default`]).
//!
//! go2rtc 1.9.15 has no such section (a playback or a microphone line is
//! unbounded there: one per camera, no duration, no queue bound, and a camera
//! with no speaker is asked again at every request) and reads a file that
//! carries one unchanged; MediaMTX 1.21.3 has no two-way audio at all.

use std::path::PathBuf;
use std::time::Duration;

use oxrtc_core::QueueBudget;
use oxrtc_core::talk::{TalkLimits, TalkTakeover};
use serde_norway::Value;

use super::ConfigError;
use super::yaml::{bounded, string_list};

/// The most lines `talk.max_lines` allows.
pub const MAX_TALK_LINES: usize = 64;
/// The largest `talk.queue_kib`: a line's queue, in KiB.
pub const MAX_TALK_QUEUE_KIB: usize = 4096;
/// The longest `talk.queue_ms`: how long a frame may wait in a line, in ms.
pub const MAX_TALK_QUEUE_MS: usize = 10_000;
/// The longest line, idle time or cache the `*_seconds` keys take: a day.
pub const MAX_TALK_SECONDS: usize = 86_400;
/// The most directories `talk.media_dirs` lists.
pub const MAX_MEDIA_DIRS: usize = 64;
/// The longest `talk.open_timeout_seconds`: a minute.
pub const MAX_TALK_OPEN_SECONDS: usize = 60;

/// The most `talk.max_lead_ms` allows: two seconds.
pub const MAX_TALK_LEAD_MS: usize = 2000;
/// The largest `talk.volume_percent`: four times the sound.
pub const MAX_TALK_VOLUME_PERCENT: usize = 400;
/// The most `talk.max_per_ip` allows.
pub const MAX_TALK_PER_IP: usize = 16;
/// Lines one address's pages may hold open at once with their microphones
/// when `talk.max_per_ip` says nothing (F12B2).
pub const DEFAULT_TALK_PER_IP: usize = 2;

/// `talk:`; `None` is the core's default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TalkSection {
    /// `talk.max_lines`: lines open at once, every speaker together; 0 turns
    /// talk off (0 to [`MAX_TALK_LINES`]).
    pub max_lines: Option<usize>,
    /// `talk.queue_kib`: what one line's queue holds, in KiB.
    pub queue_kib: Option<usize>,
    /// `talk.queue_ms`: how long a frame may wait in a line, in milliseconds.
    pub queue_ms: Option<usize>,
    /// `talk.max_live_seconds`: how long a microphone line lasts at most.
    pub max_live_seconds: Option<usize>,
    /// `talk.max_play_seconds`: how long a playback lasts at most.
    pub max_play_seconds: Option<usize>,
    /// `talk.idle_seconds`: a line with no frame for this long closes its
    /// speaker's session (the next frame opens it again).
    pub idle_seconds: Option<usize>,
    /// `talk.open_timeout_seconds`: how long a probe or an open may take.
    pub open_timeout_seconds: Option<usize>,
    /// `talk.probe_cache_seconds`: how long what a speaker takes is kept.
    pub probe_cache_seconds: Option<usize>,
    /// `talk.negative_cache_seconds`: how long "no speaker" is kept.
    pub negative_cache_seconds: Option<usize>,
    /// `talk.takeover`: `replace` or `refuse`.
    pub takeover: Option<TalkTakeover>,
    /// `talk.media_dirs` (F12C2): the absolute directories a `file=` or a
    /// bare path may be played from; none by default, so that a local path is
    /// refused naming this key (go2rtc reads any file of the host).
    pub media_dirs: Vec<PathBuf>,
    /// `talk.allow_urls`: whether a request may play an `http`, `https`, `rtsp`
    /// or `rtsps` address (default `true`).
    pub allow_urls: Option<bool>,
    /// `talk.allow_private_urls`: whether such an address may be a private,
    /// loopback or link-local one (default `true`: Home Assistant's text to
    /// speech proxy and a NAS are private; turn it off for an exposed API).
    pub allow_private_urls: Option<bool>,
    /// `talk.go2rtc_input_policy`: read any local path as go2rtc does
    /// (default `false`, unsafe: every credential holder reads the host's files).
    pub go2rtc_input_policy: Option<bool>,
    /// `talk.enabled`: whether the sound adapter is installed. Off, a line
    /// opens only when the input is already in the speaker's own format.
    pub enabled: Option<bool>,
    /// `talk.max_lead_ms`: how far ahead of real time sound is sent to a
    /// speaker, in milliseconds (0 to [`MAX_TALK_LEAD_MS`]).
    pub max_lead_ms: Option<usize>,
    /// `talk.volume_percent`: the gain applied to the sound sent, in percent
    /// (0 to [`MAX_TALK_VOLUME_PERCENT`]).
    pub volume_percent: Option<usize>,
    /// `talk.max_per_ip`: lines one address's pages hold open at once with
    /// their microphones (an IPv6 address counts for its `/64`).
    pub max_per_ip: Option<usize>,
    /// `talk.tts:` (F12C3): how a phrase is spoken.
    pub tts: super::talk_tts::TtsSection,
}

impl TalkSection {
    /// `talk.max_per_ip` over its default ([`DEFAULT_TALK_PER_IP`]).
    pub fn per_ip(&self) -> usize {
        self.max_per_ip.unwrap_or(DEFAULT_TALK_PER_IP)
    }

    /// The bounds the hub runs with: each key over its default.
    pub fn limits(&self) -> TalkLimits {
        let defaults = TalkLimits::default();
        let seconds = |s: usize| Duration::from_secs(u64::try_from(s).unwrap_or(u64::MAX));
        let millis = |s: usize| Duration::from_millis(u64::try_from(s).unwrap_or(u64::MAX));
        TalkLimits {
            max_total: self.max_lines.unwrap_or(defaults.max_total),
            queue: QueueBudget {
                max_bytes: self.queue_kib.map_or(defaults.queue.max_bytes, |k| k.saturating_mul(1024)),
                max_age: self.queue_ms.map_or(defaults.queue.max_age, millis),
            },
            max_duration_live: self.max_live_seconds.map_or(defaults.max_duration_live, seconds),
            max_duration_play: self.max_play_seconds.map_or(defaults.max_duration_play, seconds),
            idle_timeout: self.idle_seconds.map_or(defaults.idle_timeout, seconds),
            open_timeout: self.open_timeout_seconds.map_or(defaults.open_timeout, seconds),
            probe_cache: self.probe_cache_seconds.map_or(defaults.probe_cache, seconds),
            negative_cache: self.negative_cache_seconds.map_or(defaults.negative_cache, seconds),
            takeover: self.takeover.unwrap_or(defaults.takeover),
        }
    }
}

/// Every key of `talk:`, in the order the documents list them.
pub const TALK_KEYS: [&str; 19] = [
    "max_lines",
    "queue_kib",
    "queue_ms",
    "max_live_seconds",
    "max_play_seconds",
    "idle_seconds",
    "open_timeout_seconds",
    "probe_cache_seconds",
    "negative_cache_seconds",
    "takeover",
    "media_dirs",
    "allow_urls",
    "allow_private_urls",
    "go2rtc_input_policy",
    "enabled",
    "max_lead_ms",
    "volume_percent",
    "max_per_ip",
    "tts",
];

/// `talk.max_lines`: 0 to [`MAX_TALK_LINES`], or `None` for an empty value.
fn lines(value: &Value, path: &str) -> Result<Option<usize>, ConfigError> {
    let expected = || ConfigError::Invalid(format!("{path}: expected a whole number from 0 to {MAX_TALK_LINES}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n <= MAX_TALK_LINES => Ok(Some(n)),
            _ => Err(expected()),
        },
        _ => Err(expected()),
    }
}

/// A whole number from 0 to `max`, or `None` for an empty value.
fn upto(value: &Value, path: &str, max: usize) -> Result<Option<usize>, ConfigError> {
    let expected = || ConfigError::Invalid(format!("{path}: expected a whole number from 0 to {max}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n <= max => Ok(Some(n)),
            _ => Err(expected()),
        },
        _ => Err(expected()),
    }
}

/// A boolean (`talk.enabled`, `talk.allow_urls`...), or `None` for an empty value.
fn flag(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(ConfigError::Invalid(format!("{path}: expected true or false"))),
    }
}

/// `talk.takeover`: `replace` or `refuse`, or `None` for an empty value.
fn takeover(value: &Value, path: &str) -> Result<Option<TalkTakeover>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(name) => match TalkTakeover::parse(name) {
            Some(policy) => Ok(Some(policy)),
            None => Err(ConfigError::Invalid(format!("{path}: expected replace or refuse"))),
        },
        _ => Err(ConfigError::Invalid(format!("{path}: expected replace or refuse"))),
    }
}

/// `talk.media_dirs`: a list of rooted paths (a drive-less `/media` is one on Windows).
fn directories(value: &Value, path: &str) -> Result<Vec<PathBuf>, ConfigError> {
    let list = string_list(value, path)?;
    if list.len() > MAX_MEDIA_DIRS {
        return Err(ConfigError::Invalid(format!("{path}: at most {MAX_MEDIA_DIRS} directories")));
    }
    list.into_iter()
        .map(|root| {
            let root = PathBuf::from(root);
            if root.has_root() {
                Ok(root)
            } else {
                Err(ConfigError::Invalid(format!("{path}: expected absolute paths")))
            }
        })
        .collect()
}

/// Reads `talk.<key>` into `talk`; whether it is one of its keys.
pub(super) fn key(talk: &mut TalkSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "max_lines" => talk.max_lines = lines(value, path)?,
        "queue_kib" => talk.queue_kib = bounded(value, path, MAX_TALK_QUEUE_KIB)?,
        "queue_ms" => talk.queue_ms = bounded(value, path, MAX_TALK_QUEUE_MS)?,
        "max_live_seconds" => talk.max_live_seconds = bounded(value, path, MAX_TALK_SECONDS)?,
        "max_play_seconds" => talk.max_play_seconds = bounded(value, path, MAX_TALK_SECONDS)?,
        "idle_seconds" => talk.idle_seconds = bounded(value, path, MAX_TALK_SECONDS)?,
        "open_timeout_seconds" => talk.open_timeout_seconds = bounded(value, path, MAX_TALK_OPEN_SECONDS)?,
        "probe_cache_seconds" => talk.probe_cache_seconds = bounded(value, path, MAX_TALK_SECONDS)?,
        "negative_cache_seconds" => talk.negative_cache_seconds = bounded(value, path, MAX_TALK_SECONDS)?,
        "takeover" => talk.takeover = takeover(value, path)?,
        "media_dirs" => talk.media_dirs = directories(value, path)?,
        "allow_urls" => talk.allow_urls = flag(value, path)?,
        "allow_private_urls" => talk.allow_private_urls = flag(value, path)?,
        "go2rtc_input_policy" => talk.go2rtc_input_policy = flag(value, path)?,
        "enabled" => talk.enabled = flag(value, path)?,
        "max_lead_ms" => talk.max_lead_ms = upto(value, path, MAX_TALK_LEAD_MS)?,
        "volume_percent" => talk.volume_percent = upto(value, path, MAX_TALK_VOLUME_PERCENT)?,
        "max_per_ip" => talk.max_per_ip = bounded(value, path, MAX_TALK_PER_IP)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(yaml: &str) -> Result<TalkSection, ConfigError> {
        super::super::parse(yaml).map(|(config, _)| config.talk)
    }

    #[test]
    fn an_empty_section_is_the_cores_default() {
        assert_eq!(TalkSection::default().limits(), TalkLimits::default());
        assert_eq!(parsed("talk:\n").unwrap().limits(), TalkLimits::default());
    }

    #[test]
    fn each_key_reaches_its_bound_alone() {
        let section = parsed(
            "talk:\n  max_lines: 3\n  queue_kib: 16\n  queue_ms: 250\n  max_live_seconds: 60\n  max_play_seconds: 120\n  \
             idle_seconds: 5\n  open_timeout_seconds: 4\n  probe_cache_seconds: 30\n  negative_cache_seconds: 90\n  takeover: refuse\n  max_per_ip: 3\n",
        )
        .unwrap();
        let limits = section.limits();
        assert_eq!(limits.max_total, 3);
        assert_eq!(limits.queue.max_bytes, 16 * 1024);
        assert_eq!(limits.queue.max_age, Duration::from_millis(250));
        assert_eq!(limits.max_duration_live, Duration::from_secs(60));
        assert_eq!(limits.max_duration_play, Duration::from_secs(120));
        assert_eq!(limits.idle_timeout, Duration::from_secs(5));
        assert_eq!(limits.open_timeout, Duration::from_secs(4));
        assert_eq!(limits.probe_cache, Duration::from_secs(30));
        assert_eq!(limits.negative_cache, Duration::from_secs(90));
        assert_eq!(limits.takeover, TalkTakeover::Refuse);
        assert_eq!(section.per_ip(), 3);
        assert_eq!(TalkSection::default().per_ip(), DEFAULT_TALK_PER_IP);
    }

    #[test]
    fn zero_lines_turns_talk_off_and_other_keys_start_at_one() {
        assert_eq!(parsed("talk:\n  max_lines: 0\n").unwrap().limits().max_total, 0);
        assert!(parsed("talk:\n  queue_kib: 0\n").is_err());
        assert!(parsed("talk:\n  idle_seconds: 0\n").is_err());
        assert!(parsed("talk:\n  max_per_ip: 0\n").is_err());
    }

    #[test]
    fn a_value_past_its_bound_or_of_the_wrong_shape_is_refused_naming_the_key_only() {
        for yaml in [
            "talk:\n  max_lines: 65\n",
            "talk:\n  max_lines: -1\n",
            "talk:\n  max_lines: many\n",
            "talk:\n  queue_kib: 4097\n",
            "talk:\n  queue_ms: 10001\n",
            "talk:\n  max_live_seconds: 86401\n",
            "talk:\n  open_timeout_seconds: 61\n",
            "talk:\n  max_per_ip: 17\n",
            "talk:\n  max_per_ip: two\n",
            "talk:\n  takeover: both\n",
            "talk:\n  takeover: 3\n",
            "talk:\n  takeover: [replace]\n",
        ] {
            let error = parsed(yaml).unwrap_err().to_string();
            assert!(error.contains("talk."), "{yaml}: {error}");
        }
    }

    #[test]
    fn the_input_policy_keys_are_read_and_a_relative_directory_is_refused() {
        let section = parsed(
            "talk:\n  media_dirs: [/media, /srv/sounds]\n  allow_urls: false\n  allow_private_urls: false\n  go2rtc_input_policy: true\n",
        )
        .unwrap();
        assert_eq!(section.media_dirs, [PathBuf::from("/media"), PathBuf::from("/srv/sounds")]);
        assert_eq!(
            (section.allow_urls, section.allow_private_urls, section.go2rtc_input_policy),
            (Some(false), Some(false), Some(true))
        );
        assert_eq!(parsed("talk:\n  media_dirs: /one\n").unwrap().media_dirs, [PathBuf::from("/one")]);
        assert_eq!(parsed("talk:\n  media_dirs:\n").unwrap().media_dirs, Vec::<PathBuf>::new());
        for yaml in [
            "talk:\n  media_dirs: [sounds]\n",
            "talk:\n  allow_urls: 3\n",
            "talk:\n  go2rtc_input_policy: yes please\n",
        ] {
            assert!(parsed(yaml).unwrap_err().to_string().contains("talk."), "{yaml}");
        }
    }

    #[test]
    fn the_sound_keys_are_read_and_bounded() {
        let section = parsed("talk:\n  enabled: false\n  max_lead_ms: 0\n  volume_percent: 250\n").unwrap();
        assert_eq!((section.enabled, section.max_lead_ms, section.volume_percent), (Some(false), Some(0), Some(250)));
        assert_eq!(parsed("talk:\n  volume_percent: 0\n").unwrap().volume_percent, Some(0), "muted is allowed");
        for yaml in [
            "talk:\n  enabled: yes please\n",
            "talk:\n  enabled: 1\n",
            "talk:\n  max_lead_ms: 2001\n",
            "talk:\n  max_lead_ms: -5\n",
            "talk:\n  volume_percent: 401\n",
            "talk:\n  volume_percent: loud\n",
        ] {
            let error = parsed(yaml).unwrap_err().to_string();
            assert!(error.contains("talk."), "{yaml}: {error}");
        }
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, said) = super::super::parse("talk:\n  gain: 3\n").unwrap();
        assert_eq!(said, vec!["unknown key talk.gain ignored".to_owned()]);
    }

    #[test]
    fn the_keys_list_is_what_the_parser_reads() {
        // `tts:` is a map of its own, read by `talk_tts` (and tested there).
        for name in TALK_KEYS.into_iter().filter(|name| *name != "tts") {
            let mut section = TalkSection::default();
            let value = match name {
                "takeover" => Value::String("refuse".into()),
                "media_dirs" => Value::String("/media".into()),
                "allow_urls" | "allow_private_urls" | "go2rtc_input_policy" => Value::Bool(true),
                "enabled" => Value::Bool(true),
                _ => Value::Number(1.into()),
            };
            assert!(key(&mut section, name, &value, name).unwrap(), "{name}");
        }
        assert!(!key(&mut TalkSection::default(), "nope", &Value::Null, "nope").unwrap());
    }
}
