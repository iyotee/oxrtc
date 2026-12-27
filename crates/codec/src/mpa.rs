//! MPEG-1/2/2.5 audio, layers I to III (ISO/IEC 11172-3, 13818-3): the frame
//! header, a frame's length and duration, and the resynchronisation of a byte
//! stream that has ID3v2 tags, an Xing or Info frame or garbage in it (MPG2).

use oxrtc_core::{CodecParams, ParamsError};

/// The most bytes [`find_sync`] reads looking for a frame.
pub const MAX_SCAN: usize = 64 * 1024;
/// The most frames one [`split_frames`] call reports.
pub const MAX_FRAMES: usize = 8192;
/// Confirming headers [`find_sync`] wants after the first one (fewer at the end of the data).
const CONFIRM: usize = 3;

/// The MPEG version of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// MPEG-1.
    V1,
    /// MPEG-2 (low sampling frequencies).
    V2,
    /// The unofficial MPEG-2.5 (lower still).
    V25,
}

/// The layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// Layer I.
    One,
    /// Layer II (MP2).
    Two,
    /// Layer III (MP3).
    Three,
}

impl Layer {
    /// The layer's number, 1 to 3.
    pub fn number(self) -> u8 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Three => 3,
        }
    }
}

/// How the channels are coded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelMode {
    /// Two independent channels coded as one stereo pair.
    Stereo,
    /// Joint stereo.
    JointStereo,
    /// Two unrelated channels.
    DualChannel,
    /// One channel.
    Mono,
}

/// A parsed frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// MPEG version.
    pub version: Version,
    /// Layer.
    pub layer: Layer,
    /// Whether a 16-bit CRC follows the header (the protection bit is 0).
    pub crc: bool,
    /// Bit rate in bit/s.
    pub bit_rate: u32,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// The padding bit.
    pub padding: bool,
    /// Channel mode.
    pub mode: ChannelMode,
}

const RATE_V1: [u32; 3] = [44_100, 48_000, 32_000];
const BITRATES: [[u16; 14]; 5] = [
    [32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448], // V1 layer I
    [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],    // V1 layer II
    [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],     // V1 layer III
    [32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],    // V2 and V2.5 layer I
    [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],         // V2 and V2.5 layers II and III
];

impl Header {
    /// Samples per channel in a frame: 384, 1152 or 576.
    pub fn samples(&self) -> u32 {
        match (self.layer, self.version) {
            (Layer::One, _) => 384,
            (Layer::Three, Version::V2 | Version::V25) => 576,
            _ => 1152,
        }
    }

    /// The frame's length in bytes, header and padding included.
    pub fn frame_len(&self) -> usize {
        let pad = usize::from(self.padding);
        let (rate, bits) = (self.sample_rate.max(1) as usize, self.bit_rate as usize);
        match self.layer {
            Layer::One => (12 * bits / rate + pad) * 4,
            Layer::Two => 144 * bits / rate + pad,
            Layer::Three if self.version == Version::V1 => 144 * bits / rate + pad,
            Layer::Three => 72 * bits / rate + pad,
        }
    }

    /// Channels: 1 for mono, otherwise 2.
    pub fn channels(&self) -> u8 {
        if self.mode == ChannelMode::Mono { 1 } else { 2 }
    }

    /// The bytes of the side information of a Layer III frame (and the offset
    /// of its `Xing`/`Info` tag after the header and CRC), 0 for other layers.
    fn side_info(&self) -> usize {
        match (self.layer, self.version, self.mode) {
            (Layer::Three, Version::V1, ChannelMode::Mono) => 17,
            (Layer::Three, Version::V1, _) => 32,
            (Layer::Three, _, ChannelMode::Mono) => 9,
            (Layer::Three, _, _) => 17,
            _ => 0,
        }
    }

    /// The parameters the core carries.
    pub fn params(&self) -> Result<CodecParams, ParamsError> {
        CodecParams::mpeg_audio(self.layer.number(), self.version != Version::V1, self.sample_rate)
    }
}

/// Reads a frame header at the start of `data`; `None` when the syncword, a
/// reserved value or a free-format or invalid bit rate says it is not one.
pub fn parse_header(data: &[u8]) -> Option<Header> {
    let [b0, b1, b2, b3] = *data.first_chunk::<4>()?;
    if b0 != 0xFF || b1 & 0xE0 != 0xE0 {
        return None;
    }
    let version = match (b1 >> 3) & 3 {
        0 => Version::V25,
        2 => Version::V2,
        3 => Version::V1,
        _ => return None,
    };
    let layer = match (b1 >> 1) & 3 {
        1 => Layer::Three,
        2 => Layer::Two,
        3 => Layer::One,
        _ => return None,
    };
    let rate_index = usize::from((b2 >> 2) & 3);
    let divisor = match version {
        Version::V1 => 1,
        Version::V2 => 2,
        Version::V25 => 4,
    };
    let sample_rate = RATE_V1.get(rate_index)? / divisor;
    let bit_index = usize::from(b2 >> 4).checked_sub(1).filter(|&i| i < 14)?; // 0 is free format, 15 invalid
    let row = match (version, layer) {
        (Version::V1, Layer::One) => 0,
        (Version::V1, Layer::Two) => 1,
        (Version::V1, Layer::Three) => 2,
        (_, Layer::One) => 3,
        _ => 4,
    };
    let bit_rate = u32::from(*BITRATES.get(row)?.get(bit_index)?) * 1000;
    let mode = match b3 >> 6 {
        0 => ChannelMode::Stereo,
        1 => ChannelMode::JointStereo,
        2 => ChannelMode::DualChannel,
        _ => ChannelMode::Mono,
    };
    Some(Header { version, layer, crc: b1 & 1 == 0, bit_rate, sample_rate, padding: b2 & 2 != 0, mode })
}

/// Bytes an ID3v2 tag at the start of `data` takes, header and footer included.
pub fn id3v2_len(data: &[u8]) -> Option<usize> {
    let [i, d, three, _, _, flags, s0, s1, s2, s3] = *data.first_chunk::<10>()?;
    if [i, d, three] != *b"ID3" || [s0, s1, s2, s3].iter().any(|b| b & 0x80 != 0) {
        return None;
    }
    let size = (usize::from(s0) << 21) | (usize::from(s1) << 14) | (usize::from(s2) << 7) | usize::from(s3);
    Some(10 + size + if flags & 0x10 != 0 { 10 } else { 0 })
}

/// Whether the frame at the start of `frame` is the `Xing`/`Info` frame an
/// encoder puts first: a frame of silence that carries the seek table and no sound.
pub fn is_info_frame(frame: &[u8], header: &Header) -> bool {
    let at = 4 + if header.crc { 2 } else { 0 } + header.side_info();
    header.layer == Layer::Three && frame.get(at..at + 4).is_some_and(|tag| tag == b"Xing" || tag == b"Info")
}

/// The offset of the first frame of `data` that is followed by [`CONFIRM`]
/// frames of the same version, layer and sample rate (fewer when the data ends
/// first, but at least the frame itself whole), looking at most [`MAX_SCAN`] bytes in.
pub fn find_sync(data: &[u8]) -> Option<usize> {
    let limit = data.len().min(MAX_SCAN);
    (0..limit).find(|&start| confirmed(data, start))
}

fn confirmed(data: &[u8], start: usize) -> bool {
    let Some(first) = data.get(start..).and_then(parse_header) else { return false };
    let (mut at, mut current) = (start, first);
    for seen in 0..CONFIRM {
        let Some(next) = at.checked_add(current.frame_len()) else { return false };
        let Some(tail) = data.get(next..) else {
            return seen > 0; // a last frame that is cut is fine once a frame before it was confirmed
        };
        if tail.is_empty() || tail.starts_with(b"TAG") || tail.starts_with(b"ID3") {
            return true;
        }
        match parse_header(tail) {
            Some(h) if h.version == first.version && h.layer == first.layer && h.sample_rate == first.sample_rate => {
                at = next;
                current = h;
            }
            _ => return false,
        }
    }
    true
}

/// A frame found in a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Where it starts.
    pub offset: usize,
    /// Its length in bytes.
    pub len: usize,
    /// Its header.
    pub header: Header,
}

/// The whole frames of `data`, in order, at most [`MAX_FRAMES`]: an ID3v2 tag
/// and an `Xing`/`Info` frame are skipped, bytes between frames are resynchronised
/// past ([`find_sync`]), and a last frame that is cut is left out.
pub fn split_frames(data: &[u8]) -> Vec<Frame> {
    let mut frames: Vec<Frame> = Vec::new();
    let mut at = id3v2_len(data).unwrap_or(0);
    // The end and header of the last frame read (the Info frame counts: it is a frame).
    let mut last: Option<(usize, Header)> = None;
    while frames.len() < MAX_FRAMES {
        let Some(tail) = data.get(at..).filter(|t| !t.is_empty()) else { break };
        // Right after a frame the next header is taken as it stands when it agrees with the last
        // one; anywhere else (the start, a gap) it takes confirming headers to believe a sync.
        let in_step = last.is_some_and(|(end, prev)| {
            end == at
                && parse_header(tail).is_some_and(|h| {
                    h.version == prev.version && h.layer == prev.layer && h.sample_rate == prev.sample_rate
                })
        });
        let Some(skip) = (if in_step { Some(0) } else { find_sync(tail) }) else { break };
        at += skip;
        let Some(header) = data.get(at..).and_then(parse_header) else { break };
        let len = header.frame_len();
        let Some(frame) = data.get(at..at + len) else { break };
        if !is_info_frame(frame, &header) {
            frames.push(Frame { offset: at, len, header });
        }
        at += len;
        last = Some((at, header));
    }
    frames
}

/// A frame's duration in units of `clock_rate` as an exact rational: the whole
/// ticks a run of `count` frames takes, so a clock that does not divide 1152
/// samples (90 kHz over 44.1 kHz: 2351.02 ticks) does not drift.
pub fn ticks(samples: u64, count: u64, sample_rate: u32, clock_rate: u32) -> u64 {
    let rate = u64::from(sample_rate.max(1));
    samples.saturating_mul(count).saturating_mul(u64::from(clock_rate)) / rate
}

#[cfg(test)]
mod tests;
