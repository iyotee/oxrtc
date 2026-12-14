//! AC-3 and E-AC-3 (ETSI TS 102 366, ATSC A/52): the syncframe, the fields of
//! the MP4 `dac3` box, the `dec3` box of an E-AC-3 access unit and the codec
//! strings `ac-3` and `ec-3` (MPG2).

use bytes::Bytes;
use oxrtc_core::bits::{BitReader, Exhausted};
use oxrtc_core::{CodecParams, ParamsError};

/// The syncword that opens every syncframe.
pub const SYNC: [u8; 2] = [0x0B, 0x77];
/// The most syncframes one [`split`] call reports.
pub const MAX_FRAMES: usize = 8192;
/// Samples per channel in an AC-3 syncframe (six blocks of 256).
pub const AC3_SAMPLES: u32 = 1536;

const SAMPLE_RATES: [u32; 3] = [48_000, 44_100, 32_000];
/// Bit rates in kbit/s, by `frmsizecod >> 1`.
const BIT_RATES: [u32; 19] = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640];
/// Frame sizes in 16-bit words for `frmsizecod` 0 to 37, at 48, 44.1 and 32 kHz.
const FRAME_WORDS: [[u16; 38]; 3] = [
    [
        64, 64, 80, 80, 96, 96, 112, 112, 128, 128, 160, 160, 192, 192, 224, 224, 256, 256, 320, 320, 384, 384, 448,
        448, 512, 512, 640, 640, 768, 768, 896, 896, 1024, 1024, 1152, 1152, 1280, 1280,
    ],
    [
        69, 70, 87, 88, 104, 105, 121, 122, 139, 140, 174, 175, 208, 209, 243, 244, 278, 279, 348, 349, 417, 418, 487,
        488, 557, 558, 696, 697, 835, 836, 975, 976, 1114, 1115, 1253, 1254, 1393, 1394,
    ],
    [
        96, 96, 120, 120, 144, 144, 168, 168, 192, 192, 240, 240, 288, 288, 336, 336, 384, 384, 480, 480, 576, 576,
        672, 672, 768, 768, 960, 960, 1152, 1152, 1344, 1344, 1536, 1536, 1728, 1728, 1920, 1920,
    ],
];
/// Full-bandwidth channels by `acmod`.
const ACMOD_CHANNELS: [u8; 8] = [2, 1, 2, 3, 3, 4, 4, 5];

/// An AC-3 syncframe header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Frame {
    /// `fscod`: 0 is 48 kHz, 1 44.1 kHz, 2 32 kHz.
    pub fscod: u8,
    /// `frmsizecod`, 0 to 37.
    pub frmsizecod: u8,
    /// `bsid`, 0 to 8.
    pub bsid: u8,
    /// `bsmod`.
    pub bsmod: u8,
    /// `acmod`.
    pub acmod: u8,
    /// `lfeon`.
    pub lfeon: bool,
}

impl Ac3Frame {
    /// Sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        SAMPLE_RATES.get(usize::from(self.fscod)).copied().unwrap_or(0)
    }

    /// The frame's length in bytes.
    pub fn frame_len(&self) -> usize {
        let words = FRAME_WORDS.get(usize::from(self.fscod)).and_then(|t| t.get(usize::from(self.frmsizecod)));
        usize::from(words.copied().unwrap_or(0)) * 2
    }

    /// The bit rate in bit/s.
    pub fn bit_rate(&self) -> u32 {
        BIT_RATES.get(usize::from(self.frmsizecod >> 1)).copied().unwrap_or(0) * 1000
    }

    /// Channels, the low-frequency one included.
    pub fn channels(&self) -> u8 {
        ACMOD_CHANNELS.get(usize::from(self.acmod)).copied().unwrap_or(0) + u8::from(self.lfeon)
    }

    /// The parameters the core carries.
    pub fn params(&self) -> Result<CodecParams, ParamsError> {
        CodecParams::ac3(self.fscod, self.bsid, self.bsmod, self.acmod, self.lfeon, self.frmsizecod >> 1)
    }
}

/// Reads an AC-3 syncframe header at the start of `data` (`bsid` 0 to 8).
pub fn parse_ac3(data: &[u8]) -> Option<Ac3Frame> {
    if !data.starts_with(&SYNC) {
        return None;
    }
    let mut r = BitReader::new(data.get(4..)?); // after the syncword and crc1
    let fscod = r.u8(2).ok()?;
    let frmsizecod = r.u8(6).ok()?;
    let bsid = r.u8(5).ok()?;
    let bsmod = r.u8(3).ok()?;
    let acmod = r.u8(3).ok()?;
    if fscod > 2 || frmsizecod > 37 || bsid > 8 {
        return None;
    }
    if acmod & 1 != 0 && acmod != 1 {
        r.skip(2).ok()?; // cmixlev
    }
    if acmod & 4 != 0 {
        r.skip(2).ok()?; // surmixlev
    }
    if acmod == 2 {
        r.skip(2).ok()?; // dsurmod
    }
    let lfeon = r.bit().ok()?;
    Some(Ac3Frame { fscod, frmsizecod, bsid, bsmod, acmod, lfeon })
}

/// The 3 bytes of the `dac3` box (ETSI TS 102 366, F.4) of AC-3 parameters.
pub fn dac3(params: &CodecParams) -> Option<[u8; 3]> {
    let CodecParams::Ac3 { fscod, bsid, bsmod, acmod, lfeon, bit_rate_code } = params else { return None };
    let bits = (u32::from(*fscod) << 22)
        | (u32::from(*bsid) << 17)
        | (u32::from(*bsmod) << 14)
        | (u32::from(*acmod) << 11)
        | (u32::from(*lfeon) << 10)
        | (u32::from(*bit_rate_code) << 5);
    let [_, a, b, c] = bits.to_be_bytes();
    Some([a, b, c])
}

/// An E-AC-3 syncframe header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Eac3Frame {
    /// `strmtyp`: 0 independent, 1 dependent, 2 an AC-3 stream converted.
    pub stream_type: u8,
    /// `substreamid`.
    pub substream: u8,
    /// The frame's length in bytes.
    pub frame_len: usize,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// The `fscod` (3 when a reduced rate follows), for `dec3`.
    pub fscod: u8,
    /// Audio blocks in the frame: 1, 2, 3 or 6.
    pub blocks: u8,
    /// `acmod`.
    pub acmod: u8,
    /// `lfeon`.
    pub lfeon: bool,
    /// `bsid`, 11 to 16.
    pub bsid: u8,
    /// `chanmap` of a dependent substream.
    pub chanmap: Option<u16>,
    /// `bsmod`, when the frame carries it before any mixing metadata (a frame whose
    /// mixing metadata is present leaves it unread: `dec3` then says 0).
    pub bsmod: Option<u8>,
}

impl Eac3Frame {
    /// Samples per channel in the frame.
    pub fn samples(&self) -> u32 {
        u32::from(self.blocks) * 256
    }

    /// Channels of this frame, the low-frequency one included.
    pub fn channels(&self) -> u8 {
        ACMOD_CHANNELS.get(usize::from(self.acmod)).copied().unwrap_or(0) + u8::from(self.lfeon)
    }
}

fn eac3_header(data: &[u8]) -> Result<Option<Eac3Frame>, Exhausted> {
    let mut r = BitReader::new(data.get(2..).unwrap_or(&[]));
    let stream_type = r.u8(2)?;
    let substream = r.u8(3)?;
    let frame_len = (usize::try_from(r.bits(11)?).map_err(|_| Exhausted)? + 1) * 2;
    let fscod = r.u8(2)?;
    let (sample_rate, blocks) = if fscod == 3 {
        let rate = match r.u8(2)? {
            0 => 24_000,
            1 => 22_050,
            2 => 16_000,
            _ => return Ok(None),
        };
        (rate, 6)
    } else {
        let blocks = [1, 2, 3, 6].get(usize::from(r.u8(2)?)).copied().ok_or(Exhausted)?;
        (SAMPLE_RATES.get(usize::from(fscod)).copied().ok_or(Exhausted)?, blocks)
    };
    let acmod = r.u8(3)?;
    let lfeon = r.bit()?;
    let bsid = r.u8(5)?;
    if stream_type == 3 || !(11..=16).contains(&bsid) {
        return Ok(None);
    }
    r.skip(5)?; // dialnorm
    if r.bit()? {
        r.skip(8)?; // compr
    }
    if acmod == 0 {
        r.skip(5)?; // dialnorm2
        if r.bit()? {
            r.skip(8)?; // compr2
        }
    }
    let chanmap =
        if stream_type == 1 && r.bit()? { Some(u16::try_from(r.bits(16)?).map_err(|_| Exhausted)?) } else { None };
    // mixmdate: when set, a block of mixing metadata of variable shape sits before bsmod.
    let bsmod = if r.bit()? {
        None
    } else if r.bit()? {
        Some(r.u8(3)?)
    } else {
        Some(0)
    };
    Ok(Some(Eac3Frame {
        stream_type,
        substream,
        frame_len,
        sample_rate,
        fscod,
        blocks,
        acmod,
        lfeon,
        bsid,
        chanmap,
        bsmod,
    }))
}

/// Reads an E-AC-3 syncframe header at the start of `data`.
pub fn parse_eac3(data: &[u8]) -> Option<Eac3Frame> {
    if !data.starts_with(&SYNC) {
        return None;
    }
    eac3_header(data).ok().flatten()
}

/// The `dec3` payload (ETSI TS 102 366, F.6) of one access unit: the syncframes
/// from an independent substream 0 up to the next one, with their dependents.
/// `None` for an empty list, one that does not start independent, or more than 8 substreams.
pub fn dec3(unit: &[Eac3Frame]) -> Option<Bytes> {
    let first = unit.first().filter(|f| f.stream_type != 1)?;
    let total: u64 = unit.iter().map(|f| f.frame_len as u64).sum();
    let data_rate = (total * 8 * u64::from(first.sample_rate) / (u64::from(first.blocks) * 256) / 1000).min(8191);
    let mut substreams: Vec<(&Eac3Frame, Vec<&Eac3Frame>)> = Vec::new();
    for frame in unit {
        match (frame.stream_type, substreams.last_mut()) {
            (1, Some((_, dependents))) => dependents.push(frame),
            (1, None) => return None,
            _ => substreams.push((frame, Vec::new())),
        }
    }
    if substreams.is_empty() || substreams.len() > 8 {
        return None;
    }
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |value: u64, n: u32| bits.extend((0..n).rev().map(|i| (value >> i) & 1 == 1));
    put(data_rate, 13);
    put(substreams.len() as u64 - 1, 3);
    for (frame, dependents) in &substreams {
        put(u64::from(frame.fscod), 2);
        put(u64::from(frame.bsid), 5);
        put(0, 2); // reserved, asvc
        put(u64::from(frame.bsmod.unwrap_or(0)), 3);
        put(u64::from(frame.acmod), 3);
        put(u64::from(frame.lfeon), 1);
        put(0, 3);
        put(dependents.len().min(15) as u64, 4);
        if dependents.is_empty() {
            put(0, 1);
        } else {
            // chan_loc: the dependent substreams' channel map from Lc/Rc down to LFE2, in the map's own order.
            let loc = dependents.iter().fold(0u16, |acc, d| acc | ((d.chanmap.unwrap_or(0) >> 2) & 0x1FF));
            put(u64::from(loc), 9);
        }
    }
    let bytes = bits
        .chunks(8)
        .map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (u8::from(*b) << (7 - i))))
        .collect::<Vec<u8>>();
    Some(Bytes::from(bytes))
}

/// The parameters of one E-AC-3 access unit.
pub fn eac3_params(unit: &[Eac3Frame]) -> Option<Result<CodecParams, ParamsError>> {
    dec3(unit).map(CodecParams::eac3)
}

/// A syncframe of either codec, found in a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syncframe {
    /// An AC-3 frame.
    Ac3(Ac3Frame),
    /// An E-AC-3 frame.
    Eac3(Eac3Frame),
}

impl Syncframe {
    /// The frame's length in bytes.
    pub fn len(&self) -> usize {
        match self {
            Self::Ac3(f) => f.frame_len(),
            Self::Eac3(f) => f.frame_len,
        }
    }

    /// Never true: a frame has a length.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The syncframe at the start of `data`, of either codec.
pub fn parse(data: &[u8]) -> Option<Syncframe> {
    parse_ac3(data).map(Syncframe::Ac3).or_else(|| parse_eac3(data).map(Syncframe::Eac3))
}

/// The CRC of a whole syncframe: the 16-bit CRC with the polynomial
/// `x^16 + x^15 + x^2 + 1` over everything after the syncword is zero in a good frame.
pub fn crc_ok(frame: &[u8]) -> bool {
    let Some(body) = frame.get(2..).filter(|b| b.len() > 2) else { return false };
    let mut crc = 0u16;
    for &byte in body {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x8005 } else { crc << 1 };
        }
    }
    crc == 0
}

/// A syncframe with where it sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// Offset of its syncword.
    pub offset: usize,
    /// The header.
    pub frame: Syncframe,
}

/// The whole syncframes of `data`, in order, at most [`MAX_FRAMES`]: bytes that
/// are not a frame are scanned past, and a last frame that is cut is left out.
pub fn split(data: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0usize;
    while found.len() < MAX_FRAMES {
        let Some(rel) = data.get(at..).and_then(|t| t.windows(2).position(|w| w == SYNC)) else { break };
        at += rel;
        let Some(frame) = data.get(at..).and_then(parse) else {
            at += 1;
            continue;
        };
        let len = frame.len();
        if data.get(at..at + len).is_none() {
            break;
        }
        found.push(Found { offset: at, frame });
        at += len;
    }
    found
}

#[cfg(test)]
mod tests;
