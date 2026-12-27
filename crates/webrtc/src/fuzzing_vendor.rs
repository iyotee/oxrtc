//! Harnesses of the fuzz targets `creality_envelope` and `milestone_json` and
//! of the property tests that run them on stable (F29 WH3): what a printer or
//! a VMS gateway on the LAN makes this client read.
//!
//! Each returns `Err` naming the invariant that broke; a panic is a defect by
//! itself.

use crate::source::creality_wire::{MAX_SDP_BYTES, answer_sdp, offer_body, repair};
use crate::source::milestone_wire::{
    MAX_CANDIDATE_BYTES, MAX_SESSION_ID_BYTES, TOKEN_LIFE, is_iso_time, parse_candidates, parse_session, parse_token,
};

/// Any bytes as a Creality printer's answer: an SDP taken is within the
/// engine's bound and starts `v=0`, its repair only ever removes (the result
/// is never longer, keeps the head and every later section's bytes, and no
/// `x-google` attribute of the first section survives), a refusal repeats
/// nothing of the body, and an offer's envelope reads back as the SDP it
/// wrapped.
pub fn creality_envelope(data: &[u8]) -> Result<(), String> {
    if let Ok(text) = std::str::from_utf8(data) {
        let wrapped = offer_body(text);
        let json = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, wrapped.as_bytes())
            .map_err(|_| "an offer envelope that is not base64".to_owned())?;
        let value: serde_json::Value =
            serde_json::from_slice(&json).map_err(|_| "an offer envelope that is not JSON")?;
        if value.get("sdp").and_then(serde_json::Value::as_str) != Some(text) {
            return Err("an offer envelope that does not read back".into());
        }
    }
    let sdp = match answer_sdp(data) {
        Ok(sdp) => sdp,
        Err(error) => {
            let said = error.to_string();
            let echoed = std::str::from_utf8(data).ok().map(str::trim).filter(|t| t.len() >= 12);
            if echoed.is_some_and(|t| said.contains(t)) {
                return Err("a refusal that repeats the body".into());
            }
            return Ok(());
        }
    };
    if sdp.len() > MAX_SDP_BYTES || !sdp.starts_with("v=0") {
        return Err("an SDP that is over its bound or does not start v=0".into());
    }
    let Ok(repaired) = repair(&sdp) else { return Ok(()) };
    if repaired.sdp.len() > sdp.len() {
        return Err("a repair that made the SDP longer".into());
    }
    let first = sdp.find("\nm=").map(|n| n + 1).or_else(|| sdp.starts_with("m=").then_some(0));
    if let Some(first) = first {
        if !repaired.sdp.starts_with(&sdp[..first]) {
            return Err("a repair that changed the head of the SDP".into());
        }
        let after = sdp[first..].find("\nm=").map(|n| first + n + 1);
        if let Some(after) = after
            && !repaired.sdp.ends_with(&sdp[after..])
        {
            return Err("a repair that changed a later section".into());
        }
        let section_end = after.map_or(repaired.sdp.len(), |a| repaired.sdp.len() - (sdp.len() - a));
        let section = repaired.sdp.get(first..section_end).unwrap_or_default();
        if section.lines().any(|l| (l.starts_with("a=fmtp:") || l.starts_with("a=rtpmap:")) && l.contains("x-google")) {
            return Err("an x-google attribute that survived the repair".into());
        }
    }
    Ok(())
}

/// Any bytes as the token reply, the session reply and the candidate list of
/// an XProtect gateway, and as a playback time: a token is printable and lives
/// within its bounds, a session's id is safe to put in a path and its offer is
/// an SDP the engine takes, a candidate is one printable line within its
/// bound, a time that is taken is short, and nothing panics.
pub fn milestone_json(data: &[u8]) -> Result<(), String> {
    if let Ok(token) = parse_token(data) {
        let life = token.life;
        if life < TOKEN_LIFE.0 || life > TOKEN_LIFE.1 {
            return Err("a token life outside its bounds".into());
        }
        let access = token.access.expose();
        if access.is_empty() || !access.bytes().all(|b| matches!(b, 0x21..=0x7E)) {
            return Err("an access token that is not printable".into());
        }
        if format!("{token:?}").contains(access) && access.len() >= 8 {
            return Err("a token in its debug text".into());
        }
    }
    if let Ok(opened) = parse_session(data) {
        let safe = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'{' | b'}');
        if opened.id.is_empty() || opened.id.len() > MAX_SESSION_ID_BYTES || !opened.id.bytes().all(safe) {
            return Err("a session id that is not safe in a path".into());
        }
        if !opened.offer.starts_with("v=0") || opened.offer.len() > oxrtc_core::MAX_SDP_BYTES {
            return Err("an offer that is not an SDP the engine takes".into());
        }
    }
    let lines = parse_candidates(data);
    if lines.len() > oxrtc_core::MAX_CANDIDATES_PER_MESSAGE {
        return Err("more candidates than a message may carry".into());
    }
    for line in &lines {
        if !line.starts_with("candidate:")
            || line.len() > MAX_CANDIDATE_BYTES
            || line.bytes().any(|b| b < b' ' || b == 0x7f)
        {
            return Err("a candidate that is not one printable line within its bound".into());
        }
    }
    if let Ok(text) = std::str::from_utf8(data)
        && is_iso_time(text)
        && text.len() > 40
    {
        return Err("a time that is taken and is too long to be one".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_vendor_tests.rs"]
mod tests;
