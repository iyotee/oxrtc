//! Harness of the fuzz target `ws_signal` and of the property tests that run
//! it on stable (F29 WS1/WS2): any bytes as one WebSocket message through
//! every signalling envelope decoder of a pulled source. Today that is
//! go2rtc's; each dialect that lands adds its decoder here.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by
//! itself.

use crate::source::signal::go2rtc::{self, Incoming, MAX_CANDIDATE_BYTES, MAX_ERROR_CHARS};

/// One message, as text, through go2rtc's envelope decoder: a candidate it
/// returns is one printable line within its bound that starts like one, an
/// error's reason is bounded and has no control character, and an answer is
/// never empty.
pub fn ws_signal(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    match go2rtc::decode(text) {
        Ok(Incoming::Candidate(Some(line))) => {
            if line.len() > MAX_CANDIDATE_BYTES || !line.starts_with("candidate:") {
                return Err("a candidate that is not one, or is over its bound".into());
            }
            if line.bytes().any(|b| b < b' ' || b == 0x7f) {
                return Err("a candidate with a control character".into());
            }
        }
        Ok(Incoming::Error(reason)) => {
            if reason.chars().count() > MAX_ERROR_CHARS || reason.chars().any(char::is_control) {
                return Err("an error reason that is long or not printable".into());
            }
        }
        Ok(Incoming::Answer(sdp)) if sdp.trim().is_empty() => return Err("an empty answer was taken".into()),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_signal_tests.rs"]
mod tests;
