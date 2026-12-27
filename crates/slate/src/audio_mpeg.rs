//! Silence of MPEG audio layers II and III (ISO/IEC 11172-3 and 13818-3): a
//! frame header and nothing else. A layer III frame whose side information is
//! all zero has no granule data (`part2_3_length` 0), a layer II frame whose
//! bit allocations are all zero has no sub-band samples; both decode to zero.
//! Layer I is not made. The bit rate is 128 kbit/s (64 for the low sampling
//! frequencies), the padding bit is 0, so every frame is the same bytes.

use bytes::Bytes;

/// RFC 2250: the RTP clock of MPEG audio is 90 kHz, not the sample rate.
pub const CLOCK_RATE: u32 = 90_000;

/// One frame of silence and the samples it stands for.
pub(crate) struct MpegFrame {
    pub bytes: Bytes,
    /// Samples per channel in the frame (1152, or 576 for layer III at a low rate).
    pub samples: u64,
}

/// The frame for `layer` (2 or 3) at `sample_rate` with `channels` (1 or 2),
/// `None` when the combination is not an MPEG audio one. `mpeg2` is the track's
/// own flag; the rate decides between MPEG-1, MPEG-2 and MPEG-2.5.
pub(crate) fn frame(layer: u8, mpeg2: bool, sample_rate: u32, channels: u16) -> Option<MpegFrame> {
    // (version bits, rate index, bit rate in kbit/s, bit rate index, samples, slot divisor numerator)
    let (version, rate_index, low) = match sample_rate {
        44_100 => (3u32, 0u32, false),
        48_000 => (3, 1, false),
        32_000 => (3, 2, false),
        22_050 => (2, 0, true),
        24_000 => (2, 1, true),
        16_000 => (2, 2, true),
        11_025 => (0, 0, true),
        12_000 => (0, 1, true),
        8_000 => (0, 2, true),
        _ => return None,
    };
    if low != mpeg2 && version != 0 {
        return None;
    }
    let (layer_bits, bit_rate_index, kbit) = match (layer, low) {
        (3, false) => (1u32, 9u32, 128u64),
        (2, false) => (2, 8, 128),
        (3 | 2, true) => (if layer == 3 { 1 } else { 2 }, 8, 64),
        _ => return None,
    };
    let mode = match channels {
        1 => 3u32,
        2 => 0,
        _ => return None,
    };
    // Layer III's low-frequency frames carry 576 samples, so half the bytes a second.
    let samples = if layer == 3 && low { 576u64 } else { 1152 };
    let length = (samples / 8 * kbit * 1000 / u64::from(sample_rate)) as usize;
    let header = 0xFFE0_0000u32
        | version << 19
        | layer_bits << 17
        | 1 << 16
        | bit_rate_index << 12
        | rate_index << 10
        | mode << 6;
    let mut bytes = vec![0u8; length];
    for (dst, src) in bytes.iter_mut().zip(header.to_be_bytes()) {
        *dst = src;
    }
    Some(MpegFrame { bytes: Bytes::from(bytes), samples })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_have_the_lengths_of_their_bit_rate() {
        let sizes = |layer, mpeg2, rate, channels| frame(layer, mpeg2, rate, channels).unwrap().bytes.len();
        assert_eq!(sizes(3, false, 44_100, 2), 417);
        assert_eq!(sizes(3, false, 48_000, 1), 384);
        assert_eq!(sizes(2, false, 32_000, 2), 576);
        assert_eq!(sizes(3, true, 24_000, 2), 192);
        assert_eq!(sizes(2, true, 16_000, 1), 576);
        assert_eq!(frame(3, false, 44_100, 2).unwrap().bytes[..4], [0xFF, 0xFB, 0x90, 0x00]);
        assert_eq!(frame(3, true, 22_050, 1).unwrap().bytes[..4], [0xFF, 0xF3, 0x80, 0xC0]);
    }

    #[test]
    fn what_is_not_mpeg_audio_is_none() {
        assert!(frame(1, false, 44_100, 2).is_none());
        assert!(frame(3, false, 44_100, 3).is_none());
        assert!(frame(3, false, 22_050, 2).is_none(), "a low rate with the MPEG-1 flag");
        assert!(frame(3, true, 44_100, 2).is_none());
        assert!(frame(3, false, 45_000, 2).is_none());
    }
}
