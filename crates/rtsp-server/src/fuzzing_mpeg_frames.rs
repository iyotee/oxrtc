//! The frames of the MPEG and Dolby round trips (F30 MPG4): the arbitrary
//! bodies of [`super::packetize_roundtrip`] made into frames their parsers
//! read, sent at a payload size the bodies choose, and the same bodies sent as
//! they are (a damaged frame is refused or sent, never a panic, never past the
//! size).

use bytes::{Bytes, BytesMut};
use oxrtc_core::{Codec, CodecParams, Frame, MediaKind, TrackInfo};
use oxrtc_depacketize::TrackDepacketizer;

use super::{MAX_FRAME, depacketizer_spec, escape_into, interleaved_packets};
use crate::packetize::{MAX_PKT_SIZE, MIN_PKT_SIZE, Packetizer, RTP_HEADER};

/// The configuration of a 10 fps MPEG-4 clip of FFmpeg 8.0.1.
const MPEG4_CONFIG: &[u8] = &[
    0, 0, 1, 0xB0, 1, 0, 0, 1, 0xB5, 0x89, 0x13, 0, 0, 1, 0, 0, 0, 1, 0x20, 0, 0xC4, 0x8D, 0x88, 0, 0xCD, 0x0B, 0x04,
    0x24, 0x14, 0x43, 0, 0, 1, 0xB2, b'L', b'a', b'v', b'c', b'6', b'2', b'.', b'1', b'1', b'.', b'1', b'0', b'0',
];
/// The header of an I-VOP of that clip.
const VOP: &[u8] = &[0, 0, 1, 0xB6, 0x10, 0x60];
/// The sequence, GOP and I picture headers of an MPEG-2 clip of FFmpeg 8.0.1.
const MPEG2_HEADERS: &[u8] = &[
    0, 0, 1, 0xB3, 0x16, 0x01, 0x20, 0x13, 0xFF, 0xFF, 0xE0, 0x48, 0, 0, 1, 0xB5, 0x14, 0x8A, 0, 1, 0, 0, 0, 0, 1,
    0xB8, 0, 0x08, 0, 0x40, 0, 0, 1, 0, 0, 0x0F, 0xFF, 0xF8, 0, 0, 1, 0xB5, 0x8F, 0xFF, 0xF3, 0x41, 0x80,
];

/// The most samples of each sound codec a round trip sends.
fn sound_frame(codec: Codec, fill: &[u8]) -> Vec<u8> {
    // MPEG-1 layer II 160 kbit/s at 48 kHz; AC-3 192 kbit/s at 48 kHz; an
    // E-AC-3 independent frame of 400 bytes (stereo, 6 blocks).
    let (header, len): (&[u8], usize) = match codec {
        Codec::MpegAudio => (&[0xFF, 0xFD, 0x94, 0x00], 480),
        Codec::Ac3 => (&[0x0B, 0x77, 0, 0, 0x14, 0x40, 0x40], 768),
        _ => (&[0x0B, 0x77, 0x00, 0xC7, 0x34, 0x80], 400),
    };
    let mut frame = header.to_vec();
    frame.extend(fill.iter().copied().take(len - header.len()));
    frame.resize(len, 0x11);
    frame
}

/// The frame of `codec` made of `bodies`, and its parameters.
fn build(codec: Codec, bodies: &[Vec<u8>]) -> (Vec<u8>, CodecParams) {
    let mut data = Vec::new();
    let mut params = CodecParams::None;
    match codec {
        Codec::Mpeg4Video => {
            params = CodecParams::mpeg4_video(Bytes::from_static(MPEG4_CONFIG)).unwrap_or(CodecParams::None);
            data.extend_from_slice(MPEG4_CONFIG);
            data.extend_from_slice(VOP);
            for body in bodies {
                escape_into(body, &mut data);
            }
        }
        Codec::Mpeg12Video => {
            data.extend_from_slice(MPEG2_HEADERS);
            for (i, body) in bodies.iter().enumerate() {
                // Slice start codes 1, 2, 3...
                data.extend_from_slice(&[0, 0, 1, u8::try_from(i % 0xAF + 1).unwrap_or(1), 0x23]);
                escape_into(body, &mut data);
                data.push(0x80);
            }
        }
        _ => {
            for body in bodies {
                data.extend_from_slice(&sound_frame(codec, body));
            }
        }
    }
    (data, params)
}

fn track(codec: Codec) -> TrackInfo {
    match codec.kind() {
        MediaKind::Video => TrackInfo::video(codec),
        _ => TrackInfo::audio(codec, if codec == Codec::MpegAudio { 90_000 } else { 48_000 }, 2),
    }
}

/// The RTP packets of `frames`, each within `max`.
fn send(codec: Codec, frames: &[Vec<u8>], params: &CodecParams, max: usize) -> Result<Vec<Vec<u8>>, String> {
    let mut packetizer = Packetizer::new(&track(codec), 96, 0).with_max_payload(max);
    let mut wire = BytesMut::new();
    let mut written = 0;
    for data in frames {
        let frame = Frame::new(0, 0, true, Bytes::copy_from_slice(data));
        written += packetizer.packetize(&frame, params, &mut wire);
    }
    let packets: Vec<Vec<u8>> =
        interleaved_packets(&wire)?.into_iter().filter(|(channel, _)| *channel == 0).map(|(_, p)| p).collect();
    if packets.len() != written {
        return Err(format!("{codec:?}: {written} packets reported, {} on the wire", packets.len()));
    }
    if let Some(big) = packets.iter().find(|p| p.len() > RTP_HEADER + max) {
        return Err(format!("{codec:?}: {} byte packet over a payload of {max}", big.len()));
    }
    Ok(packets)
}

/// The round trip of an MPEG or Dolby codec.
pub(super) fn roundtrip(codec: Codec, which: usize, bodies: &[Vec<u8>]) -> Result<(), String> {
    let total: usize = bodies.iter().map(Vec::len).sum();
    let max = MIN_PKT_SIZE + (total.wrapping_mul(131) + bodies.len()) % (MAX_PKT_SIZE - MIN_PKT_SIZE + 1);
    // The bodies as they are: whatever they hold, no panic and no oversize packet.
    send(codec, &[bodies.concat()], &CodecParams::None, max)?;
    if bodies.is_empty() {
        return Ok(());
    }
    let (data, params) = build(codec, bodies);
    let mut frames = vec![data.clone()];
    if codec == Codec::Eac3 {
        // An access unit is handed on when the next begins: one more behind.
        frames.push(sound_frame(codec, &[]));
    }
    let packets = send(codec, &frames, &params, max)?;
    let (spec, _) = depacketizer_spec(which);
    let mut d = TrackDepacketizer::new(spec, codec, MAX_FRAME).map_err(|e| format!("spec: {e}"))?;
    let mut out = Vec::new();
    for packet in &packets {
        d.push(packet, &mut out).map_err(|e| format!("{codec:?} at {max}: our own packet refused: {e}"))?;
    }
    let got: Vec<u8> = out.iter().flat_map(|f| f.data.iter().copied()).collect();
    if got != data {
        return Err(format!("{codec:?} at {max}: sent {} bytes, got {} back", data.len(), got.len()));
    }
    Ok(())
}
