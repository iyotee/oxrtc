//! What the tests of the three web video depacketizers share: RTP packets made
//! by hand and a depacketizer fed through the front the cameras use.

use std::num::NonZeroU32;

use oxrtc_core::Codec;

use crate::{Depacketized, DepacketizerSpec, TrackDepacketizer};

/// The cap the tests give the front.
pub(super) const CAP: usize = 1 << 20;

/// A depacketizer of `encoding` (`vp8`, `vp9`, `av1`) behind the front, with `cap` bytes per frame.
pub(super) fn track(encoding: &str, codec: Codec, cap: usize) -> TrackDepacketizer {
    let spec = DepacketizerSpec {
        media: "video".into(),
        encoding: encoding.into(),
        clock_rate: NonZeroU32::new(90_000).unwrap(),
        channels: None,
        fmtp: None,
    };
    TrackDepacketizer::new(spec, codec, cap).unwrap()
}

/// One RTP packet.
pub(super) fn rtp(seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x80, (u8::from(marker) << 7) | 96];
    packet.extend_from_slice(&seq.to_be_bytes());
    packet.extend_from_slice(&ts.to_be_bytes());
    packet.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
    packet.extend_from_slice(payload);
    packet
}

/// Feeds the packets in order; every frame that came out, and how many pushes failed.
pub(super) fn feed(d: &mut TrackDepacketizer, packets: &[Vec<u8>]) -> (Vec<Depacketized>, usize) {
    let mut out = Vec::new();
    let mut failures = 0;
    for packet in packets {
        if d.push(packet, &mut out).is_err() {
            failures += 1;
        }
    }
    (out, failures)
}

/// The frames of an IVF file of the corpus (`tests/data/web_video/es/<name>.ivf`),
/// as FFmpeg's libvpx and libaom wrote them.
pub(super) fn ivf(name: &str) -> Vec<Vec<u8>> {
    let path = format!("{}/tests/data/web_video/es/{name}.ivf", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let header = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let mut at = header;
    let mut frames = Vec::new();
    while at + 12 <= bytes.len() {
        let size = u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;
        frames.push(bytes[at + 12..at + 12 + size].to_vec());
        at += 12 + size;
    }
    frames
}
