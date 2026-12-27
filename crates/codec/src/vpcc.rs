//! The `vpcC` box of "VP Codec ISO Media File Format Binding" (v1.0): the
//! configuration a MP4 or CMAF sample entry `vp08` or `vp09` carries, and the
//! RFC 6381 codec string a browser's `MediaSource.isTypeSupported` reads.
//!
//! One `FullBox` of version 1 (flags 0) whose payload is twelve bytes: the
//! profile, the level, one byte holding the bit depth (4 bits), the chroma
//! subsampling code (3 bits) and the full-range flag, the three colour codes of
//! ITU-T H.273, and a 16-bit `codecInitializationDataSize` that is 0 for VP8
//! and VP9. The chroma code is 0 or 1 for 4:2:0 (0 with the chroma sample
//! vertically between the luma rows, 1 co-located with the luma), 2 for 4:2:2
//! and 3 for 4:4:4; **4:4:0 has no code**, so a stream in that format is
//! [`VideoError::Unsupported`] here, never written as another one.

use oxrtc_core::Subsampling;

use crate::webvideo::VideoError;

/// A 4:2:0 stream with the chroma sample co-located with the luma sample, the
/// code both references write (MediaMTX 1.21.3's `vpcC` and FFmpeg's) when the
/// stream does not say where its chroma sits.
pub const CHROMA_420_COLOCATED: u8 = 1;

/// The facts a `vpcC` box holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpcC {
    /// The VP9 profile 0 to 3 (0 for VP8).
    pub profile: u8,
    /// The level times ten (10, 11, 20 ... 62), 0 when unknown.
    pub level: u8,
    /// 8, 10 or 12.
    pub bit_depth: u8,
    /// 0 or 1: 4:2:0, 2: 4:2:2, 3: 4:4:4.
    pub chroma_subsampling: u8,
    /// Whether the samples use the full range.
    pub full_range: bool,
    /// ITU-T H.273 `ColourPrimaries`.
    pub colour_primaries: u8,
    /// ITU-T H.273 `TransferCharacteristics`.
    pub transfer_characteristics: u8,
    /// ITU-T H.273 `MatrixCoefficients`.
    pub matrix_coefficients: u8,
}

/// The length of a whole `vpcC` box: eight bytes of box header and the payload.
pub const BOX_LEN: usize = 20;

impl VpcC {
    /// The code a subsampling takes; `None` for 4:4:0, which the box cannot say.
    pub fn chroma_code(subsampling: Subsampling) -> Option<u8> {
        match subsampling {
            Subsampling::Yuv420 => Some(CHROMA_420_COLOCATED),
            Subsampling::Yuv422 => Some(2),
            Subsampling::Yuv444 => Some(3),
            Subsampling::Yuv440 => None,
        }
    }

    /// Checks the fields against what the box can hold.
    pub fn validate(&self) -> Result<(), VideoError> {
        if self.profile > 3 {
            return Err(VideoError::Invalid("vpcC profile above 3"));
        }
        if !matches!(self.bit_depth, 8 | 10 | 12) {
            return Err(VideoError::Invalid("vpcC bit depth is not 8, 10 or 12"));
        }
        if self.chroma_subsampling > 3 {
            return Err(VideoError::Invalid("vpcC chroma subsampling code above 3"));
        }
        Ok(())
    }

    /// The payload of the box (the `FullBox` header included, the box header
    /// not): twelve bytes.
    pub fn payload(&self) -> Result<[u8; 12], VideoError> {
        self.validate()?;
        let packed = (self.bit_depth << 4) | (self.chroma_subsampling << 1) | u8::from(self.full_range);
        Ok([
            1,
            0,
            0,
            0, // version 1, flags 0
            self.profile,
            self.level,
            packed,
            self.colour_primaries,
            self.transfer_characteristics,
            self.matrix_coefficients,
            0,
            0, // codecInitializationDataSize
        ])
    }

    /// The whole box: its size, `vpcC` and the payload.
    pub fn to_box(&self) -> Result<Vec<u8>, VideoError> {
        let payload = self.payload()?;
        let mut out = Vec::with_capacity(BOX_LEN);
        out.extend_from_slice(&(BOX_LEN as u32).to_be_bytes());
        out.extend_from_slice(b"vpcC");
        out.extend_from_slice(&payload);
        Ok(out)
    }

    /// Reads a payload (without the box header). Version 1 only, with no
    /// initialization data (the two bytes of its size 0), and fields that
    /// [`VpcC::validate`] accepts.
    pub fn parse_payload(payload: &[u8]) -> Result<Self, VideoError> {
        let Some(&[version, f0, f1, f2, profile, level, packed, primaries, transfer, matrix, s0, s1]) =
            payload.get(..12)
        else {
            return Err(VideoError::Truncated);
        };
        if version != 1 || f0 != 0 || f1 != 0 || f2 != 0 {
            return Err(VideoError::Unsupported("vpcC is not version 1 with flags 0"));
        }
        if s0 != 0 || s1 != 0 || payload.len() != 12 {
            return Err(VideoError::Unsupported("vpcC with initialization data"));
        }
        let parsed = Self {
            profile,
            level,
            bit_depth: packed >> 4,
            chroma_subsampling: (packed >> 1) & 0x07,
            full_range: packed & 1 == 1,
            colour_primaries: primaries,
            transfer_characteristics: transfer,
            matrix_coefficients: matrix,
        };
        parsed.validate()?;
        Ok(parsed)
    }

    /// The short RFC 6381 codec string, `vp09.PP.LL.DD` (profile, level times
    /// ten and bit depth, two digits each).
    pub fn codec_string(&self) -> String {
        format!("vp09.{:02}.{:02}.{:02}", self.profile, self.level, self.bit_depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `vpcC` MediaMTX 1.21.3 serves for a 640x360 profile 0 clip (WEB1).
    const MEDIAMTX_P0: [u8; 20] = [0, 0, 0, 0x14, b'v', b'p', b'c', b'C', 1, 0, 0, 0, 0, 0x0a, 0x82, 0, 0, 0, 0, 0];

    fn p0() -> VpcC {
        VpcC {
            profile: 0,
            level: 10,
            bit_depth: 8,
            chroma_subsampling: CHROMA_420_COLOCATED,
            full_range: false,
            colour_primaries: 0,
            transfer_characteristics: 0,
            matrix_coefficients: 0,
        }
    }

    #[test]
    fn the_box_is_the_one_the_reference_writes() {
        assert_eq!(p0().to_box(), Ok(MEDIAMTX_P0.to_vec()));
        assert_eq!(VpcC::parse_payload(&MEDIAMTX_P0[8..]), Ok(p0()));
    }

    #[test]
    fn ten_bit_profile_two_reads_back() {
        let ten = VpcC { profile: 2, bit_depth: 10, ..p0() };
        // MediaMTX's profile 2 box: profile 2, bit depth 10 in the high nibble of 0xa2.
        assert_eq!(ten.payload().map(|p| p[6]), Ok(0xa2));
        assert_eq!(ten.codec_string(), "vp09.02.10.10");
    }

    #[test]
    fn the_codec_string_is_two_digits_each() {
        assert_eq!(p0().codec_string(), "vp09.00.10.08");
        assert_eq!(VpcC { profile: 3, level: 62, bit_depth: 12, ..p0() }.codec_string(), "vp09.03.62.12");
    }

    #[test]
    fn what_the_box_cannot_hold_is_refused() {
        assert_eq!(VpcC::chroma_code(Subsampling::Yuv440), None);
        assert!(VpcC { profile: 4, ..p0() }.payload().is_err());
        assert!(VpcC { bit_depth: 9, ..p0() }.payload().is_err());
        assert!(VpcC { chroma_subsampling: 4, ..p0() }.payload().is_err());
    }

    #[test]
    fn a_foreign_or_cut_payload_is_refused() {
        let mut payload = MEDIAMTX_P0[8..].to_vec();
        assert_eq!(VpcC::parse_payload(&payload[..11]), Err(VideoError::Truncated));
        payload[0] = 0;
        assert!(matches!(VpcC::parse_payload(&payload), Err(VideoError::Unsupported(_))));
        let mut with_data = MEDIAMTX_P0[8..].to_vec();
        with_data[11] = 2;
        with_data.extend_from_slice(&[9, 9]);
        assert!(matches!(VpcC::parse_payload(&with_data), Err(VideoError::Unsupported(_))));
    }
}
