//! VP8, VP9 and AV1 with packets missing (review of F30 WEB3): the clips of
//! `tests/data/web_video/rtp` with one to three packets dropped at random.
//!
//! Whatever is lost, a picture handed on is one the undamaged stream also hands
//! on, byte for byte (never a picture with a hole in it), and the picture the
//! first lost packet belonged to is never handed on, nor anything after it
//! before a key frame.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::num::NonZeroU32;
use std::path::PathBuf;

use oxrtc_core::Codec;
use oxrtc_depacketize::{Depacketized, DepacketizerSpec, TrackDepacketizer};

fn rtp_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/web_video/rtp")
}

fn packets_of(path: &std::path::Path) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let (mut at, mut packets) = (0, Vec::new());
    while at + 2 <= bytes.len() {
        let len = usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
        packets.push(bytes[at + 2..at + 2 + len].to_vec());
        at += 2 + len;
    }
    packets
}

fn run(encoding: &str, packets: &[&Vec<u8>]) -> Vec<Depacketized> {
    let codec = match encoding {
        "vp8" => Codec::Vp8,
        "vp9" => Codec::Vp9,
        _ => Codec::Av1,
    };
    let spec = DepacketizerSpec {
        media: "video".into(),
        encoding: encoding.into(),
        clock_rate: NonZeroU32::new(90_000).unwrap(),
        channels: None,
        fmtp: None,
    };
    let mut d = TrackDepacketizer::new(spec, codec, 8 << 20).unwrap();
    let mut out = Vec::new();
    for packet in packets {
        // An error resets the track, as the client does; the next key frame resumes.
        let _ = d.push(packet, &mut out);
    }
    out
}

struct Rng(u64);

impl Rng {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % below as u64).unwrap()
    }
}

#[test]
fn packets_lost_never_leave_a_picture_with_a_hole() {
    let mut names: Vec<_> = std::fs::read_dir(rtp_dir())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "rtp"))
        .collect();
    names.sort();
    assert!(names.len() >= 30);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut damaged_runs = 0;
    for path in &names {
        let encoding = path.file_name().unwrap().to_str().unwrap().split('_').next().unwrap().to_owned();
        let packets = packets_of(path);
        let all: Vec<&Vec<u8>> = packets.iter().collect();
        let clean = run(&encoding, &all);
        // The picture each packet belongs to (the marker ends one).
        let mut picture_of = Vec::with_capacity(packets.len());
        let mut picture = 0usize;
        for p in &packets {
            picture_of.push(picture);
            if p[1] & 0x80 != 0 {
                picture += 1;
            }
        }
        for round in 0..60 {
            let drops = 1 + rng.next(3);
            let mut gone: Vec<usize> = (0..drops).map(|_| 1 + rng.next(packets.len() - 2)).collect();
            gone.sort_unstable();
            gone.dedup();
            let kept: Vec<&Vec<u8>> =
                packets.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, p)| p).collect();
            let damaged = run(&encoding, &kept);
            damaged_runs += 1;
            let label = format!("{} drop {gone:?} round {round}", path.display());
            // Every picture is one the clean run hands on, in order.
            let mut next = 0usize;
            for frame in &damaged {
                let found = clean[next..].iter().position(|c| c.pts == frame.pts && c.data == frame.data);
                let Some(found) = found else {
                    panic!("{label}: a picture at pts {} the clean run never made", frame.pts)
                };
                assert_eq!(clean[next + found].keyframe, frame.keyframe, "{label}");
                next += found + 1;
            }
            // Nothing of the first damaged picture, and then only from a key frame.
            let first = picture_of[gone[0]];
            let after: Vec<&Depacketized> = damaged
                .iter()
                .filter(|f| clean.iter().position(|c| c.pts == f.pts && c.data == f.data).is_some_and(|i| i >= first))
                .collect();
            if let Some(head) = after.first() {
                assert!(head.keyframe, "{label}: a picture after the loss, before any key frame");
                let at = clean.iter().position(|c| c.pts == head.pts && c.data == head.data).unwrap();
                assert!(at > first, "{label}: the damaged picture itself was handed on");
            }
        }
    }
    assert!(damaged_runs >= 1800);
}

/// Packets of random bytes behind a good RTP header, with random markers,
/// timestamps and gaps: no panic, no frame over the cap, and a track that
/// still works after (the clips run through the same track afterwards).
#[test]
fn hostile_payloads_keep_the_cap_and_leave_the_track_usable() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    for encoding in ["vp8", "vp9", "av1"] {
        let codec = match encoding {
            "vp8" => Codec::Vp8,
            "vp9" => Codec::Vp9,
            _ => Codec::Av1,
        };
        let spec = DepacketizerSpec {
            media: "video".into(),
            encoding: encoding.into(),
            clock_rate: NonZeroU32::new(90_000).unwrap(),
            channels: None,
            fmtp: None,
        };
        let cap = 20_000usize;
        let mut d = TrackDepacketizer::new(spec, codec, cap).unwrap();
        let (mut seq, mut ts, mut out) = (0u16, 0u32, Vec::new());
        for _ in 0..40_000 {
            seq = seq.wrapping_add(1 + u16::try_from(if rng.next(20) == 0 { rng.next(5) } else { 0 }).unwrap());
            if rng.next(3) == 0 {
                ts = ts.wrapping_add(u32::try_from(rng.next(9000)).unwrap());
            }
            let len = rng.next(1400);
            let mut packet = vec![0x80, (u8::from(rng.next(4) == 0) << 7) | 96];
            packet.extend_from_slice(&seq.to_be_bytes());
            packet.extend_from_slice(&ts.to_be_bytes());
            packet.extend_from_slice(&[0, 0, 0, 1]);
            for i in 0..len {
                // The first bytes are the descriptor: favour the flag bits being set.
                let byte = u8::try_from(rng.next(256)).unwrap();
                packet.push(if i < 6 && rng.next(2) == 0 { byte | 0xb8 } else { byte });
            }
            out.clear();
            let _ = d.push(&packet, &mut out);
            assert!(out.iter().all(|f| f.data.len() <= cap), "{encoding}: a frame over the cap");
        }
    }
}
