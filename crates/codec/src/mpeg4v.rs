//! MPEG-4 Part 2 video (ISO/IEC 14496-2): the Visual Object Sequence, the Video
//! Object Layer and the VOP header, read from the start codes `00 00 01 xx`
//! (MPG2).
//!
//! What a gateway needs from the stream: whether a picture is a key picture
//! (`I-VOP`), when it is shown (a B-VOP's time is dated from the previous
//! reference's time base, which is how its display order is recovered), the
//! picture size, and the configuration (`VOS..VOL`) an MP4 `esds`, an RTP
//! `fmtp config=` and a decoder's extradata all carry.

use bytes::Bytes;
use oxrtc_core::bits::{BitReader, Exhausted};
use oxrtc_core::{CodecParams, ParamsError};

use crate::startcode;

/// Visual Object Sequence start code.
pub const VOS: u8 = 0xB0;
/// Group of VOPs start code.
pub const GOV: u8 = 0xB3;
/// Visual object start code.
pub const VISUAL_OBJECT: u8 = 0xB5;
/// VOP start code.
pub const VOP: u8 = 0xB6;
/// The longest configuration kept: the core's own bound for a codec's config.
pub const MAX_CONFIG: usize = oxrtc_core::codec_params::MAX_CONFIG_BYTES;
/// The most VOPs one [`scan_vops`] call reports.
pub const MAX_VOPS: usize = 4096;
/// `modulo_time_base` is a run of ones: longer than this is garbage.
const MAX_MODULO: u32 = 1024;

/// The coding type of a VOP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VopType {
    /// Intra.
    I,
    /// Predicted.
    P,
    /// Bidirectionally predicted.
    B,
    /// Sprite.
    S,
}

/// What the Video Object Layer says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vol {
    /// `random_accessible_vol`.
    pub random_accessible: bool,
    /// `video_object_type_indication` (1 Simple, 17 Advanced Simple, ...).
    pub object_type: u8,
    /// `video_object_layer_verid` (1 when the stream does not say).
    pub verid: u8,
    /// `aspect_ratio_info`: 1 to 5 a table row, 15 the explicit pair.
    pub aspect_ratio_info: u8,
    /// The pixel aspect ratio as numerator and denominator.
    pub pixel_aspect: (u16, u16),
    /// `low_delay` from `vol_control_parameters` (false when absent: B-VOPs possible).
    pub low_delay: bool,
    /// `vop_time_increment_resolution`, never 0.
    pub time_resolution: u16,
    /// `fixed_vop_time_increment` when `fixed_vop_rate` is set.
    pub fixed_vop_increment: Option<u16>,
    /// Picture width in pixels.
    pub width: u16,
    /// Picture height in pixels.
    pub height: u16,
    /// `interlaced`.
    pub interlaced: bool,
    /// `sprite_enable`: 0 none, 1 static, 2 GMC.
    pub sprite: u8,
    /// `quarter_sample` (verid 2 and above).
    pub quarter_sample: bool,
}

impl Vol {
    /// The width in bits of `vop_time_increment`: `ceil(log2(resolution))`, at least 1.
    pub fn time_increment_bits(&self) -> u32 {
        increment_bits(self.time_resolution)
    }

    /// The fixed frame rate as ticks per second and ticks per frame, when the
    /// layer declares one.
    pub fn fixed_rate(&self) -> Option<(u32, u32)> {
        self.fixed_vop_increment.filter(|&inc| inc > 0).map(|inc| (u32::from(self.time_resolution), u32::from(inc)))
    }
}

fn increment_bits(resolution: u16) -> u32 {
    if resolution <= 1 { 1 } else { 16 - (resolution - 1).leading_zeros() }
}

/// The configuration of a stream: `VOS..VOL` with the start codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// `profile_and_level_indication` of the VOS, when the config holds one.
    pub profile_level: Option<u8>,
    /// The first Video Object Layer.
    pub vol: Vol,
    /// The bytes, from the first start code to the first GOV or VOP (or the end).
    pub bytes: Bytes,
}

impl Config {
    /// The parameters the core carries.
    pub fn params(&self) -> Result<CodecParams, ParamsError> {
        CodecParams::mpeg4_video(self.bytes.clone())
    }

    /// The RFC 6381 codec string (`mp4v.20.<profile and level>`), when the VOS gave one.
    pub fn codec_string(&self) -> Option<String> {
        self.profile_level.map(|pl| format!("mp4v.20.{pl}"))
    }
}

fn marker(r: &mut BitReader<'_>) -> Result<(), Exhausted> {
    if r.bit()? { Ok(()) } else { Err(Exhausted) }
}

fn wh(r: &mut BitReader<'_>) -> Result<(u16, u16), Exhausted> {
    marker(r)?;
    let width = r.bits(13)?;
    marker(r)?;
    let height = r.bits(13)?;
    marker(r)?;
    Ok((u16::try_from(width).map_err(|_| Exhausted)?, u16::try_from(height).map_err(|_| Exhausted)?))
}

fn vbv(r: &mut BitReader<'_>) -> Result<(), Exhausted> {
    r.skip(15)?;
    marker(r)?;
    r.skip(15)?;
    marker(r)?;
    r.skip(15)?;
    marker(r)?;
    r.skip(3 + 11)?;
    marker(r)?;
    r.skip(15)?;
    marker(r)
}

/// A quantisation matrix: up to 64 bytes, ending at a zero.
fn matrix(r: &mut BitReader<'_>) -> Result<(), Exhausted> {
    if r.bit()? {
        for _ in 0..64 {
            if r.bits(8)? == 0 {
                break;
            }
        }
    }
    Ok(())
}

/// Reads a Video Object Layer from the bytes after its start code.
fn vol(body: &[u8]) -> Result<Vol, Exhausted> {
    let mut r = BitReader::new(body);
    let random_accessible = r.bit()?;
    let object_type = r.u8(8)?;
    let mut verid = 1;
    if r.bit()? {
        verid = r.u8(4)?;
        r.skip(3)?;
    }
    let aspect_ratio_info = r.u8(4)?;
    let pixel_aspect = match aspect_ratio_info {
        1 => (1, 1),
        2 => (12, 11),
        3 => (10, 11),
        4 => (16, 11),
        5 => (40, 33),
        15 => (u16::from(r.u8(8)?), u16::from(r.u8(8)?)),
        _ => (0, 0),
    };
    let mut low_delay = false;
    if r.bit()? {
        r.skip(2)?;
        low_delay = r.bit()?;
        if r.bit()? {
            vbv(&mut r)?;
        }
    }
    if r.u8(2)? != 0 {
        return Err(Exhausted); // only rectangular layers carry a picture size
    }
    marker(&mut r)?;
    let time_resolution = u16::try_from(r.bits(16)?).map_err(|_| Exhausted)?;
    if time_resolution == 0 {
        return Err(Exhausted);
    }
    marker(&mut r)?;
    let fixed_vop_increment = if r.bit()? {
        Some(u16::try_from(r.bits(increment_bits(time_resolution))?).map_err(|_| Exhausted)?)
    } else {
        None
    };
    let (width, height) = wh(&mut r)?;
    if width == 0 || height == 0 {
        return Err(Exhausted);
    }
    let interlaced = r.bit()?;
    r.skip(1)?; // obmc_disable
    let sprite = if verid == 1 { r.u8(1)? } else { r.u8(2)? };
    if sprite == 1 {
        // sprite size and offsets, each 13 bits and a marker.
        for _ in 0..4 {
            r.skip(13)?;
            marker(&mut r)?;
        }
    }
    if sprite == 1 || sprite == 2 {
        r.skip(6 + 2 + 1)?;
        if sprite == 1 {
            r.skip(1)?;
        }
    }
    if r.bit()? {
        r.skip(8)?; // not_8_bit: quant_precision and bits_per_pixel
    }
    if r.bit()? {
        matrix(&mut r)?;
        matrix(&mut r)?;
    }
    let quarter_sample = verid != 1 && r.bit().unwrap_or(false);
    Ok(Vol {
        random_accessible,
        object_type,
        verid,
        aspect_ratio_info,
        pixel_aspect,
        low_delay,
        time_resolution,
        fixed_vop_increment,
        width,
        height,
        interlaced,
        sprite,
        quarter_sample,
    })
}

/// Reads the configuration out of `data`: the VOS, visual object and Video
/// Object Layer, however many VOPs follow them. `None` when no layer parses
/// (nothing is guessed: no layer, no size).
pub fn parse_config(data: &[u8]) -> Option<Config> {
    let mut start = None;
    let mut profile_level = None;
    for (pos, code) in startcode::all(data) {
        match code {
            VOS => {
                start.get_or_insert(pos);
                profile_level = data.get(pos + 4).copied();
            }
            VISUAL_OBJECT | 0x00..=0x1F => {
                start.get_or_insert(pos);
            }
            0x20..=0x2F => {
                let first = start.unwrap_or(pos);
                let body = data.get(pos + 4..)?;
                let layer = vol(body).ok()?;
                let end = startcode::all(body)
                    .find(|&(_, c)| c == GOV || c == VOP)
                    .map_or(data.len(), |(off, _)| pos + 4 + off);
                let bytes = data.get(first..end).filter(|b| b.len() <= MAX_CONFIG)?;
                return Some(Config { profile_level, vol: layer, bytes: Bytes::copy_from_slice(bytes) });
            }
            GOV | VOP => return None,
            _ => {}
        }
    }
    None
}

/// A VOP header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vop {
    /// `vop_coding_type`.
    pub kind: VopType,
    /// The count of ones in `modulo_time_base`.
    pub modulo_time_base: u32,
    /// `vop_time_increment`.
    pub time_increment: u32,
    /// `vop_coded`: false is a skipped picture with no data.
    pub coded: bool,
}

impl Vop {
    /// Whether decoding can start here: an intra VOP.
    pub fn is_key(&self) -> bool {
        self.kind == VopType::I
    }
}

/// Reads the VOP header that starts at `data[0]` (the start code `00 00 01 B6`).
pub fn parse_vop(data: &[u8], vol: &Vol) -> Option<Vop> {
    if !data.starts_with(&[0, 0, 1, VOP]) {
        return None;
    }
    let mut r = BitReader::new(data.get(4..)?);
    let kind = match r.u8(2).ok()? {
        0 => VopType::I,
        1 => VopType::P,
        2 => VopType::B,
        _ => VopType::S,
    };
    let mut modulo_time_base = 0u32;
    while r.bit().ok()? {
        modulo_time_base += 1;
        if modulo_time_base > MAX_MODULO {
            return None;
        }
    }
    marker(&mut r).ok()?;
    let time_increment = u32::try_from(r.bits(vol.time_increment_bits()).ok()?).ok()?;
    marker(&mut r).ok()?;
    let coded = r.bit().ok()?;
    Some(Vop { kind, modulo_time_base, time_increment, coded })
}

/// A group-of-VOPs header: a synchronisation point in the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gov {
    /// `time_code` as seconds (hours, minutes and seconds added up).
    pub seconds: u32,
    /// `closed_gov`.
    pub closed: bool,
    /// `broken_link`.
    pub broken_link: bool,
}

/// Reads the GOV header that starts at `data[0]` (the start code `00 00 01 B3`).
pub fn parse_gov(data: &[u8]) -> Option<Gov> {
    if !data.starts_with(&[0, 0, 1, GOV]) {
        return None;
    }
    let mut r = BitReader::new(data.get(4..)?);
    let hours = u32::try_from(r.bits(5).ok()?).ok()?;
    let minutes = u32::try_from(r.bits(6).ok()?).ok()?;
    marker(&mut r).ok()?;
    let seconds = u32::try_from(r.bits(6).ok()?).ok()?;
    let (closed, broken_link) = (r.bit().ok()?, r.bit().ok()?);
    Some(Gov { seconds: hours * 3600 + minutes * 60 + seconds, closed, broken_link })
}

/// A VOP found in a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VopAt {
    /// Where its start code begins.
    pub offset: usize,
    /// Its header.
    pub vop: Vop,
    /// The GOV header that came since the previous VOP, if any.
    pub gov: Option<Gov>,
}

/// Every VOP header of `data`, at most [`MAX_VOPS`].
pub fn scan_vops(data: &[u8], vol: &Vol) -> Vec<VopAt> {
    let mut found = Vec::new();
    let mut gov = None;
    for (offset, code) in startcode::all(data) {
        if found.len() >= MAX_VOPS {
            break;
        }
        match code {
            GOV => gov = data.get(offset..).and_then(parse_gov).or(gov),
            VOP => {
                if let Some(vop) = data.get(offset..).and_then(|d| parse_vop(d, vol)) {
                    found.push(VopAt { offset, vop, gov: gov.take() });
                }
            }
            _ => {}
        }
    }
    found
}

/// Dates VOPs in the order they are coded. `modulo_time_base` counts whole
/// seconds from the previous reference VOP's base; a B-VOP is dated from the
/// base of the reference before the last one, which is what puts it between
/// its two references (ISO/IEC 14496-2, 6.3.5.3, as FFmpeg's decoder does it).
#[derive(Debug, Clone, Copy, Default)]
pub struct Timeline {
    time_base: u64,
    last_time_base: u64,
}

impl Timeline {
    /// A GOV header sets the clock's whole seconds: the VOPs after it count from there.
    pub fn sync(&mut self, gov: &Gov) {
        self.time_base = u64::from(gov.seconds);
    }

    /// The VOP's presentation time in units of the layer's `time_resolution`,
    /// the GOV before it (if any) applied first.
    pub fn date_at(&mut self, vol: &Vol, at: &VopAt) -> u64 {
        if let Some(gov) = &at.gov {
            self.sync(gov);
        }
        self.date(vol, &at.vop)
    }

    /// The VOP's presentation time in units of the layer's `time_resolution`.
    pub fn date(&mut self, vol: &Vol, vop: &Vop) -> u64 {
        let modulo = u64::from(vop.modulo_time_base);
        let base = if vop.kind == VopType::B {
            self.last_time_base.saturating_add(modulo)
        } else {
            self.last_time_base = self.time_base;
            self.time_base = self.time_base.saturating_add(modulo);
            self.time_base
        };
        base.saturating_mul(u64::from(vol.time_resolution)).saturating_add(u64::from(vop.time_increment))
    }
}

#[cfg(test)]
mod tests;
