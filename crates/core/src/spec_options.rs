//! The options of a source spec that more than one driver reads, in go2rtc's
//! notation (`#media=video`, `#header=Name: value`, `#fingerprint=sha256:...`),
//! each read once, here, from [`SourceSpec`]'s fragments: a driver takes its
//! option from this module and never parses the text itself, and a spec the
//! API accepts is held to the same bounds as one in the file.
//!
//! Nothing here is trusted: a source spec arrives through the API. Every
//! reading is bounded and refuses what it cannot read with a reason that
//! never quotes the value (a header's value is a credential).

use std::fmt;

use crate::error::SpecError;
use crate::media::MediaKind;
use crate::spec::SourceSpec;

/// Most `#header=` options one source may carry.
pub const MAX_HEADERS: usize = 8;
/// Longest header name, in bytes.
pub const MAX_HEADER_NAME_BYTES: usize = 64;
/// Longest header value, in bytes.
pub const MAX_HEADER_VALUE_BYTES: usize = 1024;

/// Header names a source may not set: the ones that frame the request, which
/// the client writes itself, and the ones that change what the connection is.
const RESERVED_HEADERS: [&str; 10] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "proxy-connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "expect",
];

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

/// Which media of a camera a source takes (`#media=`, go2rtc's option for
/// RTSP): `video`, `audio`, or `video,audio` (the default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaFilter {
    /// The camera's picture is taken.
    pub video: bool,
    /// The camera's sound is taken.
    pub audio: bool,
}

impl MediaFilter {
    /// Both media: no `#media`.
    pub const ALL: Self = Self { video: true, audio: true };

    /// Whether media of `kind` is taken.
    pub fn allows(self, kind: MediaKind) -> bool {
        match kind {
            MediaKind::Video => self.video,
            MediaKind::Audio => self.audio,
            // A data track is taken by a source that is asked for it (CDC4), never by default.
            MediaKind::Data => false,
        }
    }
}

/// One `#header=Name: value` of a source: sent with each request to the
/// source's own origin and to no other. Its [`fmt::Debug`] form never shows
/// the value.
#[derive(Clone, PartialEq, Eq)]
pub struct SourceHeader {
    /// The name, as written.
    pub name: String,
    /// The value: printable ASCII, trimmed. A credential, often.
    pub value: String,
}

impl fmt::Debug for SourceHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceHeader").field("name", &self.name).field("value", &"***").finish()
    }
}

/// A server certificate's SHA-256 digest (`#fingerprint=sha256:<64 hex digits>`;
/// MediaMTX's `sourceFingerprint` is the same digest without the prefix, taken
/// too): the certificate the source pins.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// Reads `sha256:` (or nothing) then the 64 hexadecimal digits of the
    /// digest, upper or lower case, with or without `:` between bytes
    /// (`openssl x509 -fingerprint` writes `AB:CD:...`).
    pub fn parse(text: &str) -> Result<Self, SpecError> {
        let digits = match text.split_once(':') {
            Some((algorithm, rest)) if algorithm.len() > 2 => {
                if !algorithm.eq_ignore_ascii_case("sha256") {
                    return Err(invalid("#fingerprint is a SHA-256 digest: sha256:<64 hexadecimal digits>"));
                }
                rest
            }
            _ => text,
        };
        let mut bytes = [0u8; 32];
        let mut nibbles = digits.bytes().filter(|b| *b != b':').map(|b| (b as char).to_digit(16));
        for byte in &mut bytes {
            let (Some(Some(high)), Some(Some(low))) = (nibbles.next(), nibbles.next()) else {
                return Err(invalid("#fingerprint is a SHA-256 digest: sha256:<64 hexadecimal digits>"));
            };
            *byte = u8::try_from(high * 16 + low).unwrap_or_default();
        }
        if nibbles.next().is_some() || digits.len() > 95 {
            return Err(invalid("#fingerprint is a SHA-256 digest: sha256:<64 hexadecimal digits>"));
        }
        Ok(Self(bytes))
    }

    /// The digest.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sha256:")?;
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

/// Whether `byte` may be in a header name (RFC 9110's token).
fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn header_of(raw: &str) -> Result<SourceHeader, SpecError> {
    let Some((name, value)) = raw.split_once(':') else {
        return Err(invalid("#header is written #header=Name: value"));
    };
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() || name.len() > MAX_HEADER_NAME_BYTES || !name.bytes().all(is_token_byte) {
        return Err(invalid(format!(
            "the name of a #header is 1 to {MAX_HEADER_NAME_BYTES} characters of a header name"
        )));
    }
    if RESERVED_HEADERS.iter().any(|reserved| name.eq_ignore_ascii_case(reserved)) {
        return Err(invalid(format!("#header cannot set {name}: the client writes it itself")));
    }
    if value.len() > MAX_HEADER_VALUE_BYTES || !value.bytes().all(|b| matches!(b, 0x20..=0x7E)) {
        return Err(invalid(format!(
            "the value of a #header is printable ASCII, at most {MAX_HEADER_VALUE_BYTES} bytes"
        )));
    }
    Ok(SourceHeader { name: name.to_owned(), value: value.to_owned() })
}

impl SourceSpec {
    /// The `#media=` option: which media the source takes. `video`, `audio`
    /// or both separated by a comma (go2rtc reads it as a substring, so
    /// `video,audio` and `audio,video` work there); anything else, and a
    /// second `#media`, is refused.
    pub fn media_filter(&self) -> Result<MediaFilter, SpecError> {
        let mut values = self.fragment_all("media");
        let Some(first) = values.next() else { return Ok(MediaFilter::ALL) };
        if values.next().is_some() {
            return Err(invalid("#media is given once: #media=video, #media=audio or #media=video,audio"));
        }
        let mut filter = MediaFilter { video: false, audio: false };
        for part in first.split(',') {
            match part.trim() {
                "video" => filter.video = true,
                "audio" => filter.audio = true,
                _ => return Err(invalid("#media is video, audio or video,audio")),
            }
        }
        Ok(filter)
    }

    /// The `#header=Name: value` options, in order: at most [`MAX_HEADERS`],
    /// each with a header's name, no name the client writes itself, a value
    /// of printable ASCII (a CR or LF never gets this far: the spec refuses
    /// control characters). A value holding `#` cannot be written: `#` ends
    /// the option.
    pub fn headers(&self) -> Result<Vec<SourceHeader>, SpecError> {
        let mut headers = Vec::new();
        for raw in self.fragment_all("header") {
            if headers.len() >= MAX_HEADERS {
                return Err(invalid(format!("at most {MAX_HEADERS} #header options")));
            }
            headers.push(header_of(raw)?);
        }
        Ok(headers)
    }

    /// The `#fingerprint=` option: the certificate the source pins, if any.
    pub fn fingerprint(&self) -> Result<Option<Fingerprint>, SpecError> {
        let mut values = self.fragment_all("fingerprint");
        let Some(first) = values.next() else { return Ok(None) };
        if values.next().is_some() {
            return Err(invalid("#fingerprint is given once"));
        }
        Fingerprint::parse(first).map(Some)
    }
}

/// What the fuzz target and the property tests hold `text` to: whatever it
/// is, reading its options never panics, stays within the bounds, writes a
/// fingerprint back as it was read, and the spec's redacted form shows no
/// header's value. `Err` names the invariant that broke.
pub fn options_invariants(text: &str) -> Result<(), String> {
    let Ok(spec) = SourceSpec::parse(text) else { return Ok(()) };
    let _ = spec.media_filter();
    if let Ok(headers) = spec.headers() {
        if headers.len() > MAX_HEADERS {
            return Err(format!("{} headers", headers.len()));
        }
        for header in &headers {
            let name_ok = !header.name.is_empty()
                && header.name.len() <= MAX_HEADER_NAME_BYTES
                && header.name.bytes().all(is_token_byte);
            let value_ok = header.value.len() <= MAX_HEADER_VALUE_BYTES
                && header.value.bytes().all(|b| matches!(b, 0x20..=0x7E))
                && header.value.trim() == header.value;
            if !name_ok || !value_ok || RESERVED_HEADERS.iter().any(|r| header.name.eq_ignore_ascii_case(r)) {
                return Err(format!("a header that passed a bound: {header:?}"));
            }
            let masked = SourceHeader { name: header.name.clone(), value: "***".to_owned() };
            if format!("{header:?}") != format!("{masked:?}") {
                return Err("a header's Debug form shows its value".to_owned());
            }
        }
    }
    if let Ok(Some(fingerprint)) = spec.fingerprint()
        && Fingerprint::parse(&fingerprint.to_string()) != Ok(fingerprint)
    {
        return Err(format!("{fingerprint} is not read back as written"));
    }
    // Whatever the option says, the redacted form has no text after a
    // header's colon but the mask.
    let redacted = spec.redacted();
    for fragment in redacted.split('#').skip(1) {
        if let Some(header) = fragment.get(..7).filter(|key| key.eq_ignore_ascii_case("header=")).and(fragment.get(7..))
            && header.split_once(':').map_or(header, |(_, value)| value.trim()) != "***"
        {
            return Err(format!("a header's value shown in {redacted:?}"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "spec_options_tests.rs"]
mod tests;
