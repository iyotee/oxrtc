//! The two rewrites the microphone's line needs, in the SDP's text.
//!
//! str0m (0.25) keeps one codec list for the whole session and answers every
//! line with what its list shares with the line's own: a line cannot be
//! refused by choice, and a line is answered with every codec both sides
//! know, where this server wants the browser's microphone to send ONE codec
//! (the one it can pass to the speaker, or turn into the speaker's). Both are
//! done in the text, as [`crate::msid`] does for the stream ids: the offer
//! before str0m reads it, the answer before it is sent.

use oxrtc_core::Codec;

/// The position of the line of `lines` that cannot be refused by its port: the
/// one whose media id is the offer's `BUNDLE` tag (the group's first, RFC 9143)
/// while another line of the group is kept. Refusing it takes the transport
/// from under the others: Edge 158 refuses such an answer ("Failed to setup
/// RTCP mux"), and go2rtc's page offers its microphone first.
pub(crate) fn held_tag(sdp: &str, lines: &[usize]) -> Option<usize> {
    let session = sdp.split_inclusive('\n').take_while(|line| !line.starts_with("m="));
    let group: Vec<&str> = session
        .filter_map(|line| line.trim_end().strip_prefix("a=group:BUNDLE"))
        .flat_map(str::split_whitespace)
        .collect();
    let (tag, others) = group.split_first()?;
    let refused: Vec<&str> = sections(sdp)
        .enumerate()
        .filter(|(index, _)| lines.contains(index))
        .filter_map(|(_, section)| mid_of(section))
        .collect();
    if others.iter().all(|mid| refused.contains(mid)) {
        return None;
    }
    lines.iter().copied().find(|line| sections(sdp).nth(*line).and_then(mid_of) == Some(*tag))
}

/// `sdp` with the media lines at positions `lines` refused: their port is 0
/// and their media id is out of the `BUNDLE` group (RFC 8843: a line with port
/// 0 in a bundle is a bundled line, not a refused one), which is how str0m
/// reads a rejected line and answers it with port 0 too. The line that tags
/// the bundle ([`held_tag`]) keeps its port and its place and is made
/// `a=inactive` instead: nothing is sent on it either way. Every other byte,
/// every line ending, is kept; positions that name no line change nothing.
pub(crate) fn refuse_lines(sdp: &str, lines: &[usize]) -> String {
    if lines.is_empty() {
        return sdp.to_owned();
    }
    let held = held_tag(sdp, lines);
    let refused_mids: Vec<&str> = sections(sdp)
        .enumerate()
        .filter(|(index, _)| lines.contains(index) && held != Some(*index))
        .filter_map(|(_, section)| mid_of(section))
        .collect();
    let mut out = String::with_capacity(sdp.len());
    let mut position: Option<usize> = None;
    for line in sdp.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        let ending = line.get(text.len()..).unwrap_or_default();
        if text.starts_with("m=") {
            position = Some(position.map_or(0, |n| n + 1));
            if held.is_some() && position == held {
                out.push_str(line);
                continue;
            }
            if position.is_some_and(|n| lines.contains(&n)) {
                out.push_str(&port_zero(text));
                out.push_str(ending);
                continue;
            }
        } else if held.is_some() && position == held {
            // The direction goes where the section's mid is: an `a=` line
            // before the `c=` is not read, and every held line has a mid.
            if matches!(text, "a=sendonly" | "a=sendrecv" | "a=recvonly" | "a=inactive") {
                continue;
            }
            if text.starts_with("a=mid:") {
                let ending = if ending.is_empty() { "\r\n" } else { ending };
                out.push_str(text);
                out.push_str(ending);
                out.push_str("a=inactive");
                out.push_str(ending);
                continue;
            }
        } else if let Some(group) = text.strip_prefix("a=group:BUNDLE")
            && position.is_none()
        {
            let kept: Vec<&str> = group.split_whitespace().filter(|mid| !refused_mids.contains(mid)).collect();
            if kept.is_empty() {
                continue;
            }
            out.push_str("a=group:BUNDLE ");
            out.push_str(&kept.join(" "));
            out.push_str(ending);
            continue;
        }
        out.push_str(text);
        out.push_str(ending);
    }
    out
}

/// `m=audio 9 PROTO ...` with its port written 0.
fn port_zero(line: &str) -> String {
    let mut parts = line.splitn(3, ' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(media), Some(_), Some(rest)) => format!("{media} 0 {rest}"),
        _ => line.to_owned(),
    }
}

/// The answer's media line `mid` listing `codec` alone: the `m=` line's list
/// and the `rtpmap`, `fmtp` and `rtcp-fb` lines of every other type are
/// dropped. An answer with no such line, or whose line does not list `codec`,
/// is returned as it is.
pub(crate) fn only_codec(answer: &str, mid: &str, codec: Codec) -> String {
    let name = match codec {
        Codec::Opus => "opus",
        Codec::Pcma => "pcma",
        Codec::Pcmu => "pcmu",
        _ => return answer.to_owned(),
    };
    let Some(target) = sections(answer).position(|section| mid_of(section) == Some(mid)) else {
        return answer.to_owned();
    };
    let wanted = sections(answer).nth(target).and_then(|section| {
        section.lines().find_map(|line| {
            let rest = line.trim_end().strip_prefix("a=rtpmap:")?;
            let (pt, map) = rest.split_once(' ')?;
            let first = map.split('/').next()?;
            first.eq_ignore_ascii_case(name).then(|| pt.to_owned())
        })
    });
    let Some(wanted) = wanted else { return answer.to_owned() };
    let mut out = String::with_capacity(answer.len());
    let mut position: Option<usize> = None;
    for line in answer.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        let ending = line.get(text.len()..).unwrap_or_default();
        if text.starts_with("m=") {
            position = Some(position.map_or(0, |n| n + 1));
        }
        if position == Some(target) {
            if text.starts_with("m=") {
                let head: Vec<&str> = text.split_whitespace().take(3).collect();
                out.push_str(&head.join(" "));
                out.push(' ');
                out.push_str(&wanted);
                out.push_str(ending);
                continue;
            }
            if let Some(other) = payload_of(text)
                && other != wanted
            {
                continue;
            }
        }
        out.push_str(text);
        out.push_str(ending);
    }
    out
}

/// The answer without the stream ids on its media line `mid`: its `a=msid:` and
/// the `msid:` attribute of its `a=ssrc:` lines. A line the server only
/// receives on names no stream: str0m copies the ids of the offer's line, and
/// [`crate::msid::one_stream`] then gives them the session's stream, which
/// would put a microphone on the viewer's `MediaStream`.
pub(crate) fn without_msid(answer: &str, mid: &str) -> String {
    let Some(target) = sections(answer).position(|section| mid_of(section) == Some(mid)) else {
        return answer.to_owned();
    };
    let mut out = String::with_capacity(answer.len());
    let mut position: Option<usize> = None;
    for line in answer.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        if text.starts_with("m=") {
            position = Some(position.map_or(0, |n| n + 1));
        }
        let names_a_stream = text.starts_with("a=msid:")
            || text
                .strip_prefix("a=ssrc:")
                .and_then(|r| r.split_once(' '))
                .is_some_and(|(_, a)| a.starts_with("msid:"));
        if position == Some(target) && names_a_stream {
            continue;
        }
        out.push_str(line);
    }
    out
}

/// The payload type an `a=rtpmap:`, `a=fmtp:` or `a=rtcp-fb:` line is about.
fn payload_of(line: &str) -> Option<&str> {
    let rest = ["a=rtpmap:", "a=fmtp:", "a=rtcp-fb:"].iter().find_map(|prefix| line.strip_prefix(prefix))?;
    let pt = rest.split_whitespace().next()?;
    (pt != "*").then_some(pt)
}

/// The media sections of an SDP, each from its `m=` line to the next.
fn sections(sdp: &str) -> impl Iterator<Item = &str> {
    let mut starts: Vec<usize> = Vec::new();
    let mut at = 0;
    for line in sdp.split_inclusive('\n') {
        if line.starts_with("m=") {
            starts.push(at);
        }
        at += line.len();
    }
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain(std::iter::once(sdp.len())).collect();
    starts.into_iter().zip(ends).filter_map(move |(from, to)| sdp.get(from..to))
}

/// The `a=mid:` of a section.
fn mid_of(section: &str) -> Option<&str> {
    section.lines().find_map(|line| line.trim_end().strip_prefix("a=mid:"))
}

#[cfg(test)]
#[path = "mic_sdp_tests.rs"]
mod tests;
