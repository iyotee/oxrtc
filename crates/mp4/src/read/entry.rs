//! A track's first sample entry (`stsd`), read as the file wrote it, and its
//! conversion to the core's [`TrackInfo`] for the entries the writer writes
//! (`avc1`, `hvc1`/`hev1`, `mp4a`, `Opus`, `fLaC`).

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use super::cursor::{Cur, children};
use super::{ReadError, fourcc};

/// Most bytes of a parameter set or a configuration the reader copies out of
/// a box.
const MAX_CONFIG_BYTES: usize = 1 << 16;

/// What a sample entry says, whatever its type.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SampleEntry {
    /// The entry's type: `avc1`, `mp4a`, `ipcm`, `mp4v`...
    pub fourcc: [u8; 4],
    /// Picture width of a visual entry, 0 for any other.
    pub width: u16,
    /// Picture height of a visual entry.
    pub height: u16,
    /// Channels of an audio entry, 0 for any other.
    pub channels: u16,
    /// Sample rate of an audio entry, the integer part of its 16.16 field.
    pub rate: u32,
    /// The type of the configuration box inside the entry (`avcC`, `esds`,
    /// `dfLa`, `pcmC`...), all zero when it has none.
    pub config_kind: [u8; 4],
    /// That box, header included.
    pub config: Vec<u8>,
    /// The object type indication of an `esds` (0x40 AAC, 0x6C JPEG...).
    pub object_type: Option<u8>,
}

/// The configuration box each entry type carries, searched first.
fn config_kind(entry: &[u8; 4]) -> Option<&'static [u8; 4]> {
    Some(match entry {
        b"avc1" | b"avc3" => b"avcC",
        b"hvc1" | b"hev1" => b"hvcC",
        b"mp4a" | b"mp4v" => b"esds",
        b"Opus" => b"dOps",
        b"fLaC" => b"dfLa",
        b"ipcm" | b"fpcm" => b"pcmC",
        _ => return None,
    })
}

impl SampleEntry {
    /// Reads the sample entry box `whole` (header included) of a track whose
    /// handler is `handler`.
    pub(super) fn parse(whole: &[u8], handler: &[u8; 4]) -> Result<Self, ReadError> {
        let entry = super::cursor::parse_box(whole, 0)?;
        let mut out = Self { fourcc: entry.kind, ..Self::default() };
        let mut c = Cur::new(entry.body);
        c.skip(8)?; // reserved, data_reference_index
        match handler {
            b"vide" => {
                c.skip(16)?;
                out.width = c.u16()?;
                out.height = c.u16()?;
                c.skip(50)?;
            }
            b"soun" => {
                // QuickTime's versions 1 and 2 of the audio entry carry more
                // before the fields every version has.
                let version = c.u16()?;
                c.skip(6)?;
                out.channels = c.u16()?;
                c.skip(6)?;
                out.rate = u32::from(c.u16()?);
                c.skip(2)?;
                c.skip(match version {
                    1 => 16,
                    2 => 36,
                    _ => 0,
                })?;
            }
            _ => return Ok(out),
        }
        let tail = c.remainder();
        let base = entry.end.saturating_sub(tail.len());
        let wanted = config_kind(&entry.kind);
        let boxes: Vec<_> = children(tail, base).map_while(Result::ok).collect();
        let found = wanted.and_then(|k| boxes.iter().find(|b| &b.kind == k)).or(boxes.first());
        if let Some(found) = found {
            out.config_kind = found.kind;
            out.config = tail
                .get(found.start.saturating_sub(base)..found.end.saturating_sub(base))
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
            if &found.kind == b"esds" {
                out.object_type = esds(found.body).map(|(object_type, _)| object_type);
            }
        }
        Ok(out)
    }

    /// The body of the configuration box (after its header).
    fn config_body(&self, kind: &[u8; 4]) -> Result<&[u8], ReadError> {
        if &self.config_kind != kind {
            return Err(ReadError::invalid("sample entry", "no configuration box of the kind its type needs"));
        }
        self.config.get(8..).ok_or_else(ReadError::short)
    }

    /// The core's track for this entry, with `timescale` as its clock, or
    /// [`ReadError::UnsupportedEntry`] for a type the writer does not write.
    pub(super) fn track_info(&self, timescale: u32) -> Result<TrackInfo, ReadError> {
        let video = |codec, params| {
            let mut info = TrackInfo::video(codec).with_params(params);
            info.clock_rate = timescale;
            info
        };
        match &self.fourcc {
            b"avc1" | b"avc3" => {
                let (sps, pps) = avcc(self.config_body(b"avcC")?)?;
                let params = match (sps, pps) {
                    (Some(sps), Some(pps)) => CodecParams::H264 { sps, pps },
                    _ => CodecParams::None,
                };
                Ok(video(Codec::H264, params))
            }
            b"hvc1" | b"hev1" => {
                let params = hvcc(self.config_body(b"hvcC")?)?;
                Ok(video(Codec::H265, params))
            }
            b"mp4a" => {
                let (object_type, specific) =
                    esds(self.config_body(b"esds")?).ok_or(ReadError::invalid("esds", "no decoder configuration"))?;
                // MPEG-4 audio, and the MPEG-2 AAC profiles that carry the same payload.
                if !matches!(object_type, 0x40 | 0x66..=0x68) || specific.is_empty() {
                    return Err(ReadError::UnsupportedEntry(self.fourcc));
                }
                let mut info = TrackInfo::audio(Codec::Aac, timescale, self.channels)
                    .with_params(CodecParams::Aac { config: Bytes::copy_from_slice(&specific) });
                info.clock_rate = timescale;
                Ok(info)
            }
            b"Opus" => {
                let body = self.config_body(b"dOps")?;
                let channels = u16::from(*body.get(1).ok_or_else(ReadError::short)?);
                Ok(TrackInfo::audio(Codec::Opus, timescale, channels))
            }
            b"fLaC" => {
                let streaminfo = dfla(self.config_body(b"dfLa")?)?;
                let channels = u16::from((streaminfo.get(12).copied().unwrap_or(0) >> 1 & 7) + 1);
                Ok(TrackInfo::audio(Codec::Flac, timescale, channels).with_params(CodecParams::Flac { streaminfo }))
            }
            _ => Err(ReadError::UnsupportedEntry(self.fourcc)),
        }
    }
}

/// The first SPS and PPS of an `avcC` body (ISO/IEC 14496-15, 5.3.3.1).
fn avcc(body: &[u8]) -> Result<(Option<Bytes>, Option<Bytes>), ReadError> {
    let mut c = Cur::new(body);
    c.skip(5)?;
    let count = usize::from(c.u8()? & 0x1f);
    let sps = first_set(&mut c, count)?;
    let count = usize::from(c.u8()?);
    Ok((sps, first_set(&mut c, count)?))
}

/// The first of `count` length-prefixed parameter sets.
fn first_set(c: &mut Cur<'_>, count: usize) -> Result<Option<Bytes>, ReadError> {
    let mut first = None;
    for _ in 0..count {
        let length = usize::from(c.u16()?);
        let data = c.take(length)?;
        if first.is_none() && !data.is_empty() {
            first = Some(Bytes::copy_from_slice(data));
        }
    }
    Ok(first)
}

/// The VPS, SPS and PPS arrays of an `hvcC` body (ISO/IEC 14496-15, 8.3.3.1).
fn hvcc(body: &[u8]) -> Result<CodecParams, ReadError> {
    let mut c = Cur::new(body);
    c.skip(22)?;
    let arrays = c.u8()?;
    let (mut vps, mut sps, mut pps) = (None, None, None);
    for _ in 0..arrays {
        let kind = c.u8()? & 0x3f;
        for _ in 0..c.u16()? {
            let length = usize::from(c.u16()?);
            let data = Bytes::copy_from_slice(c.take(length)?);
            let slot = match kind {
                32 => &mut vps,
                33 => &mut sps,
                34 => &mut pps,
                _ => continue,
            };
            slot.get_or_insert(data);
        }
    }
    Ok(match (vps, sps, pps) {
        (Some(vps), Some(sps), Some(pps)) => CodecParams::H265 { vps, sps, pps },
        _ => CodecParams::None,
    })
}

/// The object type indication and the decoder specific info of an `esds` body
/// (ISO/IEC 14496-1, 7.2.6): the descriptors are walked, never searched.
pub(super) fn esds(body: &[u8]) -> Option<(u8, Vec<u8>)> {
    let mut c = Cur::new(body);
    c.skip(4).ok()?; // version, flags
    let (tag, length) = descriptor(&mut c)?;
    if tag != 0x03 {
        return None;
    }
    let mut es = Cur::new(c.take(length).ok()?);
    es.skip(2).ok()?; // ES_ID
    let flags = es.u8().ok()?;
    if flags & 0x80 != 0 {
        es.skip(2).ok()?;
    }
    if flags & 0x40 != 0 {
        let url = usize::from(es.u8().ok()?);
        es.skip(url).ok()?;
    }
    if flags & 0x20 != 0 {
        es.skip(2).ok()?;
    }
    let (tag, length) = descriptor(&mut es)?;
    if tag != 0x04 {
        return None;
    }
    let mut decoder = Cur::new(es.take(length).ok()?);
    let object_type = decoder.u8().ok()?;
    decoder.skip(12).ok()?; // stream type, buffer size, bit rates
    let specific = match descriptor(&mut decoder) {
        Some((0x05, length)) if length <= MAX_CONFIG_BYTES => decoder.take(length).ok()?.to_vec(),
        _ => Vec::new(),
    };
    Some((object_type, specific))
}

/// A descriptor's tag and length (1 to 4 bytes of 7 bits, the top one a
/// continuation).
fn descriptor(c: &mut Cur<'_>) -> Option<(u8, usize)> {
    let tag = c.u8().ok()?;
    let mut length = 0usize;
    for _ in 0..4 {
        let byte = c.u8().ok()?;
        length = length << 7 | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some((tag, length));
        }
    }
    None
}

/// The STREAMINFO block of a `dfLa` body: its header is checked, the 34 bytes
/// returned.
fn dfla(body: &[u8]) -> Result<[u8; 34], ReadError> {
    let mut c = Cur::new(body);
    c.skip(4)?; // version, flags
    loop {
        let head = c.u8()?;
        let length = (usize::from(c.u16()?) << 8) | usize::from(c.u8()?);
        let block = c.take(length)?;
        if head & 0x7f == 0 {
            return block.first_chunk::<34>().copied().ok_or(ReadError::invalid("dfLa", "a STREAMINFO under 34 bytes"));
        }
        if head & 0x80 != 0 {
            return Err(ReadError::invalid("dfLa", "no STREAMINFO block"));
        }
    }
}

impl std::fmt::Display for SampleEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", fourcc(&self.fourcc))
    }
}
