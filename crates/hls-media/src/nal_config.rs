//! The codec configuration boxes of H.264 (`avcC`, ISO/IEC 14496-15 5.3.3) and
//! H.265 (`hvcC`, 8.3.3): the length of the NAL size prefix the samples use,
//! and the first parameter set of each kind.

use bytes::Bytes;

use crate::InitError;
use crate::atoms::Cur;

/// Longest parameter set kept: real ones are under 600 bytes.
pub const MAX_PARAM_SET: usize = 4096;

/// What an `avcC` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcConfig {
    /// Bytes of each NAL's length prefix in the samples, 1 to 4.
    pub length_size: u8,
    /// The first sequence parameter set, when the box carries one.
    pub sps: Option<Bytes>,
    /// The first picture parameter set, when the box carries one.
    pub pps: Option<Bytes>,
}

/// What an `hvcC` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HevcConfig {
    /// Bytes of each NAL's length prefix in the samples, 1 to 4.
    pub length_size: u8,
    /// The first video parameter set.
    pub vps: Option<Bytes>,
    /// The first sequence parameter set.
    pub sps: Option<Bytes>,
    /// The first picture parameter set.
    pub pps: Option<Bytes>,
}

fn set(cur: &mut Cur<'_>) -> Result<Option<Bytes>, InitError> {
    let len = usize::from(cur.u16()?);
    let nal = cur.take(len)?;
    Ok((!nal.is_empty() && nal.len() <= MAX_PARAM_SET).then(|| Bytes::copy_from_slice(nal)))
}

/// The body of an `avcC`.
pub fn parse_avcc(body: &[u8]) -> Result<AvcConfig, InitError> {
    let mut cur = Cur::new(body, "avcC");
    if cur.u8()? != 1 {
        return Err(InitError::Bad("avcC version is not 1"));
    }
    cur.skip(3)?; // profile, compatibility, level
    let length_size = (cur.u8()? & 3) + 1;
    let mut sps = None;
    for _ in 0..cur.u8()? & 0x1F {
        let one = set(&mut cur)?;
        sps = sps.or(one);
    }
    let mut pps = None;
    for _ in 0..cur.u8()? {
        let one = set(&mut cur)?;
        pps = pps.or(one);
    }
    Ok(AvcConfig { length_size, sps, pps })
}

/// The body of an `hvcC`.
pub fn parse_hvcc(body: &[u8]) -> Result<HevcConfig, InitError> {
    let mut cur = Cur::new(body, "hvcC");
    if cur.u8()? != 1 {
        return Err(InitError::Bad("hvcC version is not 1"));
    }
    cur.skip(20)?; // profile, tier, level, flags, chroma, depth, frame rate
    let length_size = (cur.u8()? & 3) + 1;
    let (mut vps, mut sps, mut pps) = (None, None, None);
    for _ in 0..cur.u8()? {
        let kind = cur.u8()? & 0x3F;
        for _ in 0..cur.u16()? {
            let one = set(&mut cur)?;
            match kind {
                32 => vps = vps.or(one),
                33 => sps = sps.or(one),
                34 => pps = pps.or(one),
                _ => {}
            }
        }
    }
    Ok(HevcConfig { length_size, vps, sps, pps })
}
