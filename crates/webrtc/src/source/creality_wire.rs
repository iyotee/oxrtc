//! What a Creality printer's WebRTC endpoint says, read without I/O (F29
//! WH3): the envelope of the offer and of the answer, and the repair of the
//! answer's SDP before it is applied.
//!
//! The envelope is go2rtc's `crealityClient` (`internal/webrtc/
//! client_creality.go`): the offer travels as the base64 of the JSON
//! `{"type": "offer", "sdp": ...}`, and the answer comes back the same way.
//! This reader takes that and is more tolerant where a printer's firmware is
//! loose: unpadded or URL-safe base64, surrounding white space, and a body that
//! is the JSON itself or the bare SDP.
//!
//! The repair is go2rtc's `fixCrealitySDP`, written as a sanitizer: in the
//! **first media section only**, the first payload type of the `m=` line is
//! dropped with its `rtpmap`, `fmtp` and `rtcp-fb` lines, and every `fmtp` or
//! `rtpmap` that mentions `x-google` goes too. The printer lists that first
//! codec twice (a second `fmtp` of the same codec carrying `x-google` keys),
//! and a strict SDP parser refuses the duplicate. Where there is nothing to
//! repair (one payload type, no `x-google`) the SDP passes unchanged, and a
//! section the repair would empty is left alone: go2rtc leaves an `m=` line
//! with no format, which no engine takes.
//!
//! No message here repeats a body: it is the printer's SDP, with its ICE
//! credentials.

use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use oxrtc_core::PeerError;
use serde_json::{Value, json};

/// The longest body of the printer's answer read, in bytes: a 64 KiB SDP in
/// JSON in base64 is about 90 KiB.
pub const MAX_ENVELOPE_BYTES: usize = 128 * 1024;
/// The longest SDP the printer's answer may hold, as the engine's own.
pub const MAX_SDP_BYTES: usize = oxrtc_core::MAX_SDP_BYTES;

/// Answers repaired since the process started: a printer whose firmware is
/// fixed stops counting.
static REPAIRED: AtomicU64 = AtomicU64::new(0);

/// How many answers [`repair`] has changed in this process.
pub fn repaired() -> u64 {
    REPAIRED.load(Ordering::Relaxed)
}

const LENIENT_STANDARD: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);
const LENIENT_URL: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fn protocol(reason: &str) -> PeerError {
    PeerError::Protocol(format!("the printer's answer {reason}"))
}

/// The body of the offer's `POST`: the base64 of the JSON `{"type":"offer",
/// "sdp":...}`, as go2rtc writes it.
pub fn offer_body(sdp: &str) -> String {
    let envelope = json!({ "type": "offer", "sdp": sdp }).to_string();
    base64::engine::general_purpose::STANDARD.encode(envelope)
}

/// The SDP of the printer's answer, not yet repaired.
pub fn answer_sdp(body: &[u8]) -> Result<String, PeerError> {
    if body.len() > MAX_ENVELOPE_BYTES {
        return Err(protocol("is larger than the envelope allows"));
    }
    let raw = std::str::from_utf8(body).map_err(|_| protocol("is not text"))?;
    let text = raw.trim();
    if text.is_empty() {
        return Err(protocol("is empty"));
    }
    // A printer that answers the bare SDP, or the JSON unwrapped.
    let json: Vec<u8> = if text.starts_with("v=0") {
        return bounded(raw.trim_start().to_owned());
    } else if text.starts_with('{') {
        text.as_bytes().to_vec()
    } else {
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        LENIENT_STANDARD
            .decode(compact.as_bytes())
            .or_else(|_| LENIENT_URL.decode(compact.as_bytes()))
            .map_err(|_| protocol("is not base64"))?
    };
    let value: Value = serde_json::from_slice(&json).map_err(|_| protocol("is not JSON"))?;
    let sdp = value.get("sdp").and_then(Value::as_str).ok_or_else(|| protocol("holds no sdp"))?;
    bounded(sdp.to_owned())
}

fn bounded(sdp: String) -> Result<String, PeerError> {
    if sdp.len() > MAX_SDP_BYTES {
        return Err(protocol("holds an SDP larger than the engine takes"));
    }
    if !sdp.starts_with("v=0") {
        return Err(protocol("holds an SDP that does not start with v=0"));
    }
    Ok(sdp)
}

/// What [`repair`] changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repaired {
    /// The SDP to apply.
    pub sdp: String,
    /// The payload type dropped from the `m=` line, if one was.
    pub skipped: Option<String>,
    /// The attribute lines removed.
    pub removed: usize,
}

/// Whether an `a=` attribute (without its `a=`) belongs to payload type `pt`:
/// `rtpmap:96 H264/90000`, `fmtp:96 ...`, `rtcp-fb:96 nack`.
fn names_payload(attribute: &str, pt: &str) -> bool {
    let Some((key, value)) = attribute.split_once(':') else { return false };
    matches!(key, "rtpmap" | "fmtp" | "rtcp-fb") && value.split_whitespace().next().is_some_and(|first| first == pt)
}

/// go2rtc's `fixCrealitySDP` over text, tolerant: the first media section is
/// repaired and every other byte is the printer's own, line ends included.
pub fn repair(sdp: &str) -> Result<Repaired, PeerError> {
    let lines: Vec<&str> = sdp.split_inclusive('\n').collect();
    let is_media = |l: &&str| l.starts_with("m=");
    let first = lines.iter().position(is_media).ok_or_else(|| protocol("holds no media section"))?;
    let end = lines.iter().skip(first + 1).position(is_media).map_or(lines.len(), |n| first + 1 + n);
    let media = lines.get(first).copied().unwrap_or_default();
    let bare = media.trim_end_matches(['\r', '\n']);
    let ending = media.get(bare.len()..).unwrap_or_default();
    let fields: Vec<&str> = bare.split(' ').collect();
    // `m=video 9 UDP/TLS/RTP/SAVPF 96 97`: three fields, then the formats.
    let (lead, formats) = fields.split_at(fields.len().min(3));
    // Not when everything after the first is only there to repair it: a
    // firmware that answers one codec and its `rtx` has nothing to skip, and
    // go2rtc's rule would leave it no picture.
    let section = lines.get(first + 1..end).unwrap_or_default();
    let is_codec = |pt: &&str| {
        let repair_only = |name: &str| {
            let name = name.split('/').next().unwrap_or_default();
            ["rtx", "red", "ulpfec", "flexfec-03"].iter().any(|r| name.eq_ignore_ascii_case(r))
        };
        !section.iter().any(|line| {
            let named = line.trim_end().strip_prefix("a=rtpmap:").and_then(|v| v.split_once(' '));
            named.is_some_and(|(of, name)| of == *pt && repair_only(name))
        })
    };
    let skipped = formats.iter().skip(1).any(is_codec).then(|| formats.first().copied().unwrap_or_default().to_owned());
    let mut out = String::with_capacity(sdp.len());
    lines.iter().take(first).for_each(|l| out.push_str(l));
    out.push_str(&lead.join(" "));
    for pt in formats.iter().skip(usize::from(skipped.is_some())) {
        out.push(' ');
        out.push_str(pt);
    }
    out.push_str(ending);
    let mut removed = 0;
    for line in lines.iter().skip(first + 1).take(end - first - 1) {
        let attribute = line.trim_end_matches(['\r', '\n']).strip_prefix("a=");
        let drop = attribute.is_some_and(|a| {
            let key = a.split(':').next().unwrap_or_default();
            (matches!(key, "fmtp" | "rtpmap") && a.contains("x-google"))
                || skipped.as_deref().is_some_and(|pt| names_payload(a, pt))
        });
        if drop {
            removed += 1;
        } else {
            out.push_str(line);
        }
    }
    lines.iter().skip(end).for_each(|l| out.push_str(l));
    if skipped.is_some() || removed > 0 {
        REPAIRED.fetch_add(1, Ordering::Relaxed);
    }
    Ok(Repaired { sdp: out, skipped, removed })
}

#[cfg(test)]
#[path = "creality_wire_tests.rs"]
mod tests;
