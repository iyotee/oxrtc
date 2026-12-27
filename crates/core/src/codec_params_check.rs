//! The checks behind [`CodecParams::validate`] and the constructors: what each
//! codec's out-of-band configuration may hold.

use bytes::Bytes;

use crate::codec_params::{
    CodecParams, MAX_CONFIG_BYTES, MAX_DIMENSION, MAX_PASS_ENCODING, MAX_PASS_FMTP, ParamsError, Subsampling,
};

fn range(field: &'static str, value: u64, min: u64, max: u64) -> Result<(), ParamsError> {
    if (min..=max).contains(&value) { Ok(()) } else { Err(ParamsError::OutOfRange { field, value, min, max }) }
}

fn blob(field: &'static str, bytes: &Bytes, max: usize) -> Result<(), ParamsError> {
    if bytes.is_empty() {
        Err(ParamsError::Empty { field })
    } else if bytes.len() > max {
        Err(ParamsError::TooLong { field, len: bytes.len(), max })
    } else {
        Ok(())
    }
}

fn start_code(field: &'static str, bytes: &Bytes, code: &[u8]) -> Result<(), ParamsError> {
    if bytes.starts_with(code) {
        Ok(())
    } else {
        Err(ParamsError::Invalid { field, why: "does not start with its start code" })
    }
}

impl CodecParams {
    /// Checks the fields against what the codec allows. The H.264, H.265 and AAC
    /// variants are the parsers' own and are not looked into here.
    pub fn validate(&self) -> Result<(), ParamsError> {
        match self {
            Self::None | Self::H264 { .. } | Self::H265 { .. } | Self::Aac { .. } => Ok(()),
            Self::Vp8 { width, height } => size(*width, *height),
            Self::Vp9 { profile, bit_depth, subsampling, width, height } => {
                size(*width, *height)?;
                vp9(*profile, *bit_depth, *subsampling)
            }
            Self::Av1 { sequence_header } => {
                blob("sequence_header", sequence_header, MAX_CONFIG_BYTES)?;
                match sequence_header.first() {
                    // forbidden bit 0, obu_type 1 (OBU_SEQUENCE_HEADER).
                    Some(&header) if header & 0x80 == 0 && (header >> 3) & 0x0F == 1 => Ok(()),
                    _ => Err(ParamsError::Invalid { field: "sequence_header", why: "not a sequence header OBU" }),
                }
            }
            Self::Mpeg4Video { config } => {
                blob("config", config, MAX_CONFIG_BYTES)?;
                start_code("config", config, &[0, 0, 1])
            }
            Self::Mpeg12Video { sequence_header, .. } => {
                blob("sequence_header", sequence_header, MAX_CONFIG_BYTES)?;
                start_code("sequence_header", sequence_header, &[0, 0, 1, 0xB3])
            }
            Self::G726 { bits, .. } => range("bits", u64::from(*bits), 2, 5),
            Self::MpegAudio { layer, mpeg2, sample_rate } => {
                range("layer", u64::from(*layer), 1, 3)?;
                let rates: &[u32] =
                    if *mpeg2 { &[16_000, 22_050, 24_000, 8_000, 11_025, 12_000] } else { &[32_000, 44_100, 48_000] };
                if rates.contains(sample_rate) {
                    Ok(())
                } else {
                    Err(ParamsError::Invalid { field: "sample_rate", why: "not a rate of this MPEG version" })
                }
            }
            Self::Ac3 { fscod, bsid, bsmod, acmod, bit_rate_code, .. } => {
                range("fscod", u64::from(*fscod), 0, 2)?;
                range("bsid", u64::from(*bsid), 0, 8)?;
                range("bsmod", u64::from(*bsmod), 0, 7)?;
                range("acmod", u64::from(*acmod), 0, 7)?;
                range("bit_rate_code", u64::from(*bit_rate_code), 0, 18)
            }
            Self::Eac3 { dec3 } => eac3(dec3),
            Self::Flac { streaminfo } => flac(streaminfo),
            Self::Pass { encoding, fmtp, payload_type } => pass(encoding, fmtp, *payload_type),
        }
    }
}

fn size(width: u32, height: u32) -> Result<(), ParamsError> {
    range("width", u64::from(width), 1, u64::from(MAX_DIMENSION))?;
    range("height", u64::from(height), 1, u64::from(MAX_DIMENSION))
}

fn vp9(profile: u8, bit_depth: u8, subsampling: Subsampling) -> Result<(), ParamsError> {
    range("profile", u64::from(profile), 0, 3)?;
    if !matches!(bit_depth, 8 | 10 | 12) {
        return Err(ParamsError::OutOfRange { field: "bit_depth", value: u64::from(bit_depth), min: 8, max: 12 });
    }
    let high = bit_depth > 8;
    let is_420 = subsampling == Subsampling::Yuv420;
    if high != (profile >= 2) {
        return Err(ParamsError::Invalid { field: "bit_depth", why: "profiles 0 and 1 are 8-bit, 2 and 3 are not" });
    }
    if is_420 == (profile % 2 == 1) {
        return Err(ParamsError::Invalid { field: "subsampling", why: "profiles 0 and 2 are 4:2:0, 1 and 3 are not" });
    }
    Ok(())
}

/// Walks the `dec3` payload: two bytes (13-bit data rate, 3-bit substream
/// count minus one), then three bytes per substream, plus one when it has
/// dependent substreams.
fn eac3(dec3: &Bytes) -> Result<(), ParamsError> {
    blob("dec3", dec3, 64)?;
    let invalid = || ParamsError::Invalid { field: "dec3", why: "the substream entries do not add up" };
    let substreams = usize::from(dec3.get(1).copied().ok_or_else(invalid)? & 0x07) + 1;
    let mut at = 2;
    for _ in 0..substreams {
        // fscod 2, bsid 5, reserved 1, asvc 1, bsmod 3, acmod 3, lfeon 1, reserved 3, num_dep_sub 4, then
        // chan_loc 9 bits (padded into one more byte) or one reserved bit.
        let dependents = (dec3.get(at + 2).copied().ok_or_else(invalid)? >> 1) & 0x0F;
        at += if dependents > 0 { 4 } else { 3 };
    }
    if at == dec3.len() { Ok(()) } else { Err(invalid()) }
}

fn flac(info: &[u8; 34]) -> Result<(), ParamsError> {
    let (min_block, max_block) = (u16::from_be_bytes([info[0], info[1]]), u16::from_be_bytes([info[2], info[3]]));
    if max_block < min_block {
        return Err(ParamsError::Invalid { field: "streaminfo", why: "the smallest block is larger than the largest" });
    }
    // 20 bits of sample rate, then 3 of channels minus one and 5 of bits per sample minus one.
    let rate = (u32::from(info[10]) << 12) | (u32::from(info[11]) << 4) | u32::from(info[12] >> 4);
    if rate == 0 {
        return Err(ParamsError::Invalid { field: "streaminfo", why: "a sample rate of zero" });
    }
    Ok(())
}

fn pass(encoding: &str, fmtp: &str, payload_type: u8) -> Result<(), ParamsError> {
    if encoding.is_empty() {
        return Err(ParamsError::Empty { field: "encoding" });
    }
    if encoding.len() > MAX_PASS_ENCODING {
        return Err(ParamsError::TooLong { field: "encoding", len: encoding.len(), max: MAX_PASS_ENCODING });
    }
    if !encoding.bytes().all(|b| b.is_ascii_graphic() && b != b'/') {
        return Err(ParamsError::Invalid { field: "encoding", why: "not a bare token" });
    }
    if fmtp.len() > MAX_PASS_FMTP {
        return Err(ParamsError::TooLong { field: "fmtp", len: fmtp.len(), max: MAX_PASS_FMTP });
    }
    // The line is written back into an SDP: a line break would inject a line.
    if fmtp.bytes().any(|b| b.is_ascii_control()) {
        return Err(ParamsError::Invalid { field: "fmtp", why: "a control character" });
    }
    range("payload_type", u64::from(payload_type), 0, 127)
}
