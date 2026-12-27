//! The codec configuration boxes of sound: `esds` (ISO/IEC 14496-1 7.2.6.5 and
//! 14496-14), `dOps` (Opus in ISOBMFF 4.3.2) and `dfLa` (FLAC in ISOBMFF 3.3.2).

use bytes::Bytes;

use crate::InitError;
use crate::atoms::Cur;

/// The `objectTypeIndication` of MPEG-4 audio (AAC).
pub const OTI_AAC: u8 = 0x40;

/// What an `esds` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Esds {
    /// `objectTypeIndication` of the decoder config descriptor.
    pub object_type: u8,
    /// The decoder specific info: an `AudioSpecificConfig` for AAC.
    pub config: Bytes,
}

/// The tag, then the length in 1 to 4 bytes of 7 bits each.
fn descriptor<'a>(cur: &mut Cur<'a>) -> Result<(u8, &'a [u8]), InitError> {
    let tag = cur.u8()?;
    let mut len = 0usize;
    for _ in 0..4 {
        let b = cur.u8()?;
        len = (len << 7) | usize::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Ok((tag, cur.take(len)?));
        }
    }
    Err(InitError::Bad("esds descriptor length over four bytes"))
}

/// The body of an `esds`.
pub fn parse_esds(body: &[u8]) -> Result<Esds, InitError> {
    let mut cur = Cur::new(body, "esds");
    cur.full()?;
    let (tag, es) = descriptor(&mut cur)?;
    if tag != 3 {
        return Err(InitError::Bad("esds without an ES descriptor"));
    }
    let mut es = Cur::new(es, "esds ES descriptor");
    es.skip(2)?; // ES_ID
    let flags = es.u8()?;
    if flags & 0x80 != 0 {
        es.skip(2)?; // dependsOn_ES_ID
    }
    if flags & 0x40 != 0 {
        let url = usize::from(es.u8()?);
        es.skip(url)?;
    }
    if flags & 0x20 != 0 {
        es.skip(2)?; // OCR_ES_ID
    }
    let (tag, dc) = descriptor(&mut es)?;
    if tag != 4 {
        return Err(InitError::Bad("esds without a decoder config descriptor"));
    }
    let mut dc = Cur::new(dc, "esds decoder config");
    let object_type = dc.u8()?;
    dc.skip(12)?; // streamType, bufferSizeDB, maxBitrate, avgBitrate
    let config = if dc.left() == 0 {
        Bytes::new()
    } else {
        let (tag, info) = descriptor(&mut dc)?;
        if tag == 5 { Bytes::copy_from_slice(info) } else { Bytes::new() }
    };
    Ok(Esds { object_type, config })
}

/// What a `dOps` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpusConfig {
    /// `OutputChannelCount`.
    pub channels: u8,
    /// Samples at 48 kHz to drop from the start of the decoded stream.
    pub pre_skip: u16,
    /// `ChannelMappingFamily`: 0 is mono or stereo.
    pub mapping_family: u8,
}

/// The body of a `dOps`.
pub fn parse_dops(body: &[u8]) -> Result<OpusConfig, InitError> {
    let mut cur = Cur::new(body, "dOps");
    if cur.u8()? != 0 {
        return Err(InitError::Bad("dOps version is not 0"));
    }
    let channels = cur.u8()?;
    let pre_skip = cur.u16()?;
    cur.skip(6)?; // InputSampleRate, OutputGain
    let mapping_family = cur.u8()?;
    Ok(OpusConfig { channels, pre_skip, mapping_family })
}

/// What a `dfLa` holds: the STREAMINFO block and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlacConfig {
    /// The 34 bytes of STREAMINFO.
    pub streaminfo: [u8; 34],
    /// Sample rate, from its 20 bits.
    pub sample_rate: u32,
    /// Channels, from its 3 bits.
    pub channels: u8,
}

/// The body of a `dfLa`: a full box, then FLAC metadata blocks.
pub fn parse_dfla(body: &[u8]) -> Result<FlacConfig, InitError> {
    let mut cur = Cur::new(body, "dfLa");
    cur.full()?;
    while cur.left() > 0 {
        let head = cur.u8()?;
        let len = cur.take(3)?.iter().fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
        let block = cur.take(len)?;
        if head & 0x7F == 0 {
            let info: [u8; 34] = block.try_into().map_err(|_| InitError::Bad("dfLa STREAMINFO is not 34 bytes"))?;
            let word = info.get(10..14).ok_or(InitError::Bad("dfLa STREAMINFO"))?;
            let word = u32::from_be_bytes(word.try_into().map_err(|_| InitError::Bad("dfLa STREAMINFO"))?);
            let sample_rate = word >> 12;
            let channels = u8::try_from((word >> 9) & 7).unwrap_or(0) + 1;
            return Ok(FlacConfig { streaminfo: info, sample_rate, channels });
        }
        if head & 0x80 != 0 {
            break;
        }
    }
    Err(InitError::Bad("dfLa without STREAMINFO"))
}
