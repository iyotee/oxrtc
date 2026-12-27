//! Harness of the fuzz target `ws_signal` and of the property tests that run
//! it on stable (F29 WS1/WS2): any bytes as one WebSocket message through
//! every signalling envelope decoder of a pulled source. Today that is
//! go2rtc's and Amazon Kinesis'; each dialect that lands adds its decoder here.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by
//! itself.

use crate::source::signal::{
    DecodeError, Incoming, MAX_CANDIDATE_BYTES, MAX_ERROR_CHARS, MAX_MESSAGE, go2rtc, kinesis,
};

/// What either decoder returns for a message must hold: a candidate it
/// returns is one printable line within its bound that starts like one, an
/// error's or a remark's reason is bounded and has no control character, and
/// an answer is never empty.
fn invariants(read: Result<Incoming, DecodeError>) -> Result<(), String> {
    match read {
        Ok(Incoming::Candidate(Some(line))) => {
            if line.len() > MAX_CANDIDATE_BYTES || !line.starts_with("candidate:") {
                return Err("a candidate that is not one, or is over its bound".into());
            }
            if line.bytes().any(|b| b < b' ' || b == 0x7f) {
                return Err("a candidate with a control character".into());
            }
        }
        Ok(Incoming::Error(reason) | Incoming::Note(reason)) => {
            if reason.chars().count() > MAX_ERROR_CHARS || reason.chars().any(char::is_control) {
                return Err("an error reason that is long or not printable".into());
            }
        }
        Ok(Incoming::Answer(sdp)) if sdp.trim().is_empty() => return Err("an empty answer was taken".into()),
        Ok(Incoming::Answer(sdp)) if sdp.len() > MAX_MESSAGE => return Err("an answer longer than a message".into()),
        _ => {}
    }
    Ok(())
}

/// One message, as text, through go2rtc's envelope decoder and Amazon
/// Kinesis': the same bytes as a whole message and, for Kinesis, as the
/// base64 payload of an answer and of a candidate (where a message's own
/// bytes could never reach the payload decoder).
pub fn ws_signal(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    invariants(go2rtc::decode(text))?;
    invariants(kinesis::decode(text))?;
    for kind in ["SDP_ANSWER", "ICE_CANDIDATE"] {
        let wrapped = serde_json::json!({ "messageType": kind, "messagePayload": text }).to_string();
        invariants(kinesis::decode(&wrapped))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_signal_tests.rs"]
mod tests;
