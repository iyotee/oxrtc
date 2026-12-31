//! The source's harness: a program whose streams and PES the input chooses,
//! with packets lost, repeated and flagged, read whole and in pieces with
//! small bounds. Every frame must be what its track says, within the bounds,
//! the same in any pieces.

use oxrtc_core::frame::NalUnits;
use oxrtc_core::{Codec, TrackInfo};

use super::demux::{damage, tight};
use crate::source_fixtures::{Bits, annex_b, idr, p_slice, pps, sps};
use crate::testgen::{Gen, bytes, pat, pes, pmt};
use crate::{SourceEvent, SourceLimits, TsSource};

const V: u16 = 0x100;
const A: u16 = 0x101;

/// The bounds of a short input.
fn limits() -> SourceLimits {
    SourceLimits {
        demux: tight(),
        probe_ms: 200,
        video_probe_ms: 800,
        probe_bytes: 64 * 1024,
        max_au_bytes: 8192,
        max_units_per_au: 64,
    }
}

fn read(data: &[u8], chunk: usize) -> Vec<SourceEvent> {
    let mut source = TsSource::with_limits(limits());
    let mut events = Vec::new();
    for piece in data.chunks(chunk.max(1)) {
        source.push(piece, &mut events);
    }
    source.finish(&mut events);
    events
}

/// What the events of one read must hold.
fn check(events: &[SourceEvent], limits: &SourceLimits) -> Result<(), String> {
    let mut tracks: Vec<TrackInfo> = Vec::new();
    for event in events {
        match event {
            SourceEvent::Tracks(list) => {
                for t in list {
                    t.params.validate().map_err(|e| format!("a track with params that do not validate: {e}"))?;
                }
                tracks.clone_from(list);
            }
            SourceEvent::TrackChanged { track, info } => {
                let slot = tracks.get_mut(usize::from(*track)).ok_or("a track changed that is not one")?;
                info.params.validate().map_err(|e| format!("changed params that do not validate: {e}"))?;
                *slot = info.clone();
            }
            SourceEvent::Frame { track, pts, dts, keyframe, data, .. } => {
                let info = tracks.get(usize::from(*track)).ok_or("a frame before its track, or of none")?;
                if *pts < 0 || dts.is_some_and(|d| d < 0) {
                    return Err(format!("a negative time: {pts} {dts:?}"));
                }
                if dts.is_some_and(|d| d > *pts) {
                    return Err(format!("a picture decoded after it is shown: {pts} {dts:?}"));
                }
                if data.is_empty() || data.len() > crate::MAX_FRAME_BYTES {
                    return Err(format!("a frame of {} bytes", data.len()));
                }
                if matches!(info.codec, Codec::H264 | Codec::H265) {
                    oxrtc_core::frame::validate_avcc(data).map_err(|e| format!("a picture that is not AVCC: {e}"))?;
                    if data.len() > limits.max_au_bytes * 4 {
                        return Err(format!("a picture of {} bytes over its bound", data.len()));
                    }
                    if *keyframe {
                        let kinds: Vec<u8> = NalUnits::new(data)
                            .map(|n| {
                                n.first()
                                    .map_or(0, |b| if info.codec == Codec::H264 { b & 0x1F } else { (b >> 1) & 0x3F })
                            })
                            .collect();
                        let sets: &[u8] = if info.codec == Codec::H264 { &[7, 8] } else { &[32, 33, 34] };
                        if !sets.iter().all(|s| kinds.contains(s)) {
                            return Err(format!("a keyframe without its parameter sets: {kinds:?}"));
                        }
                    }
                } else if !*keyframe {
                    return Err("an audio frame that is not a point to start at".to_owned());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// One input read whole and in pieces: the same events, and each holds.
fn check_input(input: &[u8], chunk: usize) -> Result<(), String> {
    let whole = read(input, input.len().max(1));
    let pieces = read(input, chunk);
    if whole != pieces {
        let at = whole.iter().zip(&pieces).position(|(a, b)| a != b).unwrap_or(whole.len().min(pieces.len()));
        return Err(format!(
            "the pieces: {} events against {}, the first difference at {at}",
            whole.len(),
            pieces.len(),
        ));
    }
    check(&whole, &limits())
}

/// Any bytes into the source, as they are and behind real tables.
pub fn source_bytes(data: &[u8]) -> Result<(), String> {
    let chunk = 1 + data.first().map_or(0, |b| usize::from(*b)) * 3;
    check_input(data, chunk)?;
    let synced: Vec<u8> = data
        .chunks(188)
        .flat_map(|c| {
            let mut p = c.to_vec();
            p.resize(188, 0xFF);
            if let Some(b) = p.first_mut() {
                *b = 0x47;
            }
            p
        })
        .collect();
    check_input(&synced, chunk)?;
    built(data)
}

fn h265_sps() -> Vec<u8> {
    let hex = "420101016000000300900000030000030078a003c08010e596566924caf0168080000003008000000c84";
    (0..hex.len()).step_by(2).filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect()
}

/// A picture the input shapes: the real parameter sets and slices when the
/// operation asks, its bytes as NAL units after them, or the bytes alone.
fn picture(h265: bool, op: u8, body: &[u8]) -> Vec<u8> {
    let (frame, size) = (u32::from(op >> 4), body.len());
    let mut nals: Vec<Vec<u8>> = Vec::new();
    if op & 0x20 != 0 {
        if op & 0x40 != 0 {
            if h265 {
                nals.extend([
                    vec![0x40, 1, 0x0C, 1],
                    h265_sps(),
                    vec![0x44, 1, 0xC1],
                    [vec![0x26, 1, 0xAF], body.to_vec()].concat(),
                ]);
            } else {
                nals.extend([sps(), pps(), idr(frame, size)]);
            }
        } else if h265 {
            nals.push([vec![0x02, 1, if op & 0x80 != 0 { 0x80 } else { 0 }], body.to_vec()].concat());
        } else {
            nals.push(p_slice(u32::from(op & 0x80 == 0) * 3, frame, size));
        }
    }
    let mut out = annex_b(&nals.iter().map(Vec::as_slice).collect::<Vec<_>>());
    // The input's own bytes: any NAL header, any length, 0xF0 and over made start codes.
    for b in body {
        if *b >= 0xF0 {
            out.extend_from_slice(&[0, 0, 1]);
        } else {
            out.push(*b);
        }
    }
    out
}

fn adts(body: &[u8]) -> Vec<u8> {
    let len = body.len() + 7;
    if len > 0x1FFF {
        return body.to_vec();
    }
    let mut out =
        vec![0xFF, 0xF1, 0x4C, 0x80 | ((len >> 11) & 3) as u8, (len >> 3) as u8, ((len & 7) as u8) << 5 | 0x1F, 0xFC];
    out.extend_from_slice(body);
    out
}

fn latm(body: &[u8]) -> Vec<u8> {
    let mut b = Bits::default();
    // useSameStreamMux 0, version 0, same time framing, one frame, one program, one layer,
    // the AudioSpecificConfig of AAC-LC at 48 kHz in stereo, frame length type 0, fullness, no other data, no CRC.
    b.put(0, 1).put(0, 1).put(1, 1).put(0, 6).put(0, 4).put(0, 3).put(0x1190, 16).put(0, 3).put(0xFF, 8).put(0, 2);
    b.put(body.len().min(254) as u32, 8);
    let mut element = b.align();
    element.extend_from_slice(body.get(..body.len().min(254)).unwrap_or_default());
    let mut out = vec![0x56, 0xE0 | (element.len() >> 8) as u8, element.len() as u8];
    out.extend(element);
    out
}

fn opus(body: &[u8]) -> Vec<u8> {
    let mut packet = vec![0xF8];
    packet.extend_from_slice(body);
    let mut out = vec![0x7F, 0xE0];
    out.resize(2 + packet.len() / 255, 0xFF);
    out.push((packet.len() % 255) as u8);
    out.extend(packet);
    out
}

/// A program of the kinds the input chooses, its PES shaped by the input and
/// damaged, read whole and in pieces.
fn built(data: &[u8]) -> Result<(), String> {
    let Some((&config, rest)) = data.split_first() else { return Ok(()) };
    let Some((&config2, mut rest)) = rest.split_first() else { return Ok(()) };
    let video = [None, Some(0x1Bu8), Some(0x24), Some(0x1B)].get(usize::from(config & 3)).copied().flatten();
    let audio = [None, Some(0x0Fu8), Some(0x11), Some(0x06), Some(0x90), Some(0x91), Some(0x03), Some(0x0F)]
        .get(usize::from((config >> 2) & 7))
        .copied()
        .flatten();
    let opus_desc = [0x05u8, 4, b'O', b'p', b'u', b's', 0x7F, 2, 0x80, 2];
    let mut streams: Vec<(u8, u16, &[u8])> = Vec::new();
    streams.extend(video.map(|t| (t, V, &[][..])));
    streams.extend(audio.map(|t| (t, A, if t == 0x06 { &opus_desc[..] } else { &[][..] })));
    if streams.is_empty() {
        return Ok(());
    }
    let mut g = Gen::default();
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &pmt(1, 0, streams.first().map_or(V, |s| s.1), &streams)));
    while let [op, len, tail @ ..] = rest {
        let (body, after) = tail.split_at(usize::from(*len % 64).saturating_mul(4).min(tail.len()));
        rest = after;
        // As in the demuxer's harness: no sync byte inside a payload.
        let body: Vec<u8> = body.iter().map(|b| if *b == 0x47 { 0x46 } else { *b }).collect();
        let on_video = op & 1 == 0 && video.is_some() || audio.is_none();
        let (pid, id) = if on_video { (V, 0xE0) } else { (A, 0xC0) };
        let payload = match (on_video, audio, video) {
            (true, _, v) => picture(v == Some(0x24), *op, &body),
            (false, Some(0x0F), _) if op & 0x20 != 0 => adts(&body),
            (false, Some(0x11), _) if op & 0x20 != 0 => latm(&body),
            (false, Some(0x06), _) => opus(&body),
            _ => body,
        };
        let time = (u64::from(*len) * 3600).wrapping_add(if op & 0x10 != 0 { 1 << 32 } else { 0 });
        let id = if audio == Some(0x06) && !on_video { 0xBD } else { id };
        let mut made = g.pes(
            pid,
            &pes(id, Some(time), (op & 8 != 0).then_some(time.saturating_sub(3600)), &payload, op & 2 != 0),
            None,
            false,
        );
        damage((op >> 2) & 7, usize::from(*len), &mut made);
        packets.extend(made);
    }
    check_input(&bytes(&packets), 1 + usize::from(config2) * 5)
}
