//! The VP8, VP9 and AV1 parsers of `oxrtc-codec` against FFmpeg 8.0.1 on the
//! WEB2 fixtures (`crates/depacketize/tests/data/web_video`): short streams made
//! by `bench/web_video/fixtures.py` and what `ffprobe` and `-bsf:v trace_headers`
//! say of each. The oracle is FFmpeg's, not ours: every width, height, profile,
//! level, bit depth, subsampling, key flag and OBU type below is compared with
//! what it read, picture by picture.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;

use oxrtc_codec::av1;
use oxrtc_codec::vp9::Tracker;
use oxrtc_codec::{vp8, vpcc::VpcC};
use serde_json::Value;

fn data(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../depacketize/tests/data/web_video").join(path)
}

/// The names of the clips of one codec, from the oracle folder.
fn clips(prefix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(data("oracle"))
        .expect("oracle folder")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".oracle.json").map(str::to_owned))
        .filter(|n| n.starts_with(prefix))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no {prefix} clip");
    names
}

fn oracle(clip: &str) -> Value {
    let text = std::fs::read_to_string(data(&format!("oracle/{clip}.oracle.json"))).expect("oracle");
    serde_json::from_str(&text).expect("json")
}

/// The frames of an IVF file: a 32-byte header, then (size, pts, data) records.
fn ivf(clip: &str) -> Vec<Vec<u8>> {
    let blob = std::fs::read(data(&format!("es/{clip}.ivf"))).expect("ivf");
    assert_eq!(&blob[..4], b"DKIF");
    let (mut at, mut frames) = (32usize, Vec::new());
    while at + 12 <= blob.len() {
        let size = u32::from_le_bytes(blob[at..at + 4].try_into().unwrap()) as usize;
        frames.push(blob[at + 12..at + 12 + size].to_vec());
        at += 12 + size;
    }
    assert_eq!(at, blob.len(), "{clip}: a cut record");
    frames
}

fn int(value: &Value) -> i64 {
    value.as_i64().unwrap_or(-1)
}

/// What ffprobe calls the pixel format of a (bit depth, subsampling) pair.
fn pix_fmt(bit_depth: u8, sx: bool, sy: bool, mono: bool) -> String {
    let suffix = match bit_depth {
        8 => "",
        10 => "10le",
        _ => "12le",
    };
    let base = if mono {
        "gray"
    } else {
        match (sx, sy) {
            (true, true) => "yuv420p",
            (true, false) => "yuv422p",
            (false, true) => "yuv440p",
            (false, false) => "yuv444p",
        }
    };
    format!("{base}{suffix}")
}

/// The key flag and size of every picture ffprobe decoded, in output order.
fn pictures(oracle: &Value) -> Vec<(bool, i64, i64)> {
    oracle["frames"]
        .as_array()
        .expect("frames")
        .iter()
        .map(|f| (int(&f["key_frame"]) == 1, int(&f["width"]), int(&f["height"])))
        .collect()
}

#[test]
fn vp8_agrees_with_ffprobe() {
    for clip in clips("vp8_") {
        let (probe, packets) = (oracle(&clip), ivf(&clip));
        let mut shown = Vec::new();
        let mut size = (0i64, 0i64);
        for packet in &packets {
            let frame = vp8::parse_frame(packet).unwrap_or_else(|e| panic!("{clip}: {e}"));
            if let Some(key) = frame.key {
                size = (i64::from(key.width), i64::from(key.height));
                assert!(key.params().is_ok(), "{clip}");
            }
            if frame.tag.show_frame {
                shown.push((frame.key.is_some(), size.0, size.1));
            }
        }
        assert_eq!(shown, pictures(&probe), "{clip}: the shown pictures, their key flags and sizes");
        let stream = &probe["stream"];
        assert_eq!(stream["profile"].as_str(), Some("0"), "{clip}: version");
        let first = vp8::parse_frame(&packets[0]).unwrap();
        assert_eq!(first.tag.version, 0, "{clip}");
        assert_eq!(
            (int(&stream["width"]), int(&stream["height"])),
            (i64::from(first.key.unwrap().width), i64::from(first.key.unwrap().height))
        );
    }
}

#[test]
fn vp9_agrees_with_ffprobe_and_the_header_trace() {
    for clip in clips("vp9_") {
        let (probe, packets) = (oracle(&clip), ivf(&clip));
        let traced = probe["packets"].as_array().expect("packets");
        let traced: Vec<&Value> = traced.iter().filter(|p| p["bytes"].is_u64()).collect();
        assert_eq!(traced.len(), packets.len(), "{clip}: packet count");
        let (mut tracker, mut shown, mut config) = (Tracker::new(), Vec::new(), None);
        for (n, (packet, trace)) in packets.iter().zip(&traced).enumerate() {
            let parsed = tracker.push_packet(packet).unwrap_or_else(|e| panic!("{clip} packet {n}: {e}"));
            assert_eq!(int(&trace["bytes"]), packet.len() as i64, "{clip} packet {n}");
            assert_eq!(parsed.is_key_frame(), trace["key"].as_bool().unwrap(), "{clip} packet {n}: FFmpeg's key flag");
            let (first, fields) = (&parsed.frames[0], &trace["fields"]);
            let want = |name: &str| fields.get(name).map(int);
            let profile = want("profile_low_bit").unwrap() | (want("profile_high_bit").unwrap() << 1);
            assert_eq!(i64::from(first.profile), profile, "{clip} packet {n}");
            assert_eq!(first.show_existing_frame, want("show_existing_frame") == Some(1), "{clip} packet {n}");
            if !first.show_existing_frame {
                assert_eq!(first.key_frame, want("frame_type") == Some(0), "{clip} packet {n}: frame_type");
                assert_eq!(first.show_frame, want("show_frame") == Some(1), "{clip} packet {n}: show_frame");
                assert_eq!(first.error_resilient_mode, want("error_resilient_mode") == Some(1), "{clip} packet {n}");
                if let Some(flags) = want("refresh_frame_flags") {
                    assert_eq!(i64::from(first.refresh_frame_flags), flags, "{clip} packet {n}: refresh_frame_flags");
                }
                if let Some(intra_only) = want("intra_only") {
                    assert_eq!(first.intra_only, intra_only == 1, "{clip} packet {n}");
                }
                if let Some(space) = want("color_space") {
                    assert_eq!(i64::from(first.color.unwrap().color_space), space, "{clip} packet {n}");
                    assert_eq!(first.color.unwrap().full_range, want("color_range") == Some(1), "{clip} packet {n}");
                }
                if let (Some(w), Some(h)) = (want("frame_width_minus_1"), want("frame_height_minus_1")) {
                    assert_eq!(
                        first.size,
                        Some(((w + 1) as u32, (h + 1) as u32)),
                        "{clip} packet {n}: the spelled size"
                    );
                }
            } else {
                assert_eq!(
                    i64::from(first.frame_to_show_map_idx),
                    want("frame_to_show_map_idx").unwrap_or(0),
                    "{clip}"
                );
            }
            if config.is_none() {
                config = parsed.config();
            }
            for frame in parsed.frames.iter().filter(|f| f.is_shown()) {
                let (w, h) = frame.size.unwrap_or((0, 0));
                shown.push((frame.key_frame, i64::from(w), i64::from(h)));
            }
        }
        assert_eq!(shown, pictures(&probe), "{clip}: the shown pictures, their key flags and sizes");
        let config = config.unwrap_or_else(|| panic!("{clip}: no key frame"));
        let stream = &probe["stream"];
        assert_eq!(stream["profile"].as_str(), Some(format!("Profile {}", config.profile).as_str()), "{clip}");
        let want_fmt = pix_fmt(config.color.bit_depth, config.color.subsampling_x, config.color.subsampling_y, false);
        assert_eq!(stream["pix_fmt"].as_str(), Some(want_fmt.as_str()), "{clip}");
        assert_eq!(
            (int(&stream["width"]), int(&stream["height"])),
            (i64::from(config.width), i64::from(config.height)),
            "{clip}"
        );
        assert!(config.params().is_ok(), "{clip}");
        let level = config.level(25);
        assert!(level >= 10 && config.codec_string(25).starts_with("vp09."), "{clip}");
    }
}

#[test]
fn av1_agrees_with_ffprobe_and_the_header_trace() {
    for clip in clips("av1_") {
        let (probe, packets) = (oracle(&clip), ivf(&clip));
        let traced = probe["packets"].as_array().expect("packets");
        let traced: Vec<&Value> = traced.iter().filter(|p| p["bytes"].is_u64()).collect();
        assert_eq!(traced.len(), packets.len(), "{clip}: packet count");
        let (mut known, mut shown, mut first_sequence) = (None, Vec::new(), None);
        for (n, (packet, trace)) in packets.iter().zip(&traced).enumerate() {
            let info = av1::analyze(packet, known.as_ref()).unwrap_or_else(|e| panic!("{clip} packet {n}: {e}"));
            let kinds: Vec<i64> = av1::parse_obus(packet).unwrap().iter().map(|o| i64::from(o.kind)).collect();
            let want_kinds: Vec<i64> = trace["obu_types"].as_array().unwrap().iter().map(int).collect();
            assert_eq!(kinds, want_kinds, "{clip} packet {n}: OBU types");
            assert!(info.starts_with_delimiter, "{clip} packet {n}");
            assert_eq!(info.is_key_frame(), trace["key"].as_bool().unwrap(), "{clip} packet {n}: FFmpeg's key flag");
            let fields = &trace["fields"];
            let want = |name: &str| fields.get(name).map(int);
            if let Some((seq, obu)) = &info.sequence {
                assert_eq!(want("seq_profile"), Some(i64::from(seq.profile)), "{clip} packet {n}");
                assert_eq!(want("seq_level_idx[0]"), Some(i64::from(seq.level_idx)), "{clip} packet {n}");
                assert_eq!(want("seq_tier[0]").unwrap_or(0), i64::from(seq.tier_high), "{clip} packet {n}");
                assert_eq!(want("max_frame_width_minus_1"), Some(i64::from(seq.max_width) - 1), "{clip} packet {n}");
                assert_eq!(want("max_frame_height_minus_1"), Some(i64::from(seq.max_height) - 1), "{clip} packet {n}");
                let c = &seq.color;
                assert_eq!(want("high_bitdepth"), Some(i64::from(c.high_bitdepth)), "{clip} packet {n}");
                assert_eq!(want("twelve_bit").unwrap_or(0), i64::from(c.twelve_bit), "{clip} packet {n}");
                assert_eq!(want("mono_chrome").unwrap_or(0), i64::from(c.mono_chrome), "{clip} packet {n}");
                assert_eq!(want("color_range").unwrap_or(0), i64::from(c.color_range), "{clip} packet {n}");
                assert_eq!(
                    want("chroma_sample_position").unwrap_or(0),
                    i64::from(c.chroma_sample_position),
                    "{clip} packet {n}"
                );
                assert_eq!(
                    want("color_description_present_flag"),
                    Some(i64::from(c.color_description_present)),
                    "{clip}"
                );
                if c.color_description_present {
                    assert_eq!(want("color_primaries"), Some(i64::from(c.color_primaries)), "{clip}");
                    assert_eq!(want("transfer_characteristics"), Some(i64::from(c.transfer_characteristics)), "{clip}");
                    assert_eq!(want("matrix_coefficients"), Some(i64::from(c.matrix_coefficients)), "{clip}");
                }
                if let Some(x) = want("subsampling_x") {
                    assert_eq!(x, i64::from(c.subsampling_x), "{clip} packet {n}");
                }
                known = Some(*seq);
                if first_sequence.is_none() {
                    first_sequence = Some((*seq, obu.clone()));
                }
            }
            let first = info.frames.first().expect("a frame");
            assert_eq!(first.show_existing_frame, want("show_existing_frame") == Some(1), "{clip} packet {n}");
            if !first.show_existing_frame {
                assert_eq!(first.frame_type.map(|t| t as i64), want("frame_type"), "{clip} packet {n}");
                assert_eq!(first.show_frame, want("show_frame") == Some(1), "{clip} packet {n}");
            }
            let seq = known.expect("a sequence header precedes the first frame");
            for frame in info.frames.iter().filter(|f| f.show_frame) {
                shown.push((frame.is_key_frame(), i64::from(seq.max_width), i64::from(seq.max_height)));
            }
        }
        assert_eq!(shown, pictures(&probe), "{clip}: the shown pictures, their key flags and sizes");
        let (seq, obu) = first_sequence.expect("a sequence header");
        let stream = &probe["stream"];
        let profile = ["Main", "High", "Professional"][usize::from(seq.profile)];
        assert_eq!(stream["profile"].as_str(), Some(profile), "{clip}");
        assert_eq!(int(&stream["level"]), i64::from(seq.level_idx), "{clip}: seq_level_idx");
        let c = &seq.color;
        let want_fmt = pix_fmt(c.bit_depth, c.subsampling_x, c.subsampling_y, c.mono_chrome);
        assert_eq!(stream["pix_fmt"].as_str(), Some(want_fmt.as_str()), "{clip}");
        // ffprobe's extradata is the sequence header OBU the IVF demuxer lifted: as long as ours.
        assert_eq!(int(&stream["extradata_size"]), obu.len() as i64, "{clip}: the configOBUs");
        let av1c = seq.av1c(&obu);
        assert_eq!(av1::Av1c::parse_payload(&av1c.payload()), Ok(av1c), "{clip}");
        assert!(av1::params(&obu).is_ok(), "{clip}");
    }
}

/// The first box of this type in an MP4 init segment (a flat search: the tag and
/// the four bytes of size before it).
fn find_box(file: &[u8], tag: &[u8; 4]) -> Option<Vec<u8>> {
    let at = file.windows(4).position(|w| w == tag)?;
    let start = at.checked_sub(4)?;
    let size = u32::from_be_bytes(file[start..start + 4].try_into().ok()?) as usize;
    Some(file[start..start + size].to_vec())
}

#[test]
fn the_av1c_is_the_one_mediamtx_writes_for_the_same_encode() {
    let init = std::fs::read(data("media/hls/mediamtx__av1_640x360__fmp4.init.mp4")).expect("init segment");
    let reference = find_box(&init, b"av1C").expect("av1C");
    let packets = ivf("av1_640x360");
    let info = av1::analyze(&packets[0], None).expect("first unit");
    let (seq, obu) = info.sequence.expect("sequence header");
    assert_eq!(seq.av1c(&obu).to_box(), reference, "the same four bytes and the same sequence header OBU");
}

#[test]
fn the_vpcc_matches_mediamtx_except_where_it_is_wrong() {
    for (clip, reference) in
        [("vp9_p0_640x360", "mediamtx__vp9_p0_640x360__fmp4"), ("vp9_p2_640x360", "mediamtx__vp9_p2_640x360__fmp4")]
    {
        let init = std::fs::read(data(&format!("media/hls/{reference}.init.mp4"))).expect("init segment");
        let theirs = VpcC::parse_payload(&find_box(&init, b"vpcC").expect("vpcC")[8..]).expect("their vpcC");
        let mut tracker = Tracker::new();
        let packet = tracker.push_packet(&ivf(clip)[0]).expect("packet");
        let ours = packet.config().expect("config").vpcc(25).expect("vpcC");
        assert_eq!(
            (ours.profile, ours.bit_depth, ours.chroma_subsampling, ours.full_range),
            (theirs.profile, theirs.bit_depth, theirs.chroma_subsampling, theirs.full_range),
            "{clip}"
        );
        // MediaMTX writes level 10 for a 640x360 picture at 25 fps, which level 1.0 does not allow
        // (its pictures are at most 36 864 samples): the estimate from Annex A is 2.1.
        assert_eq!((theirs.level, ours.level), (10, 21), "{clip}");
    }
}
