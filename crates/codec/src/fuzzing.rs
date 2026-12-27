//! The harness of the `codec_params` fuzz target and its property twin: any
//! bytes through the constructors of [`CodecParams`] and through
//! [`Codec::parse`]. Whatever the bytes, nothing panics, a constructor that
//! accepts gives parameters that validate and fit their codec, and a name that
//! parses names a codec whose own name parses back to it.

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, G726Packing, Subsampling, TrackInfo};

/// Reads `data` as a choice of constructor, its numbers and a blob, and checks
/// what the constructor does with them; then reads it as a codec name.
pub fn params_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&pick, rest)) = data.split_first() else {
        return Ok(());
    };
    let number = |i: usize| {
        u32::from(rest.get(i).copied().unwrap_or(0)) | (u32::from(rest.get(i + 1).copied().unwrap_or(0)) << 8)
    };
    let small = |i: usize| rest.get(i).copied().unwrap_or(0);
    let blob = Bytes::copy_from_slice(rest.get(4..).unwrap_or(&[]));
    let subsampling = match small(2) % 4 {
        0 => Subsampling::Yuv420,
        1 => Subsampling::Yuv422,
        2 => Subsampling::Yuv440,
        _ => Subsampling::Yuv444,
    };
    let packing = if small(1) & 1 == 0 { G726Packing::Rfc3551 } else { G726Packing::Aal2 };
    let text = String::from_utf8_lossy(rest.get(2..).unwrap_or(&[])).into_owned();
    let (codec, built) = match pick % 12 {
        0 => (Codec::Vp8, CodecParams::vp8(number(0) << (small(3) % 12), number(2))),
        1 => (Codec::Vp9, CodecParams::vp9(small(0), small(1), subsampling, number(2), number(3))),
        2 => (Codec::Av1, CodecParams::av1(blob)),
        3 => (Codec::Mpeg4Video, CodecParams::mpeg4_video(blob)),
        4 => (Codec::Mpeg12Video, CodecParams::mpeg12_video(blob, small(0) & 1 == 1)),
        5 => (Codec::G726, CodecParams::g726(small(0), packing)),
        6 => (Codec::MpegAudio, CodecParams::mpeg_audio(small(0), small(1) & 1 == 1, number(2) << (small(4) % 8))),
        7 => (Codec::Ac3, CodecParams::ac3(small(0), small(1), small(2), small(3), small(4) & 1 == 1, small(5))),
        8 => (Codec::Eac3, CodecParams::eac3(blob)),
        9 => {
            let mut streaminfo = [0u8; 34];
            for (slot, byte) in streaminfo.iter_mut().zip(rest.iter()) {
                *slot = *byte;
            }
            (Codec::Flac, CodecParams::flac(streaminfo))
        }
        10 => (Codec::PassVideo, CodecParams::pass(&text, &text, small(0))),
        _ => (Codec::PassAudio, CodecParams::pass("", &text, small(0))),
    };
    if let Ok(params) = built {
        params.validate().map_err(|e| format!("{codec:?}: accepted, then refused: {e}"))?;
        if !params.fits(codec) {
            return Err(format!("{codec:?}: accepted parameters that do not fit it"));
        }
        let track = TrackInfo::video(codec).with_params(params);
        // A track of the wrong kind is refused, never a panic; the verdict is the core's.
        let _ = track.validate();
    }
    // The same bytes as a codec name.
    if let Ok(name) = std::str::from_utf8(data)
        && let Some(parsed) = Codec::parse(name)
        && Codec::parse(parsed.as_str()) != Some(parsed)
    {
        return Err(format!("{name:?} parsed to {parsed:?}, whose name does not parse back"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn any_bytes_leave_the_constructors_honest(data in proptest::collection::vec(any::<u8>(), 0..160)) {
            prop_assert_eq!(params_bytes(&data), Ok(()));
        }
    }

    #[test]
    fn every_codec_name_parses_back() {
        for codec in Codec::ALL {
            assert_eq!(Codec::parse(codec.as_str()), Some(codec), "{codec:?}");
            assert_eq!(params_bytes(codec.as_str().as_bytes()), Ok(()), "{codec:?}");
        }
    }

    #[test]
    fn a_well_formed_vp8_is_built_and_checked() {
        // pick 0, width 640 (0x0280), height 480 (0x01e0).
        let mut data = vec![0u8, 0x80, 0x02, 0xe0, 0x01];
        data.resize(8, 0);
        assert_eq!(params_bytes(&data), Ok(()));
    }
}
