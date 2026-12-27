//! AAC in LATM (ISO/IEC 14496-3, 1.7.3; RFC 3016 section 6): the
//! `StreamMuxConfig` that RTP's `config=` carries and the `AudioMuxElement` of
//! each packet, converted to what the rest of oxrtc carries as [`Codec::Aac`]:
//! raw access units and one `AudioSpecificConfig` (MPG2).
//!
//! One program with one layer, `allStreamsSameTimeFraming` and
//! `frameLengthType` 0 are the shape every AAC encoder writes; the CELP and
//! HVXC shapes, several layers and `audioMuxVersionA` are refused as
//! [`LatmError::Unsupported`], never read wrongly.
//!
//! [`Codec::Aac`]: oxrtc_core::Codec::Aac

use bytes::Bytes;
use oxrtc_core::aac::AudioConfig;

/// The longest `otherData` length escape chain read.
const MAX_OTHER_ESCAPES: u32 = 8;

/// Why a LATM structure was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LatmError {
    /// The bits ended early.
    #[error("the data ends early")]
    Truncated,
    /// A value the standard does not allow.
    #[error("invalid: {0}")]
    Invalid(&'static str),
    /// A valid shape this reader does not carry.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    /// The element reuses a configuration that was never given.
    #[error("no StreamMuxConfig to reuse")]
    NoConfig,
}

/// A bit reader that knows where it is.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn left(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.at)
    }

    fn get(&mut self, n: usize) -> Result<u32, LatmError> {
        if n > 32 || n > self.left() {
            return Err(LatmError::Truncated);
        }
        let mut value = 0u32;
        for _ in 0..n {
            let byte = self.data.get(self.at / 8).copied().ok_or(LatmError::Truncated)?;
            value = (value << 1) | u32::from((byte >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    fn peek(&self, n: usize) -> Option<u32> {
        let mut copy = Bits { data: self.data, at: self.at };
        copy.get(n).ok()
    }

    fn flag(&mut self) -> Result<bool, LatmError> {
        Ok(self.get(1)? == 1)
    }

    fn skip(&mut self, n: usize) -> Result<(), LatmError> {
        if n > self.left() {
            return Err(LatmError::Truncated);
        }
        self.at += n;
        Ok(())
    }

    /// `n` bits from `from` as bytes, zero-padded at the end.
    fn copy(&self, from: usize, n: usize) -> Vec<u8> {
        let mut r = Bits { data: self.data, at: from };
        let mut out = Vec::with_capacity(n.div_ceil(8));
        let mut left = n;
        while left > 0 {
            let take = left.min(8);
            let value = r.get(take).unwrap_or(0);
            out.push(u8::try_from(value << (8 - take)).unwrap_or(0));
            left -= take;
        }
        out
    }

    /// `LatmGetValue()`: 2 bits give the byte count less one, then those bytes.
    fn latm_value(&mut self) -> Result<u32, LatmError> {
        let bytes = self.get(2)? + 1;
        let mut value = 0u32;
        for _ in 0..bytes {
            value = (value << 8) | self.get(8)?;
        }
        Ok(value)
    }
}

/// What a `StreamMuxConfig` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamMuxConfig {
    /// `audioMuxVersion`, 0 or 1.
    pub audio_mux_version: u8,
    /// `numSubFrames`: an element holds this plus one payloads.
    pub num_sub_frames: u8,
    /// The `AudioSpecificConfig`, byte aligned.
    pub asc: Bytes,
    /// What the `AudioSpecificConfig` says ([`oxrtc_core::aac`]).
    pub audio: AudioConfig,
    /// Whether `otherData` follows the payloads.
    pub other_data: bool,
}

fn aot(r: &mut Bits<'_>) -> Result<u32, LatmError> {
    let kind = r.get(5)?;
    if kind == 31 { Ok(32 + r.get(6)?) } else { Ok(kind) }
}

fn frequency(r: &mut Bits<'_>) -> Result<(), LatmError> {
    if r.get(4)? == 15 { r.skip(24) } else { Ok(()) }
}

/// Walks an `AudioSpecificConfig` for its length in bits: the standard puts it
/// inline in version 0, with nothing that says where it ends.
fn asc_bits(r: &mut Bits<'_>) -> Result<(), LatmError> {
    let mut kind = aot(r)?;
    frequency(r)?;
    let channels = r.get(4)?;
    let mut explicit_sbr = false;
    if kind == 5 || kind == 29 {
        explicit_sbr = true;
        frequency(r)?;
        kind = aot(r)?;
    }
    if !matches!(kind, 1..=4 | 6 | 7 | 17 | 19..=23) {
        return Err(LatmError::Unsupported("an audio object type without a GASpecificConfig"));
    }
    r.skip(1)?; // frameLengthFlag
    if r.flag()? {
        r.skip(14)?; // coreCoderDelay
    }
    let extension = r.flag()?;
    if channels == 0 {
        return Err(LatmError::Unsupported("a program config element"));
    }
    if matches!(kind, 6 | 20) {
        r.skip(3)?; // layerNr
    }
    if extension {
        if kind == 22 {
            r.skip(16)?;
        }
        if matches!(kind, 17 | 19 | 20 | 23) {
            r.skip(3)?;
        }
        r.skip(1)?;
    }
    if matches!(kind, 17 | 19..=27) && r.get(2)? > 1 {
        return Err(LatmError::Unsupported("an error protection config"));
    }
    // The implicit SBR signal: sync extension 0x2B7, then the extension object type.
    if !explicit_sbr && r.left() > 15 && r.peek(11) == Some(0x2B7) {
        r.skip(11)?;
        if aot(r)? == 5 && r.flag()? {
            frequency(r)?;
        }
    }
    Ok(())
}

fn stream_mux_config(r: &mut Bits<'_>) -> Result<StreamMuxConfig, LatmError> {
    let audio_mux_version = u8::try_from(r.get(1)?).unwrap_or(0);
    if audio_mux_version == 1 {
        if r.flag()? {
            return Err(LatmError::Unsupported("audioMuxVersionA"));
        }
        r.latm_value()?; // taraBufferFullness
    }
    if !r.flag()? {
        return Err(LatmError::Unsupported("streams without the same time framing"));
    }
    let num_sub_frames = u8::try_from(r.get(6)?).unwrap_or(0);
    if r.get(4)? != 0 || r.get(3)? != 0 {
        return Err(LatmError::Unsupported("more than one program or layer"));
    }
    // Version 1 says how long the config is, version 0 leaves it to the config itself.
    let declared = if audio_mux_version == 1 { Some(r.latm_value()? as usize) } else { None };
    let start = r.at;
    asc_bits(r)?;
    let used = r.at - start;
    if let Some(len) = declared {
        if used > len {
            return Err(LatmError::Invalid("an AudioSpecificConfig longer than its declared length"));
        }
        r.at = start;
        r.skip(len)?;
    }
    let asc = Bytes::from(r.copy(start, used));
    let audio = AudioConfig::parse(&asc).map_err(|_| LatmError::Invalid("an AudioSpecificConfig"))?;
    if r.get(3)? != 0 {
        return Err(LatmError::Unsupported("a frameLengthType other than 0"));
    }
    r.skip(8)?; // latmBufferFullness
    let other_data = r.flag()?;
    if other_data {
        if audio_mux_version == 1 {
            let bits = r.latm_value()? as usize;
            r.skip(bits)?;
        } else {
            for _ in 0..MAX_OTHER_ESCAPES {
                let escape = r.flag()?;
                r.skip(8)?;
                if !escape {
                    break;
                }
            }
        }
    }
    if r.flag()? {
        r.skip(8)?; // crcCheckSum
    }
    Ok(StreamMuxConfig { audio_mux_version, num_sub_frames, asc, audio, other_data })
}

/// Reads a `StreamMuxConfig` that starts at the first bit of `data`: what an
/// SDP's `config=<hex>` carries (`cpresent=0`).
pub fn parse_stream_mux_config(data: &[u8]) -> Result<StreamMuxConfig, LatmError> {
    stream_mux_config(&mut Bits::new(data))
}

/// The payloads of one `AudioMuxElement`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxElement {
    /// The configuration the element carried, when it did (`cpresent=1`).
    pub config: Option<StreamMuxConfig>,
    /// The raw AAC access units: `numSubFrames + 1` of them.
    pub frames: Vec<Bytes>,
}

/// Reads one `AudioMuxElement`. `config_present` is the SDP's `cpresent`: when
/// set the element starts with `useSameStreamMux`, and a configuration it
/// carries replaces `config`; when clear the element is the payloads alone and
/// `config` (from the SDP) must be given.
pub fn parse_audio_mux_element(
    data: &[u8],
    config: Option<&StreamMuxConfig>,
    config_present: bool,
) -> Result<MuxElement, LatmError> {
    let mut r = Bits::new(data);
    let mut carried = None;
    if config_present && !r.flag()? {
        carried = Some(stream_mux_config(&mut r)?);
    }
    let active = carried.as_ref().or(config).ok_or(LatmError::NoConfig)?;
    let mut frames = Vec::with_capacity(usize::from(active.num_sub_frames) + 1);
    for _ in 0..=active.num_sub_frames {
        // PayloadLengthInfo: runs of 255, ended by a smaller byte.
        let mut len = 0usize;
        loop {
            let byte = r.get(8)? as usize;
            len += byte;
            if byte != 255 {
                break;
            }
        }
        if len.saturating_mul(8) > r.left() {
            return Err(LatmError::Truncated);
        }
        frames.push(Bytes::from(r.copy(r.at, len * 8)));
        r.skip(len * 8)?;
    }
    Ok(MuxElement { config: carried, frames })
}

#[cfg(test)]
mod tests;
