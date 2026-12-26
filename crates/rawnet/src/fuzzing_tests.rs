//! The fuzz targets' harnesses on stable, over random bytes and over the
//! shapes the targets are seeded with.

use proptest::prelude::*;

use super::fuzzing;

const SDP: &str = "v=0\r\nc=IN IP4 239.1.2.3/16\r\na=source-filter: incl IN IP4 239.1.2.3 10.0.0.5\r\n\
m=video 5004 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 packetization-mode=1\r\n\
m=audio 5006 RTP/AVP 97\r\na=rtpmap:97 opus/48000/2\r\n";

proptest! {
    #[test]
    fn any_bytes_as_an_sdp_hold_the_bounds(bytes in proptest::collection::vec(any::<u8>(), 0..1500)) {
        prop_assert_eq!(fuzzing::sdp(&bytes), Ok(()));
    }

    #[test]
    fn a_real_sdp_with_a_byte_changed_holds_the_bounds(at in 0..SDP.len(), byte in any::<u8>()) {
        let mut bytes = SDP.as_bytes().to_vec();
        bytes[at] = byte;
        prop_assert_eq!(fuzzing::sdp(&bytes), Ok(()));
    }

    #[test]
    fn any_datagram_stream_holds_the_window(bytes in proptest::collection::vec(any::<u8>(), 0..4000)) {
        prop_assert_eq!(fuzzing::receiver(&bytes), Ok(()));
    }

    #[test]
    fn rtp_like_datagrams_in_any_order_hold_the_window(
        packets in proptest::collection::vec((0_u16..90, 0_u8..2, 0_u8..60, 0_u8..3), 0..300),
    ) {
        let mut bytes = Vec::new();
        for (seq, track, step, who) in packets {
            let mut packet = vec![0x80, 96 + track];
            packet.extend_from_slice(&seq.to_be_bytes());
            packet.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, u8::from(who == 0), 1, 2]);
            bytes.extend_from_slice(&[u8::try_from(packet.len()).unwrap_or(0), step, who]);
            bytes.extend_from_slice(&packet);
        }
        prop_assert_eq!(fuzzing::receiver(&bytes), Ok(()));
    }
}

proptest! {
    #[test]
    fn any_datagrams_hold_the_lock_the_queue_and_the_reader(bytes in proptest::collection::vec(any::<u8>(), 0..6000)) {
        prop_assert_eq!(fuzzing::udp_source(&bytes), Ok(()));
    }

    #[test]
    fn a_stream_cut_anywhere_gives_the_frames_of_the_whole(
        cuts in proptest::collection::vec(any::<u8>(), 3..120),
    ) {
        prop_assert_eq!(fuzzing::udp_source(&cuts), Ok(()));
    }
}

#[test]
fn the_seed_sdp_is_a_plan() {
    assert_eq!(fuzzing::sdp(SDP.as_bytes()), Ok(()));
}
