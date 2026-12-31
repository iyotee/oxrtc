//! Source descriptions, in go2rtc's notation.
//!
//! `scheme:rest#key=value#flag` - the scheme picks the driver, the fragments
//! after `#` are its options. A spec usually holds credentials
//! (`rtsp://user:pass@camera/...`), so its [`Display`](std::fmt::Display) and
//! [`Debug`] forms are redacted, and the raw text is only reachable through
//! [`SourceSpec::expose`], which a reviewer can grep for.

use std::fmt;
use std::time::Duration;

use crate::error::SpecError;
use crate::secrets::{Within, extra_secret_keys, redact_ambiguous, redact_secret_options, redact_stream_keys};

/// Longest accepted source string.
pub const MAX_SPEC_LEN: usize = 4096;

/// Longest accepted `webrtc:` source: a signed signalling URL (Amazon Kinesis'
/// carries a session token of a kilobyte or more) with the service's TURN
/// servers in `#ice_servers=` does not fit in [`MAX_SPEC_LEN`], and go2rtc takes
/// any length.
pub const MAX_WEBRTC_SPEC_LEN: usize = 16 * 1024;

/// The longest source accepted for `raw`, by its scheme.
pub fn max_spec_len(raw: &str) -> usize {
    let webrtc = raw.trim_start().get(..7).is_some_and(|head| head.eq_ignore_ascii_case("webrtc:"));
    if webrtc { MAX_WEBRTC_SPEC_LEN } else { MAX_SPEC_LEN }
}

/// Longest `#timeout=N` accepted, in seconds.
pub const MAX_TIMEOUT_SECS: u64 = 3600;

/// The seconds of a `#timeout=N` value, when it is a whole number from 1 to
/// [`MAX_TIMEOUT_SECS`]. The one reading of that option: every driver that has
/// it (a camera URL, an `ffmpeg:` transcode) takes it from here.
pub fn timeout_secs(value: &str) -> Option<u64> {
    value.parse::<u64>().ok().filter(|secs| (1..=MAX_TIMEOUT_SECS).contains(secs))
}

/// Query keys whose values are hidden by [`SourceSpec::redacted`].
pub(crate) const SECRET_KEYS: [&str; 9] =
    ["password", "pass", "pwd", "passwd", "token", "secret", "key", "auth", "credential"];

/// A parsed source description.
#[derive(Clone, PartialEq, Eq)]
pub struct SourceSpec {
    raw: String,
    scheme: String,
    base_end: usize,
}

impl SourceSpec {
    /// Parses a source. Leading and trailing whitespace is ignored; control
    /// characters anywhere are refused (they are how a header gets injected).
    pub fn parse(raw: &str) -> Result<Self, SpecError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(SpecError::Empty);
        }
        let longest = max_spec_len(raw);
        if raw.len() > longest {
            return Err(SpecError::TooLong(longest));
        }
        if raw.chars().any(char::is_control) {
            return Err(SpecError::ControlCharacter);
        }
        let (scheme, _) = raw.split_once(':').ok_or(SpecError::BadScheme)?;
        let mut chars = scheme.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if !valid {
            return Err(SpecError::BadScheme);
        }
        let base_end = raw.find('#').unwrap_or(raw.len());
        Ok(Self { scheme: scheme.to_ascii_lowercase(), raw: raw.to_owned(), base_end })
    }

    /// The scheme, lower-cased (`rtsp`, `ffmpeg`, `stream`...).
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Everything after `scheme:` and before the first `#`. For
    /// `ffmpeg:rtsp://cam/x#video=h264` that is `rtsp://cam/x`. May hold
    /// credentials: never log it.
    pub fn target(&self) -> &str {
        let base = self.raw.get(..self.base_end).unwrap_or_default();
        base.split_once(':').map_or("", |(_, rest)| rest)
    }

    /// The source up to the first `#`, scheme included. May hold credentials.
    pub fn base(&self) -> &str {
        self.raw.get(..self.base_end).unwrap_or_default()
    }

    /// The `#` fragments in order, as `(key, value)`; a bare `#flag` has an
    /// empty value.
    pub fn fragments(&self) -> impl Iterator<Item = (&str, &str)> {
        self.raw
            .get(self.base_end..)
            .unwrap_or_default()
            .split('#')
            .filter(|f| !f.is_empty())
            .map(|f| f.split_once('=').unwrap_or((f, "")))
    }

    /// The value of the first fragment named `key`.
    pub fn fragment(&self, key: &str) -> Option<&str> {
        self.fragments().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// Whether the option `#key` is on: bare (`#insecure`) or with any value
    /// but `0` and `false`. The one reading of a yes/no option, as go2rtc's
    /// flags are written: every driver that has one takes it from here.
    pub fn flag(&self, key: &str) -> bool {
        self.fragment(key).is_some_and(|value| !matches!(value, "0" | "false"))
    }

    /// The values of every fragment named `key`.
    pub fn fragment_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.fragments().filter(move |(k, _)| *k == key).map(|(_, v)| v)
    }

    /// How long the source may stay silent: its `#timeout=N` (seconds), else
    /// `default`.
    pub fn timeout(&self, default: Duration) -> Result<Duration, SpecError> {
        let Some(raw) = self.fragment("timeout") else { return Ok(default) };
        timeout_secs(raw)
            .map(Duration::from_secs)
            .ok_or_else(|| SpecError::Invalid(format!("#timeout must be between 1 and {MAX_TIMEOUT_SECS} seconds")))
    }

    /// The raw text, credentials included. Only for handing to a driver.
    pub fn expose(&self) -> &str {
        &self.raw
    }

    /// The text with user information, secret query values and options, and
    /// the stream key of an RTMP address ([`crate::secrets`]) replaced by
    /// `***`, and so is every value the process knows to be a secret
    /// ([`crate::secret_values`]).
    pub fn redacted(&self) -> String {
        crate::secret_values::scrub_values(&redact_within(&self.raw, Within::Spec)).into_owned()
    }
}

impl fmt::Display for SourceSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.redacted())
    }
}

impl fmt::Debug for SourceSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SourceSpec").field(&self.redacted()).finish()
    }
}

/// Redacts every `scheme://userinfo@`, every secret query value and option,
/// and every RTMP stream key ([`crate::secrets`]) in `raw`, a message or any
/// other text.
///
/// Over-redaction is accepted: the user information is everything between
/// `://` and the last `@` before the next `://`, so a password holding a `/`,
/// a `?` or a raw `#` is still hidden (a `@` in a fragment hides a bit more).
/// A `://` met before any `/` or `@` is still inside the user information
/// (`rtsp://admin:ab://cd@cam`), so the segment runs on to the next one.
pub fn redact(raw: &str) -> String {
    let hidden = redact_within(raw, Within::Text);
    // The values the process knows to be secrets (`crate::secret_values`) go
    // last, so that what the passes above hid is not looked for again.
    crate::secret_values::scrub_values(&hidden).into_owned()
}

fn redact_within(raw: &str, within: Within) -> String {
    let raw = redact_header_values(raw);
    let raw = redact_ambiguous(&raw, within);
    let raw = raw.as_str();
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let segment_end = userinfo_segment_end(tail);
        let segment = tail.get(..segment_end).unwrap_or_default();
        match segment.rfind('@') {
            Some(user_end) => {
                out.push_str("***");
                rest = tail.get(user_end..).unwrap_or_default();
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    let extra = extra_secret_keys(&out);
    let out = redact_secret_options(&redact_query_values(&out, extra), within, extra);
    redact_stream_keys(&out, within)
}

/// Hides the value of every `#header=Name: value` option (a credential, as a
/// password is): `#header=Authorization: ***`; an option with no colon is
/// hidden whole. Done before the rest, so that a value that looks like a URL
/// with user information or a secret query is hidden by this and by nothing
/// else.
fn redact_header_values(raw: &str) -> String {
    const OPTION: &str = "#header=";
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    // Whatever the case of the key: a `#Header=` is not sent (options are
    // matched as written) but what was typed in it is a credential still.
    while let Some(at) = find_ignore_ascii_case(rest, OPTION) {
        let (head, tail) = rest.split_at(at + OPTION.len());
        out.push_str(head);
        let end = tail.find('#').unwrap_or(tail.len());
        let (value, after) = tail.split_at_checked(end).unwrap_or((tail, ""));
        match value.split_once(':') {
            Some((name, _)) => {
                out.push_str(name);
                out.push_str(": ***");
            }
            None => out.push_str("***"),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The byte position of the first `needle` in `text`, letters compared
/// without regard to case (`needle` is ASCII, so the position is on a boundary).
fn find_ignore_ascii_case(text: &str, needle: &str) -> Option<usize> {
    text.as_bytes().windows(needle.len()).position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Where the user-information search of one URL stops: the next `://`, unless
/// no `/` and no `@` came before it, in which case that `://` belongs to the
/// password and the search runs on, as long as an `@` is still ahead.
fn userinfo_segment_end(tail: &str) -> usize {
    let mut end = 0;
    loop {
        let from = tail.get(end..).unwrap_or_default();
        let Some(next) = from.find("://") else { return tail.len() };
        let candidate = end + next;
        let before = tail.get(..candidate).unwrap_or_default();
        let after = tail.get(candidate + 3..).unwrap_or_default();
        if before.contains(['/', '@']) || !after.contains('@') {
            return candidate;
        }
        end = candidate + 3;
    }
}

fn redact_query_values(text: &str, extra: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(sep) = rest.find(['?', '&']) {
        let (head, tail) = rest.split_at(sep + 1);
        out.push_str(head);
        let key_end = tail.find(['=', '&', '#', '?']).unwrap_or(tail.len());
        let key = tail.get(..key_end).unwrap_or_default();
        let after_key = tail.get(key_end..).unwrap_or_default();
        out.push_str(key);
        let secret = SECRET_KEYS.iter().chain(extra).any(|s| key.eq_ignore_ascii_case(s));
        match after_key.strip_prefix('=') {
            Some(value_and_more) if secret => {
                let value_end = value_and_more.find(['&', '#']).unwrap_or(value_and_more.len());
                out.push_str("=***");
                rest = value_and_more.get(value_end..).unwrap_or_default();
            }
            _ => rest = after_key,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scheme_target_and_fragments() {
        let s = SourceSpec::parse("ffmpeg:camera_1_src#video=h264#width=1920#raw").unwrap();
        assert_eq!(s.scheme(), "ffmpeg");
        assert_eq!(s.target(), "camera_1_src");
        assert_eq!(s.fragment("video"), Some("h264"));
        assert_eq!(s.fragment("width"), Some("1920"));
        assert_eq!(s.fragment("raw"), Some(""));
        assert_eq!(s.fragment("height"), None);
    }

    #[test]
    fn a_flag_is_on_bare_or_with_any_value_but_0_and_false() {
        let on = |raw: &str| SourceSpec::parse(raw).unwrap().flag("insecure");
        assert!(on("rtsps://cam/x#insecure"));
        assert!(on("rtsps://cam/x#timeout=5#insecure=1"));
        assert!(on("rtsps://cam/x#insecure=yes"));
        assert!(!on("rtsps://cam/x"));
        assert!(!on("rtsps://cam/x#insecure=0"));
        assert!(!on("rtsps://cam/x#insecure=false"));
        assert!(!on("rtsps://cam/x#insecure2"));
    }

    #[test]
    fn keeps_query_in_target() {
        let s = SourceSpec::parse("rtsp://127.0.0.1:8554/camera_1_src?video#timeout=20").unwrap();
        assert_eq!(s.scheme(), "rtsp");
        assert_eq!(s.target(), "//127.0.0.1:8554/camera_1_src?video");
        assert_eq!(s.base(), "rtsp://127.0.0.1:8554/camera_1_src?video");
        assert_eq!(s.fragment("timeout"), Some("20"));
    }

    #[test]
    fn the_timeout_fragment_is_whole_seconds_from_1_to_3600() {
        let default = Duration::from_secs(15);
        let timeout = |raw: &str| SourceSpec::parse(raw).unwrap().timeout(default);
        assert_eq!(timeout("rtsp://cam/x"), Ok(default));
        assert_eq!(timeout("rtsp://cam/x#timeout=20"), Ok(Duration::from_secs(20)));
        assert_eq!(timeout("http://cam/x#raw#timeout=3600"), Ok(Duration::from_secs(3600)));
        for bad in ["", "0", "3601", "abc", "-1", "1.5", " 5"] {
            assert!(matches!(timeout(&format!("rtsp://cam/x#timeout={bad}")), Err(SpecError::Invalid(_))), "{bad:?}");
        }
        assert_eq!(timeout_secs("1"), Some(1));
        assert_eq!(timeout_secs("0"), None);
    }

    #[test]
    fn refuses_bad_input() {
        assert_eq!(SourceSpec::parse("  "), Err(SpecError::Empty));
        assert_eq!(SourceSpec::parse("no scheme"), Err(SpecError::BadScheme));
        assert_eq!(SourceSpec::parse("1rtsp://x"), Err(SpecError::BadScheme));
        assert_eq!(SourceSpec::parse("rtsp://x\r\nHost: evil"), Err(SpecError::ControlCharacter));
        assert_eq!(SourceSpec::parse(&format!("rtsp://{}", "a".repeat(5000))), Err(SpecError::TooLong(MAX_SPEC_LEN)));
    }

    #[test]
    fn a_webrtc_source_holds_a_signed_url_but_stays_bounded() {
        let long = format!("WebRTC:wss://h/?X-Amz-Security-Token={}", "a".repeat(8000));
        assert!(SourceSpec::parse(&long).is_ok());
        let longer = format!("webrtc:wss://h/{}", "a".repeat(MAX_WEBRTC_SPEC_LEN));
        assert_eq!(SourceSpec::parse(&longer), Err(SpecError::TooLong(MAX_WEBRTC_SPEC_LEN)));
        // No other scheme gets the longer bound, whatever it names.
        let other = format!("ffmpeg:webrtc:{}", "a".repeat(MAX_SPEC_LEN));
        assert_eq!(SourceSpec::parse(&other), Err(SpecError::TooLong(MAX_SPEC_LEN)));
    }

    #[test]
    fn redacts_userinfo_even_with_awkward_passwords() {
        for (raw, hidden) in [
            ("rtsp://admin:hunter2@192.168.1.10:554/live", "hunter2"),
            ("rtsp://admin:pa/ss?w@cam/live", "pa/ss?w"),
            ("ffmpeg:rtsp://u:s3cr3t@cam/x#video=h264", "s3cr3t"),
            ("http://cam/snap.jpg?user=admin&password=topsecret&w=1", "topsecret"),
            ("http://cam/x?token=abc123#raw", "abc123"),
            ("rtsp://admin:#abc@cam/x", "abc"),
            ("rtsp://admin:ab://cd@cam/x", "ab"),
            ("rtsp://admin:ab://cd@cam/x", "cd"),
            ("ffmpeg:rtsp://admin://pw@cam/x#video=h264", "pw"),
        ] {
            let s = SourceSpec::parse(raw).unwrap();
            let shown = format!("{s} {s:?}");
            assert!(!shown.contains(hidden), "{shown} leaks {hidden}");
        }
        let s = SourceSpec::parse("rtsp://admin:x@cam:554/live?video").unwrap();
        assert_eq!(s.redacted(), "rtsp://***@cam:554/live?video");
    }

    proptest::proptest! {
        #[test]
        fn redaction_never_shows_the_password(pass in "[A-Za-z0-9/?&=%._~-]{4,24}") {
            let s = SourceSpec::parse(&format!("rtsp://admin:{pass}@10.0.0.2:554/stream1")).unwrap();
            let shown = format!(":{pass}@");
            proptest::prop_assert!(!s.redacted().contains(&shown));
            proptest::prop_assert!(s.redacted().starts_with("rtsp://***@"));
        }

        #[test]
        fn parse_never_panics(raw in ".{0,300}") {
            let _ = SourceSpec::parse(&raw).map(|s| (s.redacted(), s.target().len(), s.fragments().count()));
        }
    }
}
