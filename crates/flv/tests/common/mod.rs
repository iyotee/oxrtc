//! What the reader says of a stream of FLV bytes, held against what ffprobe
//! says of the same bytes: every packet's codec, time, size, key flag and a
//! CRC of its data.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::Path;
use std::time::{Duration, Instant};

use bytes::Bytes;
use oxrtc_core::{Codec, Frame, MediaKind, TrackInfo};
use oxrtc_flv::{Demuxer, Event, Limits};

/// CRC-32 (IEEE, reflected), as ffprobe's `-show_data_hash CRC32`.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// What a whole stream reads as.
pub struct Read {
    pub tracks: Vec<TrackInfo>,
    pub frames: Vec<Frame>,
    pub refused: Vec<String>,
}

/// Reads `bytes` in pieces of `piece` bytes.
pub fn read(bytes: &Bytes, piece: usize) -> Read {
    let mut demuxer = Demuxer::new(Limits::default());
    let now = Instant::now();
    let mut events = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let end = bytes.len().min(at + piece);
        demuxer.push(now, bytes.slice(at..end), &mut events).unwrap();
        at = end;
    }
    demuxer.finish(&mut events).unwrap();
    let mut read = Read { tracks: Vec::new(), frames: Vec::new(), refused: Vec::new() };
    for event in events {
        match event {
            Event::Tracks(tracks) | Event::TracksChanged(tracks) => read.tracks = tracks,
            Event::Frame(frame) => {
                assert!(usize::from(frame.track) < read.tracks.len(), "a frame of a track not announced");
                read.frames.push(frame);
            }
            Event::Refused(refusal) => read.refused.push(refusal.to_string()),
            _ => {}
        }
    }
    read
}

/// One packet as ffprobe tells it.
#[derive(Debug)]
pub struct Packet {
    pub video: bool,
    /// Milliseconds.
    pub pts: i64,
    pub size: usize,
    pub key: bool,
    pub crc: u32,
}

pub async fn packets(ffprobe: &Path, file: &str) -> Vec<Packet> {
    let args = [
        "-v",
        "error",
        "-show_packets",
        "-show_data_hash",
        "CRC32",
        "-show_entries",
        "packet=codec_type,pts,size,flags,data_hash",
        "-of",
        "compact=p=0",
        file,
    ];
    let (ok, out, err) = super::tools::run(ffprobe, &args, Duration::from_secs(60)).await;
    assert!(ok, "ffprobe failed: {err}");
    out.lines()
        .filter_map(|line| {
            let field =
                |key: &str| line.trim_end().split('|').find_map(|part| part.strip_prefix(key)?.strip_prefix('='));
            // The script tags are a data stream of their own to ffprobe.
            let video = match field("codec_type")? {
                "video" => true,
                "audio" => false,
                _ => return None,
            };
            Some(Packet {
                video,
                pts: field("pts")?.parse().ok()?,
                size: field("size")?.parse().ok()?,
                key: field("flags")?.starts_with('K'),
                crc: u32::from_str_radix(field("data_hash")?.strip_prefix("CRC32:")?, 16).ok()?,
            })
        })
        .collect()
}

/// The bytes of a frame as they were in the file: linear PCM sent little-endian
/// was swapped into the network order of `L16`.
fn wire_bytes(track: &TrackInfo, frame: &Frame, little_endian: bool) -> Vec<u8> {
    if track.codec == Codec::L16 && little_endian {
        return frame.data.as_chunks::<2>().0.iter().flat_map(|&[a, b]| [b, a]).collect();
    }
    frame.data.to_vec()
}

/// Every frame the reader gave is the packet ffprobe gives, in order, for each
/// kind, and there are as many of each.
pub fn same_as_ffprobe(name: &str, read: &Read, packets: &[Packet], little_endian: bool) {
    for kind in [MediaKind::Video, MediaKind::Audio] {
        let theirs: Vec<&Packet> = packets.iter().filter(|p| p.video == (kind == MediaKind::Video)).collect();
        let ours: Vec<&Frame> = read.frames.iter().filter(|f| read.tracks[usize::from(f.track)].kind == kind).collect();
        assert_eq!(ours.len(), theirs.len(), "{name}: number of {} frames", kind.as_str());
        for (at, (frame, packet)) in ours.iter().zip(&theirs).enumerate() {
            let track = &read.tracks[usize::from(frame.track)];
            let data = wire_bytes(track, frame, little_endian);
            let what = format!("{name}: {} frame {at}", kind.as_str());
            assert_eq!(data.len(), packet.size, "{what}: size");
            assert_eq!(crc32(&data), packet.crc, "{what}: data");
            assert_eq!(frame.pts, packet.pts * i64::from(track.clock_rate) / 1000, "{what}: pts");
            if kind == MediaKind::Video {
                assert_eq!(frame.keyframe, packet.key, "{what}: key flag");
            }
        }
    }
}
