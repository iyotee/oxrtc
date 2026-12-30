//! ONVIF scopes (F18 OVA4): the `onvif://www.onvif.org/...` URIs a device
//! lists in its `d:Scopes` (ONVIF Core 7.3.2). `name`, `hardware`, `location`,
//! `type` and `Profile` are read into a typed [`OnvifScopes`], with the
//! percent-decoding a name needs (`AXIS%20M1065-LW`), and written back by the
//! `*_scope` builders for a responder (OVD2) or a fixture.
//!
//! The decoding is RFC 3986's (`%XX` only: a `+` stays a `+`), not the form
//! decoding go2rtc 1.9.15's `findScope` applies (`url.QueryUnescape`, which
//! turns a `+` into a space and so reads `Cam+1` as `Cam 1`): a scope is a
//! URI, not a query string. An escape that is not two hex digits is kept
//! as written, and bytes that are not UTF-8 after decoding are replaced.

/// The base every ONVIF scope starts with.
pub const ONVIF_SCOPE_BASE: &str = "onvif://www.onvif.org/";

/// Decodes the `%XX` escapes of `text`; a `%` not followed by two hex digits
/// is kept as it is, and a decoded run that is not UTF-8 is read lossily.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
        if bytes.get(i) == Some(&b'%')
            && let (Some(h), Some(l)) = (hex(bytes.get(i + 1)), hex(bytes.get(i + 2)))
            && let Ok(byte) = u8::try_from(h * 16 + l)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        if let Some(b) = bytes.get(i) {
            out.push(*b);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Encodes `text` for one path segment: everything but the RFC 3986
/// unreserved characters (`A-Z a-z 0-9 - . _ ~`) becomes `%XX`.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// An ONVIF profile a device declares with `Profile/<x>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Profile {
    /// `Profile/S`: streaming.
    S,
    /// `Profile/T`: advanced streaming.
    T,
    /// `Profile/G`: recording and replay.
    G,
    /// `Profile/C`: access control.
    C,
    /// `Profile/A`: access control configuration.
    A,
    /// `Profile/M`: metadata and events.
    M,
    /// `Profile/Streaming`: the name older cameras wrote for streaming.
    Streaming,
    /// Any other, as written.
    Other(String),
}

impl Profile {
    /// The profile a scope's last segment names.
    pub fn from_segment(segment: &str) -> Profile {
        match segment.to_ascii_lowercase().as_str() {
            "s" => Profile::S,
            "t" => Profile::T,
            "g" => Profile::G,
            "c" => Profile::C,
            "a" => Profile::A,
            "m" => Profile::M,
            "streaming" => Profile::Streaming,
            _ => Profile::Other(segment.to_string()),
        }
    }

    /// The segment written in a scope.
    pub fn segment(&self) -> &str {
        match self {
            Profile::S => "S",
            Profile::T => "T",
            Profile::G => "G",
            Profile::C => "C",
            Profile::A => "A",
            Profile::M => "M",
            Profile::Streaming => "Streaming",
            Profile::Other(s) => s,
        }
    }

    /// Whether the profile means the device streams video.
    pub fn streams(&self) -> bool {
        matches!(self, Profile::S | Profile::T | Profile::Streaming)
    }
}

/// What a device's scopes say about it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OnvifScopes {
    /// `name/<n>`, decoded: the first one when a device lists several.
    pub name: Option<String>,
    /// `hardware/<h>`, decoded.
    pub hardware: Option<String>,
    /// Every `location/...`, decoded segment by segment and joined by `/`
    /// (`country/china`, `city/shenzhen`).
    pub locations: Vec<String>,
    /// Every `type/<t>` (`Network_Video_Transmitter`, `video_encoder`, `PTZ`),
    /// decoded, in order, without repeats.
    pub types: Vec<String>,
    /// Every `Profile/<x>`, in order, without repeats.
    pub profiles: Vec<Profile>,
    /// The scopes that are not one of the above (a vendor's own, a
    /// `onvif://` category this crate does not read, a foreign URI), as written.
    pub other: Vec<String>,
}

impl OnvifScopes {
    /// Reads `scopes` (each one URI, as listed in `d:Scopes`).
    pub fn parse<S: AsRef<str>>(scopes: &[S]) -> OnvifScopes {
        let mut out = OnvifScopes::default();
        for scope in scopes {
            let scope = scope.as_ref();
            let Some(rest) = strip_base(scope) else {
                out.other.push(scope.to_string());
                continue;
            };
            let (category, value) = rest.split_once('/').unwrap_or((rest, ""));
            match category.to_ascii_lowercase().as_str() {
                "name" if !value.is_empty() => {
                    out.name.get_or_insert_with(|| percent_decode(value));
                }
                "hardware" if !value.is_empty() => {
                    out.hardware.get_or_insert_with(|| percent_decode(value));
                }
                "location" if !value.is_empty() => push_new(&mut out.locations, decode_path(value)),
                "type" if !value.is_empty() => push_new(&mut out.types, percent_decode(value)),
                "profile" if !value.is_empty() => push_new(&mut out.profiles, Profile::from_segment(value)),
                _ => out.other.push(scope.to_string()),
            }
        }
        out
    }

    /// Whether any profile of the device is one that streams.
    pub fn streams(&self) -> bool {
        self.profiles.iter().any(Profile::streams)
    }

    /// Whether a `type/<t>` equal to `wanted` (ignoring case) is listed.
    pub fn has_type(&self, wanted: &str) -> bool {
        self.types.iter().any(|t| t.eq_ignore_ascii_case(wanted))
    }
}

fn push_new<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn decode_path(value: &str) -> String {
    value.split('/').map(percent_decode).collect::<Vec<_>>().join("/")
}

/// The part of `scope` after `onvif://www.onvif.org/`, when it starts with it
/// (scheme and host compared without regard to case).
pub fn strip_base(scope: &str) -> Option<&str> {
    let head = scope.get(..ONVIF_SCOPE_BASE.len())?;
    head.eq_ignore_ascii_case(ONVIF_SCOPE_BASE).then(|| scope.get(ONVIF_SCOPE_BASE.len()..)).flatten()
}

/// `onvif://www.onvif.org/name/<name>`, the name percent-encoded.
pub fn name_scope(name: &str) -> String {
    format!("{ONVIF_SCOPE_BASE}name/{}", percent_encode(name))
}

/// `onvif://www.onvif.org/hardware/<hardware>`.
pub fn hardware_scope(hardware: &str) -> String {
    format!("{ONVIF_SCOPE_BASE}hardware/{}", percent_encode(hardware))
}

/// `onvif://www.onvif.org/location/<a>/<b>`: each segment encoded, the
/// slashes kept (`location("country/china")`).
pub fn location_scope(location: &str) -> String {
    let path: Vec<String> = location.split('/').map(percent_encode).collect();
    format!("{ONVIF_SCOPE_BASE}location/{}", path.join("/"))
}

/// `onvif://www.onvif.org/type/<t>`.
pub fn type_scope(kind: &str) -> String {
    format!("{ONVIF_SCOPE_BASE}type/{}", percent_encode(kind))
}

/// `onvif://www.onvif.org/Profile/<x>`.
pub fn profile_scope(profile: &Profile) -> String {
    format!("{ONVIF_SCOPE_BASE}Profile/{}", percent_encode(profile.segment()))
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
