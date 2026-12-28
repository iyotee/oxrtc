//! Harness of the fuzz target `ice_candidate_line` (F29 WP3) and of its
//! proptest twins: the peer's candidate lines and SDP through the admission
//! rule, against any signalling address.
//!
//! The input is `signalling NUL text`: the first part an address (anything
//! else is "unknown", treated as public), the rest read as one candidate
//! line, as a trickle message and as the lines of an SDP. The invariants are
//! written with the standard library's own address predicates, not with the
//! rule's classes, so a mistake in the classes shows.

use std::net::IpAddr;

use oxrtc_core::peer::MAX_CANDIDATES_PER_SESSION;

use super::admit::Admission;

/// What an admitted address must never be, whatever the option.
fn forbidden(ip: IpAddr) -> Option<&'static str> {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    };
    if ip.is_unspecified() {
        return Some("unspecified");
    }
    if ip.is_multicast() {
        return Some("multicast");
    }
    None
}

fn check_line(admission: &Admission, text: &str, signalling: Option<IpAddr>, any: bool) -> Result<(), String> {
    let Ok(()) = admission.check(text) else { return Ok(()) };
    let line = text.trim();
    let line = line.strip_prefix("a=").unwrap_or(line);
    let mut fields = line.strip_prefix("candidate:").unwrap_or("").split_ascii_whitespace();
    let (Some(address), Some(port)) = (fields.nth(4), fields.next()) else {
        return Err(format!("an admitted line with no address and port: {text:?}"));
    };
    if port.parse::<u16>().ok().is_none_or(|p| p == 0) {
        return Err(format!("an admitted port {port:?}"));
    }
    let ip: IpAddr = address.parse().map_err(|_| format!("an admitted name {address:?}"))?;
    if let Some(kind) = forbidden(ip) {
        return Err(format!("an admitted {kind} address {ip} (signalling {signalling:?}, any {any})"));
    }
    let unmapped = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    };
    let loopback_signalling = signalling.is_some_and(|s| match s {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(s, IpAddr::V4).is_loopback(),
        IpAddr::V4(_) => s.is_loopback(),
    });
    if !any && !loopback_signalling && unmapped.is_loopback() {
        return Err(format!("loopback {ip} admitted for a non-loopback signalling host"));
    }
    Ok(())
}

/// Any text through the rule, one line at a time, as a trickle message and
/// as the candidate lines of an SDP.
pub fn ice_candidate_line(data: &[u8]) -> Result<(), String> {
    let (head, tail) = match data.iter().position(|b| *b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (&[][..], data),
    };
    let signalling: Option<IpAddr> = String::from_utf8_lossy(head).trim().parse().ok();
    let text = String::from_utf8_lossy(tail);
    for any in [false, true] {
        let admission = Admission::new(signalling, any);
        for line in text.lines().take(200) {
            check_line(&admission, line, signalling, any)?;
        }
        // The SDP route: only `a=candidate:` lines may be dropped, nothing
        // else is touched, and what is kept passes the rule. The lines are
        // checked cut at `\r\n`, `\n` and a lone `\r`, and an SDP ended by
        // each of them is tried.
        for end in ["\r\n", "\n", "\r"] {
            let tail = format!("a=mid:0{end}");
            let sdp: String =
                text.lines().take(200).map(|l| format!("a=candidate:{l}{end}")).chain([tail.clone()]).collect();
            let kept = Admission::new(signalling, any).filter_sdp(&sdp);
            if !kept.ends_with(&tail) {
                return Err("a line that is not a candidate was dropped".into());
            }
            let fresh = Admission::new(signalling, any);
            let mut candidates = 0;
            for line in kept.split(['\r', '\n']).filter(|l| l.starts_with("a=candidate:")) {
                candidates += 1;
                if fresh.check(line) != Ok(()) {
                    return Err(format!("a refused candidate stayed in the SDP: {line:?}"));
                }
            }
            if candidates > MAX_CANDIDATES_PER_SESSION {
                return Err(format!("{candidates} candidates kept, the bound is {MAX_CANDIDATES_PER_SESSION}"));
            }
            if kept.len() > sdp.len() {
                return Err("the filtered SDP is longer than the SDP".into());
            }
        }
        // Candidates hidden behind a lone CR in another line.
        let hidden = format!("a=mid:0\r{}\r", text.replace(['\r', '\n'], " "));
        let kept = Admission::new(signalling, any).filter_sdp(&hidden);
        for line in kept.split(['\r', '\n']).filter(|l| l.starts_with("a=candidate:")) {
            if Admission::new(signalling, any).check(line) != Ok(()) {
                return Err(format!("a candidate behind a lone CR stayed: {line:?}"));
            }
        }
    }
    // The count: whatever is offered, never more than the bound is taken.
    let mut admission = Admission::new(signalling, true);
    let mut taken = 0;
    for _ in 0..MAX_CANDIDATES_PER_SESSION + 8 {
        if admission.admit(&text) == Ok(()) {
            taken += 1;
        } else if admission.check(&text).is_ok() && taken < MAX_CANDIDATES_PER_SESSION {
            return Err("an admissible line refused before the bound".into());
        }
    }
    if taken > MAX_CANDIDATES_PER_SESSION {
        return Err(format!("{taken} candidates taken"));
    }
    if taken >= MAX_CANDIDATES_PER_SESSION && admission.admit("candidate:1 1 UDP 1 93.184.216.34 5 typ host").is_ok() {
        return Err("the bound let one more through".into());
    }
    Ok(())
}
