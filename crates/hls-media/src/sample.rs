//! What the reader does with a sample's bytes: the NAL length prefix rewritten
//! to the core's four bytes, the keyframe decided, the parameter sets that
//! travel in band found.

use bytes::{BufMut, Bytes, BytesMut};
use oxrtc_core::Codec;
use oxrtc_core::frame::{NalUnits, h264_nal_type, h265_nal_type, validate_avcc};

const NON_SYNC: u32 = 0x0001_0000;

/// What the NAL units of a video sample say.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Scan {
    /// A picture a decoder can start at.
    pub(crate) key: bool,
    pub(crate) vps: Option<Bytes>,
    pub(crate) sps: Option<Bytes>,
    pub(crate) pps: Option<Bytes>,
}

/// Reads the NAL units of a sample already in four-byte prefixes.
pub(crate) fn scan(avcc: &Bytes, codec: Codec) -> Scan {
    let mut out = Scan::default();
    for nal in NalUnits::new(avcc) {
        let own = || avcc.slice_ref(nal);
        match codec {
            Codec::H264 => match h264_nal_type(nal) {
                Some(5) => out.key = true,
                Some(7) if out.sps.is_none() => out.sps = Some(own()),
                Some(8) if out.pps.is_none() => out.pps = Some(own()),
                _ => {}
            },
            _ => match h265_nal_type(nal) {
                Some(16..=21) => out.key = true,
                Some(32) if out.vps.is_none() => out.vps = Some(own()),
                Some(33) if out.sps.is_none() => out.sps = Some(own()),
                Some(34) if out.pps.is_none() => out.pps = Some(own()),
                _ => {}
            },
        }
    }
    out
}

/// What the ISO sample flags settle about a picture: `None` when they leave it
/// open (no flags at all), as a track whose defaults were never written does.
pub(crate) fn flags_say_key(flags: u32) -> Option<bool> {
    if flags & NON_SYNC != 0 {
        return Some(false);
    }
    match (flags >> 24) & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Whether an audio sample is a sync sample: every one is, unless it says not.
pub(crate) fn audio_key(flags: u32) -> bool {
    flags & NON_SYNC == 0
}

/// `data` with the NAL length prefix of `length_size` bytes (1 to 4) replaced by
/// the core's four. Zero-length units (padding some packagers write) are
/// dropped. A sample already in four-byte prefixes with none is returned as it
/// is, not copied. The result passes [`validate_avcc`].
pub(crate) fn to_four_byte_prefixes(data: &Bytes, length_size: u8) -> Result<Bytes, &'static str> {
    if length_size == 4 && validate_avcc(data).is_ok() {
        return Ok(data.clone());
    }
    let size = usize::from(length_size);
    if !(1..=4).contains(&size) {
        return Err("a NAL length size outside 1 to 4");
    }
    let mut out = BytesMut::with_capacity(data.len().saturating_add(data.len() / 8 + 8));
    let mut rest: &[u8] = data;
    while !rest.is_empty() {
        let (prefix, tail) = rest.split_at_checked(size).ok_or("a NAL length that ends early")?;
        let len = prefix.iter().fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
        let (nal, after) = tail.split_at_checked(len).ok_or("a NAL unit longer than its sample")?;
        rest = after;
        if nal.is_empty() {
            continue;
        }
        out.put_u32(u32::try_from(nal.len()).map_err(|_| "a NAL unit over 4 GiB")?);
        out.put_slice(nal);
    }
    let out = out.freeze();
    validate_avcc(&out).map_err(|_| "no NAL unit in the sample")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal(kind: u8, len: usize) -> Vec<u8> {
        let mut v = vec![kind];
        v.extend(std::iter::repeat_n(0xAB, len - 1));
        v
    }

    fn prefixed(units: &[Vec<u8>], size: usize) -> Bytes {
        let mut out = Vec::new();
        for u in units {
            out.extend(&u32::try_from(u.len()).unwrap().to_be_bytes()[4 - size..]);
            out.extend(u);
        }
        Bytes::from(out)
    }

    #[test]
    fn every_prefix_size_becomes_four_bytes() {
        let units = vec![nal(0x67, 9), nal(0x68, 4), nal(0x65, 300)];
        for size in 1..=4 {
            if size == 1 && units.iter().any(|u| u.len() > 255) {
                continue;
            }
            let out = to_four_byte_prefixes(&prefixed(&units, size), u8::try_from(size).unwrap()).unwrap();
            assert_eq!(out, prefixed(&units, 4), "length size {size}");
        }
    }

    #[test]
    fn a_four_byte_sample_is_not_copied() {
        let data = prefixed(&[nal(0x65, 50)], 4);
        let out = to_four_byte_prefixes(&data, 4).unwrap();
        assert_eq!(out.as_ptr(), data.as_ptr());
    }

    #[test]
    fn empty_units_are_dropped_and_lies_refused() {
        let mut data = prefixed(&[nal(0x41, 5)], 4).to_vec();
        data.extend([0, 0, 0, 0]);
        assert_eq!(to_four_byte_prefixes(&Bytes::from(data), 4).unwrap(), prefixed(&[nal(0x41, 5)], 4));
        let mut lie = prefixed(&[nal(0x41, 5)], 2).to_vec();
        lie[1] = 40;
        assert!(to_four_byte_prefixes(&Bytes::from(lie), 2).is_err());
        assert!(to_four_byte_prefixes(&Bytes::from_static(&[0, 0]), 2).is_err());
        assert!(to_four_byte_prefixes(&Bytes::from_static(&[1, 2, 3]), 0).is_err());
        assert!(to_four_byte_prefixes(&Bytes::from_static(&[1, 2, 3]), 5).is_err());
    }

    #[test]
    fn flags_and_nal_types_decide_a_keyframe() {
        assert_eq!(flags_say_key(0x0200_0000), Some(true));
        assert_eq!(flags_say_key(0x0101_0000), Some(false));
        assert_eq!(flags_say_key(0x0001_0000), Some(false));
        assert_eq!(flags_say_key(0), None);
        assert!(audio_key(0) && audio_key(0x0200_0000) && !audio_key(NON_SYNC));
        let idr = prefixed(&[nal(0x67, 6), nal(0x68, 3), nal(0x65, 9)], 4);
        let found = scan(&idr, Codec::H264);
        assert!(found.key && found.sps.is_some() && found.pps.is_some() && found.vps.is_none());
        assert!(!scan(&prefixed(&[nal(0x41, 9)], 4), Codec::H264).key);
        let irap = prefixed(&[nal(32 << 1, 6), nal(33 << 1, 6), nal(34 << 1, 6), nal(19 << 1, 9)], 4);
        let found = scan(&irap, Codec::H265);
        assert!(found.key && found.vps.is_some() && found.sps.is_some() && found.pps.is_some());
    }
}
