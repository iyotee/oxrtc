//! Continuity counters of copied packets (ISO/IEC 13818-1, 2.4.3.3): an
//! HLS segment that repeats the packets the next one starts with (oxrtc's
//! first keyframe alone, D47) has each PID's counters moved back by the
//! number of that PID's packets it repeats, so that a reader of both
//! segments in turn - FFmpeg's HLS demuxer reads them as one stream - finds
//! the counters running on, where the same counters twice read as lost
//! packets ("Packet corrupt").

use crate::PACKET_SIZE;

/// A copy of `packets` whose continuity counters end just before the
/// original's begin: each PID's counters less the number of that PID's
/// packets with a payload (only those count, 2.4.3.3). Bytes that are not
/// whole packets with their sync byte are copied as they are.
pub fn rewound(packets: &[u8]) -> Vec<u8> {
    let mut out = packets.to_vec();
    if !out.len().is_multiple_of(PACKET_SIZE) || out.chunks(PACKET_SIZE).any(|p| p.first() != Some(&0x47)) {
        return out;
    }
    // Packets with a payload, per PID (13 bits).
    let mut counts: Vec<(u16, u8)> = Vec::new();
    for packet in out.chunks(PACKET_SIZE) {
        let Some((pid, payload)) = header(packet) else { continue };
        if !payload {
            continue;
        }
        match counts.iter_mut().find(|(p, _)| *p == pid) {
            Some((_, n)) => *n = n.wrapping_add(1),
            None => counts.push((pid, 1)),
        }
    }
    for packet in out.chunks_mut(PACKET_SIZE) {
        let Some((pid, payload)) = header(packet) else { continue };
        let back = counts.iter().find(|(p, _)| *p == pid).map_or(0, |(_, n)| *n);
        if let (true, Some(byte)) = (payload, packet.get_mut(3)) {
            let counter = (*byte & 0x0F).wrapping_sub(back) & 0x0F;
            *byte = (*byte & 0xF0) | counter;
        }
    }
    out
}

/// A packet's PID and whether it carries a payload.
fn header(packet: &[u8]) -> Option<(u16, bool)> {
    let [_, high, low, control] = *packet.first_chunk::<4>()?;
    Some(((u16::from(high & 0x1F) << 8) | u16::from(low), control & 0x10 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pid: u16, counter: u8, payload: bool) -> Vec<u8> {
        let control = if payload { 0x10 } else { 0x20 };
        let mut p = vec![0x47, (pid >> 8) as u8 & 0x1F, pid as u8, control | counter];
        p.resize(PACKET_SIZE, 0xFF);
        p
    }

    #[test]
    fn each_pid_ends_just_before_the_original_begins() {
        let original: Vec<u8> =
            [packet(0, 3, true), packet(0x100, 14, true), packet(0x100, 15, true), packet(0x100, 0, true)].concat();
        let copy = rewound(&original);
        let counters: Vec<u8> = copy.chunks(PACKET_SIZE).map(|p| p[3] & 0x0F).collect();
        assert_eq!(counters, [2, 11, 12, 13], "PAT one back, the video's three");
        assert!(copy.chunks(PACKET_SIZE).zip(original.chunks(PACKET_SIZE)).all(|(a, b)| a[4..] == b[4..]));
    }

    #[test]
    fn a_packet_with_no_payload_keeps_its_counter_and_counts_for_nothing() {
        let original: Vec<u8> = [packet(0x100, 5, true), packet(0x100, 5, false), packet(0x100, 6, true)].concat();
        let copy = rewound(&original);
        let counters: Vec<u8> = copy.chunks(PACKET_SIZE).map(|p| p[3] & 0x0F).collect();
        assert_eq!(counters, [3, 5, 4]);
    }

    #[test]
    fn bytes_that_are_not_packets_are_copied_as_they_are() {
        assert_eq!(rewound(b"not packets"), b"not packets");
        let mut odd = packet(0x100, 1, true);
        odd[0] = 0x48;
        assert_eq!(rewound(&odd), odd);
    }

    #[test]
    fn the_copy_then_the_original_reads_as_one_stream() {
        use bytes::Bytes;
        use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};
        let h264 = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 {
            sps: Bytes::from_static(&[0x67, 1]),
            pps: Bytes::from_static(&[0x68, 2]),
        });
        let mut writer = crate::Writer::new(&[h264]).unwrap();
        let key = Bytes::from([&3u32.to_be_bytes()[..], &[0x65, 1, 1]].concat());
        let mut original = writer.tables().to_vec();
        original.extend_from_slice(&writer.push(0, &Frame::new(0, 0, true, key)).unwrap());
        let twice = [original.clone(), original.clone()].concat();
        assert!(crate::reader::read(&twice).is_err(), "the same counters twice read as lost packets");
        let both = [rewound(&original), original].concat();
        let read = crate::reader::read(&both).unwrap();
        assert_eq!(read.pes.len(), 2, "the keyframe twice, the counters running on");
    }

    proptest::proptest! {
        /// Any run of a writer's packets (tables, then pictures and sound
        /// frames of any size): its copy then itself read as one stream, and
        /// the copy differs from it in the counters alone.
        #[test]
        fn any_copy_then_its_original_reads_as_one_stream(
            frames in proptest::collection::vec((proptest::bool::ANY, 1usize..2000), 1..6),
        ) {
            use bytes::Bytes;
            use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};
            let h264 = TrackInfo::video(Codec::H264)
                .with_params(CodecParams::H264 { sps: Bytes::from_static(&[0x67, 1]), pps: Bytes::from_static(&[0x68, 2]) });
            let aac = TrackInfo::audio(Codec::Aac, 48_000, 2)
                .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x11, 0x90]) });
            let mut writer = crate::Writer::new(&[h264, aac]).unwrap();
            let mut original = writer.tables().to_vec();
            for (n, (picture, size)) in frames.iter().enumerate() {
                let at = n as i64 * 3600;
                let frame = if *picture {
                    let len = u32::try_from(*size).unwrap();
                    let mut nal = len.to_be_bytes().to_vec();
                    nal.push(if n == 0 { 0x65 } else { 0x41 });
                    nal.resize(4 + *size, 7);
                    (0, Frame::new(0, at, n == 0, Bytes::from(nal)))
                } else {
                    (1, Frame::new(1, at, true, Bytes::from(vec![0x21; *size])))
                };
                original.extend_from_slice(&writer.push(frame.0, &frame.1).unwrap());
            }
            let copy = rewound(&original);
            proptest::prop_assert_eq!(copy.len(), original.len());
            for (i, (a, b)) in copy.iter().zip(&original).enumerate() {
                if i % PACKET_SIZE != 3 {
                    proptest::prop_assert_eq!(a, b);
                }
            }
            proptest::prop_assert!(crate::reader::read(&[copy, original].concat()).is_ok());
        }
    }
}
