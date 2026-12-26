//! The back channel's side of the SDP, and of the `Require` header that asks
//! for it (ONVIF Streaming Specification 5.3, RFC 2326 section 12.32).
//!
//! A stream whose speaker takes sound is described with one extra `audio`
//! media a line, `a=sendonly` as the specification has it (the direction is
//! the client's: it sends), in each of the formats the speaker takes. The
//! client sets up the one it wants to use, by the payload type it sends.

use oxrtc_core::{Codec, TalkFormat, TrackInfo};
use rtsp_types::headers::REQUIRE;
use sdp_types::{Attribute, Media};

use crate::conn::Req;
use crate::sdp::{attribute, control, fmtp, rtpmap};

/// The option tag of ONVIF's back channel.
pub(crate) const BACKCHANNEL: &str = "www.onvif.org/ver20/backchannel";

/// Most back channel lines one description carries.
pub(crate) const MAX_LINES: usize = 4;

/// Longest `Require` value read, in bytes. A client names one or two tags.
const MAX_REQUIRE_BYTES: usize = 512;
/// Most tags of a `Require` value read.
const MAX_TAGS: usize = 16;
/// Most unsupported tags a `551` names, each cut to [`MAX_TAG_BYTES`].
const MAX_UNSUPPORTED: usize = 4;
const MAX_TAG_BYTES: usize = 64;

/// What a request requires.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Requires {
    /// The back channel is among the tags.
    pub(crate) backchannel: bool,
    /// Tags this server does not know, cleaned to what an option tag is made
    /// of and bounded: what a `551` names. Nothing else a client wrote is
    /// written back.
    pub(crate) unknown: Vec<String>,
    /// More tags than the bound read, or a value longer than it: the
    /// remainder is unknown by definition.
    pub(crate) overflow: bool,
}

impl Requires {
    /// Whether a request that requires this can be served, with the back
    /// channel `offered` or not.
    pub(crate) fn unsupported(&self, offered: bool) -> Vec<String> {
        let mut out = self.unknown.clone();
        if self.backchannel && !offered && out.len() < MAX_UNSUPPORTED {
            out.push(BACKCHANNEL.to_owned());
        }
        out
    }

    /// Whether the request names nothing this server can not do, when the
    /// back channel is `offered` or not.
    pub(crate) fn is_served(&self, offered: bool) -> bool {
        !self.overflow && self.unknown.is_empty() && (offered || !self.backchannel)
    }
}

fn clean_tag(tag: &str) -> String {
    tag.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | '/') { c } else { '?' })
        .take(MAX_TAG_BYTES)
        .collect()
}

/// Reads the `Require` header: a comma separated list of option tags, matched
/// without regard to case (RFC 2326 section 12.32), bounded in length and in
/// count.
pub(crate) fn requires(request: &Req) -> Requires {
    let mut out = Requires::default();
    let Some(value) = request.header(&REQUIRE) else { return out };
    let value = value.as_str();
    if value.len() > MAX_REQUIRE_BYTES {
        out.overflow = true;
    }
    let text = value.get(..value.len().min(MAX_REQUIRE_BYTES)).unwrap_or_default();
    for (position, tag) in text.split(',').map(str::trim).filter(|tag| !tag.is_empty()).enumerate() {
        if position >= MAX_TAGS {
            out.overflow = true;
            break;
        }
        if tag.eq_ignore_ascii_case(BACKCHANNEL) {
            out.backchannel = true;
        } else if out.unknown.len() < MAX_UNSUPPORTED {
            out.unknown.push(clean_tag(tag));
        } else {
            out.overflow = true;
        }
    }
    out
}

/// Whether a DESCRIBE query asks for the back channel the way go2rtc does:
/// `backchannel=1` (any of `1`, `true`, `yes`).
pub(crate) fn query_asks(query: &str) -> bool {
    query.trim_start_matches('?').split('&').any(|pair| {
        pair.split_once('=').is_some_and(|(key, value)| {
            key == "backchannel" && matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes")
        })
    })
}

/// The payload type a line is announced with: RFC 3551's static types where
/// the format is one, a dynamic one (96 and up, by the line's place) where not.
pub(crate) fn payload_type_of(format: &TalkFormat, place: usize) -> u8 {
    match (format.codec, format.clock_rate, format.channels) {
        (Codec::Pcmu, 8000, 1) => 0,
        (Codec::Pcma, 8000, 1) => 8,
        (Codec::G722, 8000, 1) => 9,
        (Codec::L16, 44_100, 2) => 10,
        (Codec::L16, 44_100, 1) => 11,
        _ => 96u8.saturating_add(u8::try_from(place).unwrap_or(0)),
    }
}

/// The track a format is announced as: what `rtpmap` and `fmtp` read.
fn track_of(format: &TalkFormat) -> TrackInfo {
    TrackInfo::audio(format.codec, format.clock_rate, format.channels).with_params(format.params.clone())
}

/// The media of line `place`, controlled as track `track`.
pub(crate) fn media(format: &TalkFormat, place: usize, track: usize) -> Media {
    let payload = payload_type_of(format, place);
    let info = track_of(format);
    let mut attributes = vec![attribute("rtpmap", format!("{payload} {}", rtpmap(&info)))];
    if let Some(f) = fmtp(&info) {
        attributes.push(attribute("fmtp", format!("{payload} {f}")));
    }
    if let Some(ptime) = format.ptime_ms {
        attributes.push(attribute("ptime", ptime.to_string()));
    }
    if let Some(max) = format.max_ptime_ms {
        attributes.push(attribute("maxptime", max.to_string()));
    }
    attributes.push(attribute("control", control(track)));
    attributes.push(Attribute { attribute: "sendonly".to_owned(), value: None });
    Media {
        media: "audio".to_owned(),
        port: 0,
        num_ports: None,
        proto: "RTP/AVP".to_owned(),
        fmt: payload.to_string(),
        media_title: None,
        connections: Vec::new(),
        bandwidths: Vec::new(),
        key: None,
        attributes,
    }
}

/// The lines of a description, one media each, from the first control number `first`.
pub(crate) fn medias(formats: &[TalkFormat], first: usize) -> Vec<Media> {
    formats.iter().enumerate().map(|(place, format)| media(format, place, first + place)).collect()
}

#[cfg(test)]
#[path = "talk_sdp_tests.rs"]
mod tests;
