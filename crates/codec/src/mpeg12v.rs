//! MPEG-1 and MPEG-2 video (ISO/IEC 11172-2, ISO/IEC 13818-2): the sequence
//! header and its extension, the GOP header, the picture header and the picture
//! coding extension, read from the start codes `00 00 01 xx` (MPG2).
//!
//! A sequence extension (`00 00 01 B5`, id 1) after the sequence header is what
//! tells MPEG-2 from MPEG-1. A key picture is an I picture; decoding can start
//! there when a sequence header came before it ([`Picture::sequence_before`]).

use bytes::Bytes;
use oxrtc_core::bits::{BitReader, Exhausted};
use oxrtc_core::{CodecParams, ParamsError};

use crate::startcode;

/// Sequence header start code.
pub const SEQUENCE: u8 = 0xB3;
/// Extension start code.
pub const EXTENSION: u8 = 0xB5;
/// Group of pictures start code.
pub const GOP: u8 = 0xB8;
/// Picture start code.
pub const PICTURE: u8 = 0x00;
/// The most pictures one [`scan_pictures`] call reports.
pub const MAX_PICTURES: usize = 4096;
/// The longest configuration kept.
pub const MAX_CONFIG: usize = oxrtc_core::codec_params::MAX_CONFIG_BYTES;

/// The frame rates `frame_rate_code` 1 to 8 name, as numerator and denominator.
const FRAME_RATES: [(u32, u32); 8] =
    [(24_000, 1001), (24, 1), (25, 1), (30_000, 1001), (30, 1), (50, 1), (60_000, 1001), (60, 1)];

/// The coding type of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureType {
    /// Intra.
    I,
    /// Predicted.
    P,
    /// Bidirectionally predicted.
    B,
    /// DC-only (MPEG-1).
    D,
}

/// What the sequence header, with its extension, says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    /// Width in pixels, the extension's high bits included.
    pub width: u32,
    /// Height in pixels, the extension's high bits included.
    pub height: u32,
    /// `aspect_ratio_information`, 1 to 4 (MPEG-1 has a table of its own).
    pub aspect_ratio: u8,
    /// The frame rate as numerator and denominator, the extension's factor applied.
    pub frame_rate: (u32, u32),
    /// Bit rate in units of 400 bit/s (`0x3FFFF` is variable), the extension's bits included.
    pub bit_rate: u32,
    /// `vbv_buffer_size` in units of 16 kbit, the extension's bits included.
    pub vbv_buffer_size: u32,
    /// Whether a sequence extension followed: MPEG-2.
    pub mpeg2: bool,
    /// `profile_and_level_indication` (MPEG-2): escape bit, 3 bits of profile, 4 of level.
    pub profile_level: Option<u8>,
    /// `progressive_sequence` (always true for MPEG-1).
    pub progressive: bool,
    /// `chroma_format`: 1 is 4:2:0, 2 is 4:2:2, 3 is 4:4:4 (1 for MPEG-1).
    pub chroma_format: u8,
    /// `low_delay`: no B pictures.
    pub low_delay: bool,
    /// The header and every extension up to the first GOP or picture, start codes included.
    pub bytes: Bytes,
}

impl Sequence {
    /// The parameters the core carries.
    pub fn params(&self) -> Result<CodecParams, ParamsError> {
        CodecParams::mpeg12_video(self.bytes.clone(), self.mpeg2)
    }
}

/// Reads the sequence header (and the extension after it) out of `data`: the
/// first `00 00 01 B3` is taken, so a buffer may begin anywhere before it.
pub fn parse_sequence(data: &[u8]) -> Option<Sequence> {
    let (at, _) = startcode::all(data).find(|&(_, code)| code == SEQUENCE)?;
    let body = data.get(at + 4..)?;
    let header = header(body).ok()?;
    // The header and its extensions end at the first GOP, picture or slice.
    let end =
        startcode::all(body).find(|&(_, c)| c != EXTENSION && c != 0xB2).map_or(data.len(), |(off, _)| at + 4 + off);
    let bytes = data.get(at..end).filter(|b| b.len() <= MAX_CONFIG)?;
    let mut sequence = header;
    sequence.bytes = Bytes::copy_from_slice(bytes);
    for (off, code) in startcode::all(body) {
        if code != EXTENSION {
            break;
        }
        if body.get(off + 4).is_some_and(|b| b >> 4 == 1) {
            sequence_extension(&mut sequence, body.get(off + 4..)?).ok()?;
        }
    }
    Some(sequence)
}

fn header(body: &[u8]) -> Result<Sequence, Exhausted> {
    let mut r = BitReader::new(body);
    let width = r.bits(12)? as u32;
    let height = r.bits(12)? as u32;
    let aspect_ratio = r.u8(4)?;
    let rate_code = usize::from(r.u8(4)?);
    let bit_rate = r.bits(18)? as u32;
    if !r.bit()? || width == 0 || height == 0 {
        return Err(Exhausted); // the marker bit, and a picture with a size
    }
    let vbv_buffer_size = r.bits(10)? as u32;
    let frame_rate = rate_code.checked_sub(1).and_then(|i| FRAME_RATES.get(i)).copied().ok_or(Exhausted)?;
    Ok(Sequence {
        width,
        height,
        aspect_ratio,
        frame_rate,
        bit_rate,
        vbv_buffer_size,
        mpeg2: false,
        profile_level: None,
        progressive: true,
        chroma_format: 1,
        low_delay: false,
        bytes: Bytes::new(),
    })
}

/// Applies the sequence extension (`body` starts at its id nibble).
fn sequence_extension(sequence: &mut Sequence, body: &[u8]) -> Result<(), Exhausted> {
    let mut r = BitReader::new(body);
    r.skip(4)?; // extension_start_code_identifier
    let profile_level = r.u8(8)?;
    let progressive = r.bit()?;
    let chroma_format = r.u8(2)?;
    let width_ext = r.bits(2)? as u32;
    let height_ext = r.bits(2)? as u32;
    let bit_rate_ext = r.bits(12)? as u32;
    if !r.bit()? {
        return Err(Exhausted);
    }
    let vbv_ext = r.bits(8)? as u32;
    let low_delay = r.bit()?;
    let rate_n = r.bits(2)? as u32 + 1;
    let rate_d = r.bits(5)? as u32 + 1;
    sequence.mpeg2 = true;
    sequence.profile_level = Some(profile_level);
    sequence.progressive = progressive;
    sequence.chroma_format = chroma_format;
    sequence.width |= width_ext << 12;
    sequence.height |= height_ext << 12;
    sequence.bit_rate |= bit_rate_ext << 18;
    sequence.vbv_buffer_size |= vbv_ext << 10;
    sequence.low_delay = low_delay;
    sequence.frame_rate = (sequence.frame_rate.0.saturating_mul(rate_n), sequence.frame_rate.1.saturating_mul(rate_d));
    Ok(())
}

/// A group-of-pictures header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gop {
    /// `closed_gop`: no picture refers to one before the group.
    pub closed: bool,
    /// `broken_link`: the leading B pictures refer to a picture that was cut away.
    pub broken_link: bool,
}

/// Picture structure of a picture coding extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Structure {
    /// A top field.
    TopField,
    /// A bottom field.
    BottomField,
    /// A whole frame (also what MPEG-1 and a picture without extension are).
    Frame,
}

/// A picture header with what came before it and the extension after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    /// Where its start code begins.
    pub offset: usize,
    /// `temporal_reference`: its place in display order inside its group.
    pub temporal_reference: u16,
    /// `picture_coding_type`.
    pub kind: PictureType,
    /// `vbv_delay`.
    pub vbv_delay: u16,
    /// The structure (always [`Structure::Frame`] without an extension).
    pub structure: Structure,
    /// `top_field_first` (false without an extension).
    pub top_field_first: bool,
    /// `repeat_first_field`.
    pub repeat_first_field: bool,
    /// `progressive_frame`: true without an extension (MPEG-1 is progressive).
    pub progressive_frame: bool,
    /// Whether a picture coding extension was found.
    pub extension: bool,
    /// The GOP header that came since the previous picture, if any.
    pub gop: Option<Gop>,
    /// Whether a sequence header came since the previous picture.
    pub sequence_before: bool,
}

impl Picture {
    /// An I picture: what FFmpeg calls a key frame. A decoder can start there
    /// when [`Picture::sequence_before`] (or an earlier header it kept) says so.
    pub fn is_key(&self) -> bool {
        self.kind == PictureType::I
    }
}

fn picture(body: &[u8]) -> Result<(u16, PictureType, u16), Exhausted> {
    let mut r = BitReader::new(body);
    let temporal_reference = r.bits(10)? as u16;
    let kind = match r.u8(3)? {
        1 => PictureType::I,
        2 => PictureType::P,
        3 => PictureType::B,
        4 => PictureType::D,
        _ => return Err(Exhausted),
    };
    Ok((temporal_reference, kind, r.bits(16)? as u16))
}

fn coding_extension(pic: &mut Picture, body: &[u8]) -> Result<(), Exhausted> {
    let mut r = BitReader::new(body);
    r.skip(4 + 16)?; // the id and the four f_codes
    r.skip(2)?; // intra_dc_precision
    pic.structure = match r.u8(2)? {
        1 => Structure::TopField,
        2 => Structure::BottomField,
        3 => Structure::Frame,
        _ => return Err(Exhausted),
    };
    pic.top_field_first = r.bit()?;
    r.skip(5)?; // frame_pred_frame_dct, concealment_motion_vectors, q_scale_type, intra_vlc_format, alternate_scan
    pic.repeat_first_field = r.bit()?;
    r.skip(1)?; // chroma_420_type
    pic.progressive_frame = r.bit()?;
    pic.extension = true;
    Ok(())
}

/// Every picture header of `data`, in coded order, at most [`MAX_PICTURES`].
pub fn scan_pictures(data: &[u8]) -> Vec<Picture> {
    let mut found: Vec<Picture> = Vec::new();
    let (mut gop, mut sequence_before) = (None, false);
    for (pos, code) in startcode::all(data) {
        let body = data.get(pos + 4..).unwrap_or(&[]);
        match code {
            SEQUENCE => sequence_before = true,
            GOP => {
                let mut r = BitReader::new(body);
                if r.skip(25).is_ok()
                    && let (Ok(closed), Ok(broken_link)) = (r.bit(), r.bit())
                {
                    gop = Some(Gop { closed, broken_link });
                }
            }
            PICTURE => {
                if found.len() >= MAX_PICTURES {
                    break;
                }
                if let Ok((temporal_reference, kind, vbv_delay)) = picture(body) {
                    found.push(Picture {
                        offset: pos,
                        temporal_reference,
                        kind,
                        vbv_delay,
                        structure: Structure::Frame,
                        top_field_first: false,
                        repeat_first_field: false,
                        progressive_frame: true,
                        extension: false,
                        gop: gop.take(),
                        sequence_before: std::mem::take(&mut sequence_before),
                    });
                }
            }
            EXTENSION if body.first().is_some_and(|b| b >> 4 == 8) => {
                if let Some(last) = found.last_mut().filter(|p| !p.extension) {
                    let mut copy = *last;
                    if coding_extension(&mut copy, body).is_ok() {
                        *last = copy;
                    }
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests;
