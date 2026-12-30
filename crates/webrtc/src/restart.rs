//! ICE restart by `PATCH` (RFC 9725 4.3.1): a fragment that carries another
//! `ice-ufrag` than the one the session knows is the peer saying its network
//! changed. The offer the session was answered for is answered again with the
//! new credentials (which is what MediaMTX does with pion, and what a browser's
//! own renegotiation is to str0m): ICE starts over, DTLS and SRTP go on, the
//! media of the session is not touched. go2rtc has no `PATCH` at all.

use str0m::change::SdpOffer;
use str0m::{Candidate, Rtc};

use crate::candidates::readable;
use crate::resource::ResourceError;

/// Restarts one session takes, in all: a network that changes this often
/// reconnects with a new offer, and the bound keeps a client from turning a
/// session into a negotiation loop.
pub const MAX_ICE_RESTARTS: usize = 64;

/// The longest ICE user name fragment and password (RFC 8839 5.4).
const MAX_CREDENTIAL: usize = 256;

/// What an ICE restart answers the `PATCH` with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceRestart {
    /// The `application/trickle-ice-sdpfrag` body: the server's new user name
    /// fragment and password, and all of its candidates.
    pub fragment: String,
    /// The server's new user name fragment (the answer's `ETag`, as
    /// MediaMTX's).
    pub ufrag: String,
}

/// Whether `value` is at least `min` and at most 256 `ice-char`s.
fn ice_chars(value: &str, min: usize) -> bool {
    (min..=MAX_CREDENTIAL).contains(&value.len())
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// The credentials of a restart, checked: they are written into the offer.
pub(crate) fn credentials<'a>(ufrag: &'a str, pwd: Option<&'a str>) -> Result<(&'a str, &'a str), ResourceError> {
    let bad = |reason: &str| ResourceError::BadFragment(format!("an ice restart needs {reason}"));
    let pwd = pwd.ok_or_else(|| bad("a=ice-pwd beside the new a=ice-ufrag"))?;
    if !ice_chars(ufrag, 4) {
        return Err(bad("an a=ice-ufrag of 4 to 256 ice characters"));
    }
    if !ice_chars(pwd, 22) {
        return Err(bad("an a=ice-pwd of 22 to 256 ice characters"));
    }
    Ok((ufrag, pwd))
}

/// `offer` as the peer would write it again after a restart: the new
/// credentials, and none of the candidates of before.
pub(crate) fn with_credentials(offer: &str, ufrag: &str, pwd: &str) -> String {
    let mut out = String::with_capacity(offer.len() + 64);
    for line in offer.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        let ending = line.get(text.len()..).unwrap_or_default();
        let written = text.trim_start();
        if written.starts_with("a=candidate:") || written == "a=end-of-candidates" {
            continue;
        }
        if written.starts_with("a=ice-ufrag:") {
            out.extend(["a=ice-ufrag:", ufrag, ending]);
        } else if written.starts_with("a=ice-pwd:") {
            out.extend(["a=ice-pwd:", pwd, ending]);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// The fragment of `answer` (RFC 8840): its credentials, and its candidates
/// under the line that carries them (the bundle's first).
pub(crate) fn answer_fragment(answer: &str) -> Option<IceRestart> {
    let value = |prefix: &str| answer.lines().find_map(|line| line.trim_end().strip_prefix(prefix));
    let ufrag = value("a=ice-ufrag:")?;
    let pwd = value("a=ice-pwd:")?;
    let mut fragment = String::new();
    if answer.lines().any(|line| line.trim_end() == "a=ice-lite") {
        fragment.push_str("a=ice-lite\r\n");
    }
    fragment.extend(["a=ice-options:trickle ice2\r\n", "a=ice-ufrag:", ufrag, "\r\na=ice-pwd:", pwd, "\r\n"]);
    if let Some(media) = answer.lines().find(|line| line.starts_with("m=")) {
        fragment.extend([media.trim_end(), "\r\n"]);
        if let Some(mid) = value("a=mid:") {
            fragment.extend(["a=mid:", mid, "\r\n"]);
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for line in answer.lines().map(str::trim_end).filter(|line| line.starts_with("a=candidate:")) {
        // str0m writes them under every bundled line or only the first.
        if !seen.contains(&line) {
            seen.push(line);
            fragment.extend([line, "\r\n"]);
        }
    }
    fragment.push_str("a=end-of-candidates\r\n");
    Some(IceRestart { fragment, ufrag: ufrag.to_owned() })
}

/// Answers `offer` again with the peer's new credentials and takes its
/// candidates. The session's `Rtc` goes on with new local credentials.
pub(crate) fn restart(
    rtc: &mut Rtc,
    offer: &str,
    ufrag: &str,
    pwd: &str,
    candidates: Vec<Candidate>,
) -> Result<IceRestart, ResourceError> {
    let refused = || ResourceError::BadFragment("the session's offer could not be answered again".into());
    let again = with_credentials(offer, ufrag, pwd);
    let offer = SdpOffer::from_sdp_string(&readable(&again)).map_err(|_| refused())?;
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|_| refused())?;
    for candidate in candidates {
        rtc.add_remote_candidate(candidate);
    }
    answer_fragment(&answer.to_sdp_string()).ok_or_else(refused)
}

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;
