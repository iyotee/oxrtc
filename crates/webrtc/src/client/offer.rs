//! The SDP side of a pulled session: what a config offers, what an SDP may
//! hold before str0m reads it, and the candidate lines of this side.

use std::net::{IpAddr, SocketAddr};

use oxrtc_core::peer::{MAX_CANDIDATES_PER_MESSAGE, MAX_SDP_BYTES};
use oxrtc_core::{Codec, PeerDirection, PeerError, PeerMedia};
use str0m::Candidate;
use str0m::media::{Direction, MediaKind as RtcKind};
use str0m::net::TcpType;

use super::codecs::{ACCEPTED, Role, config_for};
use super::frames::MAX_LINES;
use oxrtc_core::MediaKind;

/// Most `m=` lines of an SDP this session reads: a peer that lists more is a
/// peer making a table grow, not a camera.
pub(crate) const MAX_MEDIA_LINES: usize = MAX_LINES;

/// The bounds an SDP from the peer must meet before str0m parses it: its size
/// and its number of media lines (THREAT_MODEL: a peer's answer).
pub(crate) fn check_sdp(sdp: &str) -> Result<(), PeerError> {
    if sdp.len() > MAX_SDP_BYTES {
        return Err(PeerError::Protocol(format!("the SDP is {} bytes, the most is {MAX_SDP_BYTES}", sdp.len())));
    }
    let lines = sdp.lines().filter(|l| l.starts_with("m=")).count();
    if lines > MAX_MEDIA_LINES {
        return Err(PeerError::Protocol(format!("the SDP has {lines} media lines, the most is {MAX_MEDIA_LINES}")));
    }
    Ok(())
}

/// The codecs an offer for `media` lists, most preferred first, each once.
pub(crate) fn offered_codecs(media: &[PeerMedia]) -> Vec<Codec> {
    let mut codecs: Vec<Codec> = Vec::new();
    for codec in media.iter().flat_map(|m| m.codecs.iter()) {
        if !codecs.contains(codec) {
            codecs.push(*codec);
        }
    }
    codecs
}

/// The config of an offering session: exactly the codecs asked for.
pub(crate) fn offer_config(media: &[PeerMedia]) -> Result<str0m::RtcConfig, PeerError> {
    if media.is_empty() || media.len() > MAX_MEDIA_LINES {
        return Err(PeerError::Unsupported(format!("an offer of {} media lines", media.len())));
    }
    let codecs = offered_codecs(media);
    if codecs.iter().all(|c| super::codecs::rtc_codec(*c).is_none()) {
        return Err(PeerError::Unsupported("none of the codecs asked for can be received from a WebRTC peer".into()));
    }
    Ok(config_for(&codecs, Role::Offer))
}

/// The config of an answering session: whatever the core carries from a peer.
pub(crate) fn answer_config() -> str0m::RtcConfig {
    config_for(&ACCEPTED, Role::Answer)
}

/// str0m's kind of a media line; a data track has none (MPG7 gives it a data channel).
pub(crate) fn rtc_kind(kind: MediaKind) -> Option<RtcKind> {
    match kind {
        MediaKind::Video => Some(RtcKind::Video),
        MediaKind::Audio => Some(RtcKind::Audio),
        MediaKind::Data => None,
    }
}

pub(crate) fn rtc_direction(direction: PeerDirection) -> Direction {
    match direction {
        PeerDirection::RecvOnly => Direction::RecvOnly,
        PeerDirection::SendOnly => Direction::SendOnly,
        PeerDirection::SendRecv => Direction::SendRecv,
    }
}

/// A host candidate of this side as the line a peer's signalling carries.
pub(crate) fn host_line(addr: SocketAddr) -> Option<(Candidate, String)> {
    let candidate = Candidate::host(addr, "udp").ok()?;
    let line = candidate.to_sdp_string();
    Some((candidate, line.strip_prefix("a=").unwrap_or(&line).to_owned()))
}

/// An ICE-TCP active candidate of this side as a signalling line: port 9, as
/// RFC 6544 writes a candidate that only connects.
pub(crate) fn active_line(ip: IpAddr) -> Option<String> {
    let addr = SocketAddr::new(ip, 9);
    let candidate = Candidate::builder().tcp().host(addr).tcptype(TcpType::Active).build().ok()?;
    let line = candidate.to_sdp_string();
    Some(line.strip_prefix("a=").unwrap_or(&line).to_owned())
}

/// The candidate lines of one trickle message, within the message bound.
pub(crate) fn remote_lines(message: &str) -> Result<Vec<&str>, PeerError> {
    if message.len() > MAX_SDP_BYTES {
        return Err(PeerError::Protocol("a candidate message past its size bound".to_owned()));
    }
    let lines: Vec<&str> = message
        .lines()
        .map(|l| l.trim().trim_start_matches("a="))
        .filter(|l| !l.is_empty() && *l != "end-of-candidates")
        .collect();
    if lines.len() > MAX_CANDIDATES_PER_MESSAGE {
        return Err(PeerError::Protocol(format!(
            "{} candidates in one message, the most is {MAX_CANDIDATES_PER_MESSAGE}",
            lines.len()
        )));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_sdp_is_bounded_in_size_and_in_media_lines() {
        assert!(check_sdp("v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n").is_ok());
        assert!(check_sdp(&"a".repeat(MAX_SDP_BYTES + 1)).is_err());
        assert!(check_sdp(&"a".repeat(MAX_SDP_BYTES)).is_ok());
        let nine = "m=audio 9 RTP/AVP 0\r\n".repeat(MAX_MEDIA_LINES + 1);
        assert!(matches!(check_sdp(&nine), Err(PeerError::Protocol(_))));
        assert!(check_sdp(&"m=audio 9 RTP/AVP 0\r\n".repeat(MAX_MEDIA_LINES)).is_ok());
    }

    #[test]
    fn an_offer_lists_each_codec_once_in_the_order_asked() {
        let media = [
            PeerMedia::recv(MediaKind::Video, vec![Codec::H264, Codec::H265]),
            PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus, Codec::Pcma]),
            PeerMedia::recv(MediaKind::Audio, vec![Codec::Pcma, Codec::Pcmu]),
        ];
        assert_eq!(offered_codecs(&media), vec![Codec::H264, Codec::H265, Codec::Opus, Codec::Pcma, Codec::Pcmu]);
    }

    #[test]
    fn an_offer_for_nothing_or_for_codecs_nobody_sends_is_unsupported() {
        assert!(matches!(offer_config(&[]), Err(PeerError::Unsupported(_))));
        let jpeg = [PeerMedia::recv(MediaKind::Video, vec![Codec::Jpeg])];
        assert!(matches!(offer_config(&jpeg), Err(PeerError::Unsupported(_))));
    }

    #[test]
    fn a_trickle_message_is_cut_to_its_lines_and_bounded() {
        let line = "candidate:1 1 UDP 1 192.0.2.7 4000 typ host";
        assert_eq!(remote_lines(&format!("a={line}\r\na=end-of-candidates\r\n")).unwrap(), vec![line]);
        let many = vec![line; MAX_CANDIDATES_PER_MESSAGE + 1].join("\n");
        assert!(remote_lines(&many).is_err());
        assert!(remote_lines(&"x".repeat(MAX_SDP_BYTES + 1)).is_err());
    }

    #[test]
    fn a_tcp_active_line_names_port_9_and_its_type() {
        let line = active_line("192.0.2.1".parse().unwrap()).unwrap();
        assert!(line.starts_with("candidate:") && line.contains("192.0.2.1 9 typ host tcptype active"), "{line}");
    }

    #[test]
    fn a_host_candidate_line_has_no_attribute_prefix() {
        let (_, line) = host_line("192.0.2.1:5000".parse().unwrap()).unwrap();
        assert!(line.starts_with("candidate:") && line.contains("192.0.2.1 5000 typ host"), "{line}");
    }
}
