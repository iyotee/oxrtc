//! The parsers of `oxrtc-codec` against FFmpeg 8.0.1's `ffprobe` on the MPG1
//! fixtures (`crates/depacketize/tests/data/mpeg`): the elementary streams the
//! planning lane made, and the oracle each one was probed into.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;

use oxrtc_codec::{ac3, klv, latm, mpa, mpeg4v, mpeg12v};
use serde_json::Value;

fn data(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../depacketize/tests/data/mpeg").join(path)
}

fn es(name: &str) -> Vec<u8> {
    std::fs::read(data(&format!("es/{name}"))).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn oracle(clip: &str) -> Value {
    let text = std::fs::read_to_string(data(&format!("oracle/{clip}.oracle.json"))).expect("oracle");
    serde_json::from_str(&text).expect("json")
}

fn frames(oracle: &Value) -> &Vec<Value> {
    oracle["frames"].as_array().expect("frames")
}

fn number(value: &Value) -> i64 {
    value.as_i64().or_else(|| value.as_str().and_then(|s| s.parse().ok())).unwrap_or(-1)
}

#[test]
fn mpeg4_visual_agrees_with_ffprobe() {
    for (clip, file) in [("mpeg4_bf0", "mpeg4_bf0.m4v"), ("mpeg4_bf2", "mpeg4_bf2.m4v")] {
        let (probe, bytes) = (oracle(clip), es(file));
        let config = mpeg4v::parse_config(&bytes).unwrap_or_else(|| panic!("{clip}: no config"));
        let stream = &probe["stream"];
        assert_eq!(i64::from(config.vol.width), number(&stream["width"]), "{clip}");
        assert_eq!(i64::from(config.vol.height), number(&stream["height"]), "{clip}");
        assert_eq!(i64::from(config.profile_level.unwrap_or(0) & 0x0F), number(&stream["level"]), "{clip} level");
        assert_eq!(config.bytes.len() as i64, number(&stream["extradata_size"]), "{clip} extradata");
        assert!(config.params().is_ok(), "{clip}");
        let mut timeline = mpeg4v::Timeline::default();
        let mut vops: Vec<(u64, mpeg4v::VopType)> = mpeg4v::scan_vops(&bytes, &config.vol)
            .iter()
            .map(|v| (timeline.date_at(&config.vol, v), v.vop.kind))
            .collect();
        vops.sort_by_key(|v| v.0); // display order
        let want = frames(&probe);
        assert_eq!(vops.len(), want.len(), "{clip}: picture count");
        for (i, ((time, kind), frame)) in vops.iter().zip(want).enumerate() {
            let letter = match kind {
                mpeg4v::VopType::I => "I",
                mpeg4v::VopType::P => "P",
                mpeg4v::VopType::B => "B",
                mpeg4v::VopType::S => "S",
            };
            assert_eq!(frame["pict_type"].as_str(), Some(letter), "{clip} picture {i}");
            assert_eq!(number(&frame["key_frame"]) == 1, letter == "I", "{clip} key flag {i}");
            // The oracle's clock is 1/1200000: a tick of the layer's resolution.
            let pts = number(&frame["pts"]);
            assert_eq!(pts * i64::from(config.vol.time_resolution) % 1_200_000, 0, "{clip}");
            assert_eq!(
                i64::try_from(*time).unwrap_or(-1),
                pts * i64::from(config.vol.time_resolution) / 1_200_000,
                "{clip} pts {i}"
            );
        }
        if clip == "mpeg4_bf2" {
            let coded: Vec<_> = mpeg4v::scan_vops(&bytes, &config.vol).iter().map(|v| v.vop.kind).collect();
            assert!(coded.contains(&mpeg4v::VopType::B));
        }
    }
}

#[test]
fn mpeg12_video_agrees_with_ffprobe() {
    let clips = [
        ("mpeg1_bf2", "mpeg1_bf2.m1v", false),
        ("mpeg2_prog_bf2", "mpeg2_prog_bf2.m2v", true),
        ("mpeg2_interlaced_bf2", "mpeg2_interlaced_bf2.m2v", true),
        ("mpeg2_422_bf2", "mpeg2_422_bf2.m2v", true),
    ];
    for (clip, file, mpeg2) in clips {
        let (probe, bytes) = (oracle(clip), es(file));
        let stream = &probe["stream"];
        let sequence = mpeg12v::parse_sequence(&bytes).unwrap_or_else(|| panic!("{clip}: no sequence"));
        assert_eq!(sequence.mpeg2, mpeg2, "{clip}");
        assert_eq!(i64::from(sequence.width), number(&stream["width"]), "{clip}");
        assert_eq!(i64::from(sequence.height), number(&stream["height"]), "{clip}");
        let rate = stream["avg_frame_rate"].as_str().unwrap_or("");
        assert_eq!(format!("{}/{}", sequence.frame_rate.0, sequence.frame_rate.1), rate, "{clip} rate");
        assert_eq!(sequence.bytes.len() as i64, number(&stream["extradata_size"]), "{clip} extradata");
        if mpeg2 {
            assert_eq!(i64::from(sequence.profile_level.unwrap_or(0) & 0x0F), number(&stream["level"]), "{clip} level");
        }
        assert!(sequence.params().is_ok(), "{clip}");
        let coded = mpeg12v::scan_pictures(&bytes);
        // Display order: by group (a GOP header opens one), then temporal reference.
        let mut group = 0u32;
        let mut shown: Vec<(u32, u16, &mpeg12v::Picture)> = Vec::new();
        for p in &coded {
            group += u32::from(p.gop.is_some());
            shown.push((group, p.temporal_reference, p));
        }
        shown.sort_by_key(|s| (s.0, s.1));
        let want = frames(&probe);
        assert_eq!(shown.len(), want.len(), "{clip}: picture count");
        for (i, ((_, _, pic), frame)) in shown.iter().zip(want).enumerate() {
            let letter = match pic.kind {
                mpeg12v::PictureType::I => "I",
                mpeg12v::PictureType::P => "P",
                mpeg12v::PictureType::B => "B",
                mpeg12v::PictureType::D => "D",
            };
            assert_eq!(frame["pict_type"].as_str(), Some(letter), "{clip} picture {i}");
            assert_eq!(number(&frame["key_frame"]) == 1, pic.is_key(), "{clip} key {i}");
            if mpeg2 {
                assert_eq!(number(&frame["interlaced_frame"]) == 1, !pic.progressive_frame, "{clip} interlaced {i}");
                assert_eq!(number(&frame["top_field_first"]) == 1, pic.top_field_first, "{clip} tff {i}");
            }
        }
    }
}

#[test]
fn mpeg_audio_agrees_with_ffprobe() {
    let clips = [
        "mp2_24k_mono.mp2",
        "mp2_44k_st.mp2",
        "mp3_cbr_22k_mono.mp3",
        "mp3_cbr_44k_st.mp3",
        "mp3_cbr_48k_st.mp3",
        "mp3_vbr_44k_st.mp3",
    ];
    for file in clips {
        let clip = file.rsplit_once('.').map_or(file, |(name, _)| name);
        let (probe, bytes) = (oracle(clip), es(file));
        let found = mpa::split_frames(&bytes);
        let want = frames(&probe);
        let sizes: Vec<i64> = found.iter().map(|f| f.len as i64).collect();
        let expected: Vec<i64> = want.iter().map(|f| number(&f["pkt_size"])).collect();
        assert_eq!(sizes, expected, "{clip}: frame sizes");
        let stream = &probe["stream"];
        let first = found.first().expect("a frame").header;
        assert_eq!(i64::from(first.sample_rate), number(&stream["sample_rate"]), "{clip}");
        assert_eq!(i64::from(first.channels()), number(&stream["channels"]), "{clip}");
        assert!(first.params().is_ok(), "{clip}");
        if clip.contains("cbr") || clip.starts_with("mp2") {
            assert_eq!(i64::from(first.bit_rate), number(&stream["bit_rate"]), "{clip}");
        }
        // Frames are contiguous: each starts where the last one ends (a tag or Info frame aside, once).
        for pair in found.windows(2) {
            assert_eq!(pair[0].offset + pair[0].len, pair[1].offset, "{clip}");
        }
    }
}

#[test]
fn ac3_and_eac3_agree_with_ffprobe() {
    for (clip, file, eac3) in [
        ("ac3_st", "ac3_st.ac3", false),
        ("ac3_51", "ac3_51.ac3", false),
        ("eac3_st", "eac3_st.eac3", true),
        ("eac3_51", "eac3_51.eac3", true),
    ] {
        let (probe, bytes) = (oracle(clip), es(file));
        let found = ac3::split(&bytes);
        let want = frames(&probe);
        assert_eq!(found.len(), want.len(), "{clip}: frame count");
        let stream = &probe["stream"];
        for (i, (f, frame)) in found.iter().zip(want).enumerate() {
            assert_eq!(f.frame.len() as i64, number(&frame["pkt_size"]), "{clip} frame {i}");
            let raw = &bytes[f.offset..f.offset + f.frame.len()];
            assert!(ac3::crc_ok(raw), "{clip} crc {i}");
            match f.frame {
                ac3::Syncframe::Ac3(a) => {
                    assert!(!eac3, "{clip}");
                    assert_eq!(i64::from(a.channels()), number(&stream["channels"]), "{clip}");
                    assert_eq!(i64::from(a.sample_rate()), number(&stream["sample_rate"]), "{clip}");
                    assert_eq!(i64::from(a.bit_rate()), number(&stream["bit_rate"]), "{clip}");
                    assert!(a.params().is_ok(), "{clip}");
                }
                ac3::Syncframe::Eac3(e) => {
                    assert!(eac3, "{clip}");
                    assert_eq!(i64::from(e.channels()), number(&stream["channels"]), "{clip}");
                    assert_eq!(i64::from(e.sample_rate), number(&stream["sample_rate"]), "{clip}");
                    assert_eq!(e.samples(), 1536, "{clip}");
                    assert!(matches!(ac3::eac3_params(&[e]), Some(Ok(_))), "{clip}");
                    let dec3 = ac3::dec3(&[e]).expect("dec3");
                    let rate = i64::from(u16::from_be_bytes([dec3[0], dec3[1]]) >> 3);
                    assert_eq!(rate * 1000, number(&stream["bit_rate"]), "{clip} data rate");
                }
            }
        }
    }
}

fn base64(text: &str) -> Vec<u8> {
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0u32);
    for byte in text.bytes().filter(|b| *b != b'=') {
        acc = (acc << 6) | u32::try_from(table.iter().position(|t| *t == byte).expect("base64")).expect("small");
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xFF).expect("byte"));
        }
    }
    out
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex")).collect()
}

/// The access units of an ADTS stream: each frame after its 7-byte header (9 with a CRC).
fn adts_units(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut units = Vec::new();
    let mut at = 0;
    while at + 7 <= bytes.len() {
        assert!(bytes[at] == 0xFF && bytes[at + 1] & 0xF0 == 0xF0, "ADTS sync at {at}");
        let len = (usize::from(bytes[at + 3] & 3) << 11)
            | (usize::from(bytes[at + 4]) << 3)
            | usize::from(bytes[at + 5] >> 5);
        let header = if bytes[at + 1] & 1 == 0 { 9 } else { 7 };
        units.push(bytes[at + header..at + len].to_vec());
        at += len;
    }
    units
}

#[test]
fn latm_packets_carry_the_adts_access_units() {
    let capture: Value =
        serde_json::from_str(&std::fs::read_to_string(data("rtp/aac_48k_st.camera.json")).expect("capture"))
            .expect("json");
    let sdp = capture["sdp"].as_str().expect("sdp");
    let config_hex = sdp.split("config=").nth(1).and_then(|t| t.split([';', '\r', '\n']).next()).expect("config=");
    let config = latm::parse_stream_mux_config(&hex(config_hex)).expect("StreamMuxConfig");
    assert_eq!((config.audio.core_rate, config.audio.channel_configuration), (48_000, 2));
    let want = adts_units(&es("aac_48k_st.aac"));
    let mut got: Vec<Vec<u8>> = Vec::new();
    for packet in capture["packets"].as_array().expect("packets") {
        let raw = base64(packet["data"].as_str().expect("data"));
        assert_eq!(raw[0] >> 6, 2, "RTP version");
        let payload = &raw[12 + 4 * usize::from(raw[0] & 0x0F)..];
        let element = latm::parse_audio_mux_element(payload, Some(&config), false).expect("element");
        got.extend(element.frames.iter().map(|f| f.to_vec()));
    }
    assert!(!got.is_empty());
    let shared = got.len().min(want.len());
    assert_eq!(&got[..shared], &want[..shared], "the AUs of the RTP packets are those of the ADTS file");
}

#[test]
fn klv_packets_of_the_transport_streams_validate() {
    for (name, expected_name) in [("klv_async", true), ("klv_sync", true)] {
        let ts = std::fs::read(data(&format!("klv/{name}.ts"))).expect("ts");
        let mut count = 0;
        for packet in ts.chunks(188).filter(|p| p.len() == 188) {
            let pid = (u16::from(packet[1] & 0x1F) << 8) | u16::from(packet[2]);
            if pid != 257 || packet[1] & 0x40 == 0 {
                continue;
            }
            let start = 4 + if packet[3] & 0x20 != 0 { 1 + usize::from(packet[4]) } else { 0 };
            let body = &packet[start..];
            let at = body.windows(4).position(|w| w == klv::UL_PREFIX).expect("a label in the PES");
            let found = klv::scan(&body[at..]);
            assert_eq!(found.packets.len(), 1, "{name}");
            let unit = found.packets[0];
            assert_eq!(unit.checksum(), Some(true), "{name} checksum");
            assert_eq!(unit.name().is_some(), expected_name);
            assert_eq!(found.counters.bad_key + found.counters.bad_length, 0, "{name}");
            count += 1;
        }
        assert_eq!(count, 30, "{name}: ten a second for three seconds");
    }
}
