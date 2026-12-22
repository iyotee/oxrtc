//! Opus and G.711 read back from MPEG-TS.
//!
//! Opus (stream type `0x06` with the `Opus` registration): each packet sits
//! behind a control header (the Opus project's "Encapsulation of Opus in
//! MPEG-2 Transport Stream", 6.1), several to a PES; each is dated one packet
//! after the one before, by the duration its table of contents gives
//! (RFC 6716, 3.1), at 48 kHz. G.711 (`0x90` A-law and `0x91` mu-law, as Tapo
//! cameras write them): one byte a sample at 8 kHz, dated by sample count from
//! the last PES that had a time.

use bytes::Bytes;
use oxrtc_core::{Codec, TrackInfo};

use crate::es_read::{EsReader, Out, Stamp, Timeline, Unit};
use crate::program::StreamInfo;
use crate::source_types::SourceCounters;

/// The Opus extension descriptor's tag after the extension tag byte `0x7F`:
/// its body is `0x80` then the channel configuration code.
const OPUS_EXTENSION: u8 = 0x80;

/// Most G.711 samples in one frame (half a second).
const MAX_G711_FRAME: usize = 4000;

/// The longest an Opus packet can last: 120 ms of 48 kHz samples.
const MAX_OPUS_SAMPLES: u32 = 5760;

/// The samples at 48 kHz an Opus packet lasts (RFC 6716, 3.1), or `None` for
/// a packet that is empty, lacks its frame count or claims more than 120 ms.
pub(crate) fn opus_samples(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    // Tenths of a millisecond: 2.5 ms is the shortest frame.
    let tenths: u32 = match config {
        0 | 4 | 8 => 100,
        1 | 5 | 9 => 200,
        2 | 6 | 10 => 400,
        3 | 7 | 11 => 600,
        12 | 14 => 100,
        13 | 15 => 200,
        _ => match config & 3 {
            0 => 25,
            1 => 50,
            2 => 100,
            _ => 200,
        },
    };
    let frames: u32 = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(*packet.get(1)? & 0x3F),
    };
    let samples = tenths * frames * 48 / 10;
    (frames > 0 && samples <= MAX_OPUS_SAMPLES).then_some(samples)
}

/// Opus.
#[derive(Debug)]
pub(crate) struct Opus {
    channels: u16,
    line: Timeline,
    announced: bool,
    dead: bool,
}

impl Opus {
    pub(crate) fn new(stream: &StreamInfo) -> Self {
        // The channel configuration code of the extension descriptor: 1 mono, 2
        // stereo, 0 two mono channels; the rest are layouts the browser's
        // Opus does not take. No descriptor: stereo.
        let code = stream.descriptor(0x7F).and_then(|body| match body {
            [OPUS_EXTENSION, code, ..] => Some(*code),
            _ => None,
        });
        let channels = match code {
            None | Some(0 | 2) => Some(2),
            Some(1) => Some(1),
            Some(_) => None,
        };
        Self { channels: channels.unwrap_or(0), line: Timeline::default(), announced: false, dead: channels.is_none() }
    }
}

/// The packet a control header at the head of `data` frames: its payload and
/// the bytes the header and payload take, or `None` when it is not one or is
/// cut short.
fn packet(data: &[u8]) -> Option<(&[u8], usize)> {
    let &[b0, b1, ..] = data else { return None };
    // control_header_prefix: 11 bits of 1.
    if b0 != 0x7F || b1 & 0xE0 != 0xE0 {
        return None;
    }
    let (start_trim, end_trim, extension) = (b1 & 0x10 != 0, b1 & 0x08 != 0, b1 & 0x04 != 0);
    let mut at = 2usize;
    let mut size = 0usize;
    loop {
        let byte = *data.get(at)?;
        at += 1;
        size += usize::from(byte);
        if byte != 0xFF {
            break;
        }
        if size > 0x4_0000 {
            return None;
        }
    }
    at += 2 * usize::from(start_trim) + 2 * usize::from(end_trim);
    if extension {
        at += 1 + usize::from(*data.get(at)?);
    }
    let end = at.checked_add(size)?;
    Some((data.get(at..end)?, end))
}

impl EsReader for Opus {
    fn push(&mut self, stamp: Stamp, data: &[u8], out: &mut Vec<Out>, tally: &mut SourceCounters) {
        if self.dead {
            if !self.announced {
                self.announced = true;
                out.push(Out::Unreadable("Opus beyond two channels"));
            }
            return;
        }
        if let Some(pts) = stamp.pts {
            self.line.start(pts);
        }
        let mut rest = data;
        while !rest.is_empty() {
            let Some((payload, used)) = packet(rest) else {
                tally.audio_garbage_bytes += rest.len() as u64;
                return;
            };
            rest = rest.get(used..).unwrap_or_default();
            let Some(samples) = opus_samples(payload) else {
                tally.bad_audio_frames += 1;
                continue;
            };
            let Some((pts, offset)) = self.line.next(i64::from(samples)) else {
                tally.untimed += 1;
                continue;
            };
            if !self.announced {
                self.announced = true;
                out.push(Out::Track(TrackInfo::audio(Codec::Opus, 48_000, self.channels)));
            }
            out.push(Out::Unit(Unit {
                pts,
                dts: None,
                offset,
                keyframe: true,
                recovery_point: false,
                data: Bytes::copy_from_slice(payload),
            }));
        }
    }

    fn finish(&mut self, _out: &mut Vec<Out>, _tally: &mut SourceCounters) {}

    fn reset(&mut self, _out: &mut Vec<Out>, _tally: &mut SourceCounters) {
        self.line.reset();
    }
}

/// G.711.
#[derive(Debug)]
pub(crate) struct G711 {
    codec: Codec,
    line: Timeline,
    announced: bool,
}

impl G711 {
    pub(crate) fn new(a_law: bool) -> Self {
        Self { codec: if a_law { Codec::Pcma } else { Codec::Pcmu }, line: Timeline::default(), announced: false }
    }
}

impl EsReader for G711 {
    fn push(&mut self, stamp: Stamp, data: &[u8], out: &mut Vec<Out>, tally: &mut SourceCounters) {
        if let Some(pts) = stamp.pts {
            self.line.start(pts);
        }
        for chunk in data.chunks(MAX_G711_FRAME) {
            let Some((pts, offset)) = self.line.next(chunk.len() as i64) else {
                tally.untimed += 1;
                continue;
            };
            if !self.announced {
                self.announced = true;
                out.push(Out::Track(TrackInfo::audio(self.codec, 8000, 1)));
            }
            out.push(Out::Unit(Unit {
                pts,
                dts: None,
                offset,
                keyframe: true,
                recovery_point: false,
                data: Bytes::copy_from_slice(chunk),
            }));
        }
    }

    fn finish(&mut self, _out: &mut Vec<Out>, _tally: &mut SourceCounters) {}

    fn reset(&mut self, _out: &mut Vec<Out>, _tally: &mut SourceCounters) {
        self.line.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packets_duration_is_its_tocs() {
        // CELT 20 ms, one frame; SILK 60 ms; two frames of 10 ms; code 3 with its count.
        assert_eq!(opus_samples(&[0xF8]), Some(960));
        assert_eq!(opus_samples(&[0x18]), Some(2880));
        assert_eq!(opus_samples(&[0x08]), Some(960));
        assert_eq!(opus_samples(&[0x09]), Some(1920));
        assert_eq!(opus_samples(&[0xFB, 3]), Some(2880));
        assert_eq!(opus_samples(&[0xFB, 0]), None);
        assert_eq!(opus_samples(&[0xFB]), None);
        assert_eq!(opus_samples(&[]), None);
        // 48 frames of 2.5 ms are 120 ms; 49 are too long.
        assert_eq!(opus_samples(&[0xC3, 48]), Some(5760));
        assert_eq!(opus_samples(&[0xC3, 49]), None);
    }

    #[test]
    fn a_control_header_frames_a_packet() {
        let data = [0x7F, 0xE0, 3, 1, 2, 3, 0x7F, 0xF4, 1, 0xAA, 0xBB, 1, 0xCC, 9];
        let (first, used) = packet(&data).unwrap();
        assert_eq!((first, used), (&[1, 2, 3][..], 6));
        // Trim fields and an extension are skipped: 2 + 1 size + 2 trim + 1 + 1 ext, then the packet.
        let (second, _) = packet(data.get(6..).unwrap()).unwrap();
        assert_eq!(second, &[9][..]);
        // A size of 255 runs on; a cut one is refused.
        let mut long = vec![0x7F, 0xE0, 0xFF, 5];
        long.resize(4 + 260, 7);
        assert_eq!(packet(&long).map(|(p, _)| p.len()), Some(260));
        assert!(packet(&long[..100]).is_none());
        assert!(packet(&[0x7E, 0xE0, 1, 0]).is_none());
    }
}
