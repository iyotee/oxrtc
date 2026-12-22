//! What a pulled source says of itself when its stream is listed
//! ([`oxrtc_core::SourceDetail`], C-DETAIL): go2rtc's words where it has them
//! (`protocol` is the signalling and the transport of the media, `http+udp`
//! or `ws+udp`; `peer` is the selected pair's remote address), read from the
//! session's own counters and never from I/O. WH4 adds the richer fields
//! (candidate types, DTLS role, bitrate) beside these.

use oxrtc_core::{PeerStats, SourceDetail};

use super::dialect::Signalling;

/// The detail of a connected pull.
pub fn detail_of(signalling: Signalling, stats: &PeerStats) -> SourceDetail {
    let protocol = match stats.transport.as_deref() {
        Some(transport) => format!("{}+{transport}", signalling.as_str()),
        None => signalling.as_str().to_owned(),
    };
    SourceDetail {
        peer: stats.peer.clone(),
        protocol: Some(protocol),
        transport: stats.transport.clone(),
        packets: stats.packets,
        lost: stats.lost,
        control_packets: 0,
        jitter_us: stats.jitter_ms.saturating_mul(1000),
        udp: None,
        fallback: None,
    }
    .bounded()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go2rtcs_words_for_the_protocol_and_the_peer() {
        let stats = PeerStats {
            peer: Some("192.168.1.141:63884".to_owned()),
            transport: Some("udp".to_owned()),
            packets: 120,
            lost: 3,
            jitter_ms: 4,
            ..PeerStats::default()
        };
        let detail = detail_of(Signalling::Http, &stats);
        assert_eq!(detail.protocol.as_deref(), Some("http+udp"));
        assert_eq!(detail.peer.as_deref(), Some("192.168.1.141:63884"));
        assert_eq!((detail.packets, detail.lost, detail.jitter_us), (120, 3, 4000));
        assert_eq!(detail_of(Signalling::Ws, &stats).protocol.as_deref(), Some("ws+udp"));
    }

    #[test]
    fn a_pair_not_chosen_yet_names_only_the_signalling() {
        let detail = detail_of(Signalling::Ws, &PeerStats::default());
        assert_eq!(detail.protocol.as_deref(), Some("ws"));
        assert_eq!((detail.peer, detail.transport), (None, None));
    }
}
