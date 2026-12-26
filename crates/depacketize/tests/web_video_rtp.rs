//! The VP8, VP9 and AV1 depacketizers on the RTP the three servers send (F30
//! WEB3): the captures of WEB1 (`tests/data/web_video/<source>__<clip>.json`, the
//! packets FFmpeg's own muxer writes and the ones MediaMTX 1.21.3 and go2rtc
//! 1.9.15 serve a TCP reader): one frame a marker, the first a key frame, the key
//! frames where WEB1 saw them, a stream joined mid-GOP waiting for its key frame.
//! And the elementary streams of `es/<clip>.ivf` (what libvpx and libaom wrote),
//! packetized by FFmpeg's muxer (`rtp/<clip>.rtp`, `bench/web_video/rtp_from_es.py`):
//! every picture comes back byte for byte, in order, with ffprobe's key frame flags.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::num::NonZeroU32;
use std::path::PathBuf;

use oxrtc_codec::av1::obu;
use oxrtc_core::Codec;
use oxrtc_depacketize::{Depacketized, DepacketizerSpec, TrackDepacketizer};
use serde_json::Value;

const SOURCES: [&str; 3] = ["ffmpeg", "mediamtx", "go2rtc"];

fn data() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/web_video")
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
}

/// The frames of an IVF file: a 32-byte header, then (size, pts, data) records.
fn ivf(clip: &str) -> Option<Vec<Vec<u8>>> {
    let bytes = std::fs::read(data().join("es").join(format!("{clip}.ivf"))).ok()?;
    let mut at = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let mut frames = Vec::new();
    while at + 12 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        frames.push(bytes[at + 12..at + 12 + size].to_vec());
        at += 12 + size;
    }
    Some(frames)
}

/// An AV1 unit as the depacketizer hands it on: no temporal delimiter.
fn without_delimiter(tu: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for o in obu::parse_obus(tu).unwrap() {
        if o.kind != obu::TEMPORAL_DELIMITER {
            out.extend_from_slice(o.raw);
        }
    }
    out
}

struct Capture {
    packets: Vec<Vec<u8>>,
    markers: usize,
    key_starts: usize,
    encoding: String,
}

fn load(file: &str) -> Capture {
    let text = std::fs::read_to_string(data().join(file)).unwrap();
    let doc: Value = serde_json::from_str(&text).unwrap();
    let rtpmap = doc["media"][0]["rtpmap"].as_object().unwrap().values().next().unwrap().as_str().unwrap();
    let encoding = rtpmap.split('/').next().unwrap().to_ascii_lowercase();
    let mut capture = Capture { packets: Vec::new(), markers: 0, key_starts: 0, encoding };
    for p in doc["packets"].as_array().unwrap() {
        assert_eq!(p["csrc"].as_u64(), Some(0));
        assert_eq!(p["ext"].as_bool(), Some(false));
        let marker = p["marker"].as_bool().unwrap();
        capture.markers += usize::from(marker);
        capture.key_starts += usize::from(p["keyframe"].as_bool().unwrap() && p["frame_start"].as_bool().unwrap());
        let mut packet = vec![0x80, (u8::from(marker) << 7) | u8::try_from(p["pt"].as_u64().unwrap()).unwrap()];
        packet.extend_from_slice(&u16::try_from(p["seq"].as_u64().unwrap()).unwrap().to_be_bytes());
        packet.extend_from_slice(&u32::try_from(p["ts"].as_u64().unwrap()).unwrap().to_be_bytes());
        packet.extend_from_slice(&u32::try_from(p["ssrc"].as_u64().unwrap()).unwrap().to_be_bytes());
        packet.extend_from_slice(&hex(p["payload"].as_str().unwrap()));
        capture.packets.push(packet);
    }
    capture
}

fn depacketize(capture: &Capture) -> (Vec<Depacketized>, usize, TrackDepacketizer) {
    let codec = match capture.encoding.as_str() {
        "vp8" => Codec::Vp8,
        "vp9" => Codec::Vp9,
        _ => Codec::Av1,
    };
    let spec = DepacketizerSpec {
        media: "video".into(),
        encoding: capture.encoding.clone(),
        clock_rate: NonZeroU32::new(90_000).unwrap(),
        channels: None,
        fmtp: None,
    };
    let mut d = TrackDepacketizer::new(spec, codec, 8 << 20).unwrap();
    let (mut out, mut failures) = (Vec::new(), 0);
    for packet in &capture.packets {
        if d.push(packet, &mut out).is_err() {
            failures += 1;
        }
    }
    (out, failures, d)
}

fn captures() -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(data())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json") && SOURCES.iter().any(|s| n.starts_with(&format!("{s}__"))))
        .collect();
    files.sort();
    files
}

#[test]
fn every_capture_of_every_server_depacketizes_to_the_pictures_of_its_clip() {
    let files = captures();
    assert!(files.len() >= 36, "{} captures", files.len());
    for file in &files {
        let capture = load(file);
        let (out, failures, d) = depacketize(&capture);
        assert_eq!(failures, 0, "{file}");
        // The captures start on a key frame and end on a marker: one frame per marker.
        assert_eq!(out.len(), capture.markers, "{file}");
        assert!(out[0].keyframe && out[0].new_parameters, "{file}");
        assert_eq!(out.iter().filter(|f| f.keyframe).count(), capture.key_starts, "{file}");
        assert!(out.windows(2).all(|w| w[0].pts <= w[1].pts), "{file}");
        assert!(!matches!(d.params(), oxrtc_core::CodecParams::None), "{file}");
    }
}

/// The packets of a `rtp/<clip>.rtp` file: a length of 16 bits, then the packet.
fn rtp_file(clip: &str) -> Option<Vec<Vec<u8>>> {
    let bytes = std::fs::read(data().join("rtp").join(format!("{clip}.rtp"))).ok()?;
    let (mut at, mut packets) = (0, Vec::new());
    while at + 2 <= bytes.len() {
        let len = usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
        packets.push(bytes[at + 2..at + 2 + len].to_vec());
        at += 2 + len;
    }
    assert_eq!(at, bytes.len(), "{clip}: a cut packet");
    Some(packets)
}

#[test]
fn the_clips_come_back_picture_for_picture_through_ffmpegs_muxer() {
    let mut names: Vec<String> = std::fs::read_dir(data().join("es"))
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".ivf").map(str::to_owned))
        .collect();
    names.sort();
    let mut compared = 0;
    for clip in &names {
        let Some(packets) = rtp_file(clip) else {
            panic!("{clip}: no rtp file (python bench/web_video/rtp_from_es.py)")
        };
        let encoding = clip.split('_').next().unwrap().to_owned();
        let capture = Capture { packets, markers: 0, key_starts: 0, encoding: encoding.clone() };
        let (out, failures, _) = depacketize(&capture);
        assert_eq!(failures, 0, "{clip}");
        let frames = ivf(clip).unwrap();
        let want = |tu: &Vec<u8>| if encoding == "av1" { without_delimiter(tu) } else { tu.clone() };
        assert_eq!(out.len(), frames.len(), "{clip}");
        for (i, (got, tu)) in out.iter().zip(&frames).enumerate() {
            assert_eq!(&got.data[..], &want(tu)[..], "{clip}: picture {i}");
        }
        assert!(out[0].keyframe && out[0].new_parameters, "{clip}");
        // ffprobe's key frame flags, picture by picture (when it showed as many pictures).
        let oracle: Value = serde_json::from_str(
            &std::fs::read_to_string(data().join("oracle").join(format!("{clip}.oracle.json"))).unwrap(),
        )
        .unwrap();
        let shown = oracle["frames"].as_array().unwrap();
        if shown.len() == out.len() {
            for (i, (got, probe)) in out.iter().zip(shown).enumerate() {
                assert_eq!(got.keyframe, probe["key_frame"].as_u64() == Some(1), "{clip}: picture {i}");
            }
            compared += 1;
        }
    }
    assert!(names.len() >= 30, "{} clips", names.len());
    assert!(compared >= 20, "{compared} clips compared with ffprobe's key frame flags");
}

#[test]
fn a_capture_cut_in_the_middle_waits_for_its_next_key_frame() {
    for file in captures().iter().filter(|f| f.starts_with("ffmpeg__")) {
        let capture = load(file);
        let (all, _, _) = depacketize(&capture);
        let second_key = all.iter().skip(1).position(|f| f.keyframe);
        // Join after the first picture: nothing comes out until a key frame, and
        // what follows is the rest of the same pictures.
        let mut cut = Capture { packets: Vec::new(), ..capture };
        let packets = load(file).packets;
        let first_end = packets.iter().position(|p| p[1] & 0x80 != 0).unwrap();
        cut.packets = packets[first_end + 1..].to_vec();
        let (out, failures, _) = depacketize(&cut);
        assert_eq!(failures, 0, "{file}");
        match second_key {
            Some(index) => {
                assert!(out[0].keyframe, "{file}");
                assert_eq!(out[0].data, all[index + 1].data, "{file}");
            }
            None => assert!(out.is_empty(), "{file}: {} pictures before any key frame", out.len()),
        }
    }
}

#[test]
fn the_resolution_switch_clips_announce_their_new_size() {
    for file in captures().iter().filter(|f| f.contains("ressw")) {
        let capture = load(file);
        let (out, failures, d) = depacketize(&capture);
        assert_eq!(failures, 0, "{file}");
        let flagged = out.iter().filter(|f| f.new_parameters).count();
        assert!(flagged >= 2, "{file}: {flagged} frames with new parameters");
        assert!(!matches!(d.params(), oxrtc_core::CodecParams::None));
    }
}
