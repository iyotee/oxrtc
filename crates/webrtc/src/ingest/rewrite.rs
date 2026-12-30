//! The offer as it is handed to str0m: the lines this server refuses written
//! as refused, and every line that sends written as sending only, so that the
//! answer receives and nothing else.
//!
//! str0m answers the direction a line has the other way round, and a line
//! that sends and receives (`a=sendrecv`, or no direction at all, which SDP
//! reads as the same) would be answered `sendrecv`: a publisher that gets a
//! `sendrecv` answer may start expecting media back. oxrtc sends none on a
//! publisher's session, so the answer says `recvonly` (MediaMTX does too).

use crate::mic_sdp::refuse_lines;

/// `sdp` with the media lines at positions `refused` refused and the others'
/// direction `sendonly` where it was `sendrecv` or not written.
pub(crate) fn for_str0m(sdp: &str, refused: &[usize]) -> String {
    let refused_written = refuse_lines(sdp, refused);
    let lines: Vec<&str> = refused_written.split_inclusive('\n').collect();
    let starts: Vec<usize> =
        lines.iter().enumerate().filter(|(_, line)| line.trim_end().starts_with("m=")).map(|(at, _)| at).collect();
    let mut out = String::with_capacity(refused_written.len() + 32);
    for (at, line) in lines.iter().enumerate() {
        let text = line.trim_end_matches(['\r', '\n']);
        let ending = line.get(text.len()..).unwrap_or_default();
        if text == "a=sendrecv" {
            out.push_str("a=sendonly");
            out.push_str(if ending.is_empty() { "\r\n" } else { ending });
            continue;
        }
        out.push_str(line);
        // The last line of a section that wrote no direction gains one.
        let section = starts.iter().rposition(|start| *start <= at);
        let Some(first) = section.and_then(|n| starts.get(n)).copied() else { continue };
        let end = starts.iter().find(|start| **start > first).copied().unwrap_or(lines.len());
        if at + 1 == end && !lines.get(first..end).unwrap_or_default().iter().any(|l| is_direction(l)) {
            if ending.is_empty() {
                out.push_str("\r\n");
            }
            out.push_str("a=sendonly\r\n");
        }
    }
    out
}

/// `answer` with a data channel's line refused (port 0, out of the bundle):
/// nothing here reads one, and str0m answers it accepted whatever the offer it
/// is handed says. One that comes first is left accepted: str0m writes the
/// candidates under the first line, and a client reads none under a refused one.
pub(crate) fn refuse_data(answer: &str) -> String {
    let data: Vec<usize> = answer
        .lines()
        .filter(|line| line.starts_with("m="))
        .enumerate()
        .filter(|(at, line)| *at > 0 && line.starts_with("m=application "))
        .map(|(at, _)| at)
        .collect();
    refuse_lines(answer, &data)
}

/// `answer` with `b=AS:<kbps>` in each picture's section that has no bandwidth line, so that
/// a browser or a camera that honours the remote description's ceiling sends no more than the
/// server takes (`webrtc.publish_max_mbps`: what is over it is dropped, and a publisher that
/// stays over it is cut). MediaMTX writes `b=TIAS` from its own page's `videoBitrate`; go2rtc
/// writes none. `mbps` 0 is no cap and no line.
pub(crate) fn cap_video(answer: &str, mbps: u32) -> String {
    if mbps == 0 {
        return answer.to_owned();
    }
    let line = format!("b=AS:{}", u64::from(mbps) * 1000);
    let mut out = String::with_capacity(answer.len() + 24 * 8);
    let (mut video, mut has_bandwidth) = (false, false);
    let lines: Vec<&str> = answer.split_inclusive('\n').collect();
    for (at, text) in lines.iter().enumerate() {
        let bare = text.trim_end_matches(['\r', '\n']);
        if bare.starts_with("m=") {
            video = bare.starts_with("m=video ");
            has_bandwidth = false;
        }
        if video && bare.starts_with("b=") {
            has_bandwidth = true;
        }
        let ending = text.get(bare.len()..).unwrap_or_default();
        out.push_str(text);
        if video && !has_bandwidth && bare.starts_with("c=") {
            // After the connection line, where RFC 8866 puts it; the section's next lines are `a=`.
            let next_is_bandwidth = lines.get(at + 1).is_some_and(|next| next.starts_with("b="));
            if !next_is_bandwidth {
                if ending.is_empty() {
                    out.push_str("\r\n");
                }
                out.push_str(&line);
                out.push_str(if ending.is_empty() { "\r\n" } else { ending });
            }
        }
    }
    out
}

fn is_direction(line: &str) -> bool {
    matches!(line.trim_end(), "a=sendrecv" | "a=sendonly" | "a=recvonly" | "a=inactive")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "v=0\r\ns=-\r\nt=0 0\r\n";

    #[test]
    fn sendrecv_becomes_sendonly_and_a_missing_direction_is_written() {
        let sdp = format!("{HEAD}m=audio 9 RTP/AVP 0\r\na=mid:0\r\na=sendrecv\r\nm=video 9 RTP/AVP 96\r\na=mid:1\r\n");
        let out = for_str0m(&sdp, &[]);
        assert_eq!(
            out,
            format!(
                "{HEAD}m=audio 9 RTP/AVP 0\r\na=mid:0\r\na=sendonly\r\nm=video 9 RTP/AVP 96\r\na=mid:1\r\na=sendonly\r\n"
            )
        );
    }

    #[test]
    fn the_other_directions_and_the_line_endings_are_kept() {
        for direction in ["a=recvonly", "a=inactive", "a=sendonly"] {
            let sdp = format!("{HEAD}m=audio 9 RTP/AVP 0\n{direction}\n");
            assert_eq!(for_str0m(&sdp, &[]), sdp, "{direction}");
        }
    }

    #[test]
    fn a_section_that_ends_the_text_without_a_newline_gets_its_direction_on_a_new_line() {
        let sdp = format!("{HEAD}m=audio 9 RTP/AVP 0\r\na=mid:0");
        assert_eq!(for_str0m(&sdp, &[]), format!("{HEAD}m=audio 9 RTP/AVP 0\r\na=mid:0\r\na=sendonly\r\n"));
    }

    #[test]
    fn the_picture_sections_gain_the_ceiling_after_their_connection_line_and_sound_does_not() {
        let sdp = format!(
            "{HEAD}m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=mid:0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\nc=IN IP4 0.0.0.0\r\na=mid:1\r\n"
        );
        let out = cap_video(&sdp, 60);
        assert_eq!(out.matches("b=AS:60000").count(), 1, "{out}");
        assert!(out.contains("m=video 9 UDP/TLS/RTP/SAVPF 96\r\nc=IN IP4 0.0.0.0\r\nb=AS:60000\r\na=mid:1"), "{out}");
        assert_eq!(cap_video(&sdp, 0), sdp, "no cap, no line");
    }

    #[test]
    fn a_bandwidth_line_that_is_there_stays_alone() {
        let sdp = format!("{HEAD}m=video 9 RTP/AVP 96\r\nc=IN IP4 0.0.0.0\r\nb=AS:500\r\na=mid:1\r\n");
        assert_eq!(cap_video(&sdp, 60), sdp);
    }

    #[test]
    fn refused_lines_are_written_refused_too() {
        let sdp = format!("{HEAD}m=audio 9 RTP/AVP 0\r\na=mid:0\r\na=recvonly\r\n");
        assert!(for_str0m(&sdp, &[0]).contains("m=audio 0 RTP/AVP 0"));
    }
}
