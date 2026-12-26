//! The MPEG depacketizers (F30 MPG3) against the RTP the planning lane captured
//! from FFmpeg 8.0.1's RTP muxer, from MediaMTX 1.21.3 and from go2rtc 1.9.15
//! serving the same clips (`tests/data/mpeg/rtp`): the frames that come out are
//! the frames of the elementary stream the packets were made from, byte for byte.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::num::{NonZeroU16, NonZeroU32};
use std::path::PathBuf;

use oxrtc_codec::{latm, mpa, mpeg4v, mpeg12v};
use oxrtc_core::{Codec, CodecParams};
use oxrtc_depacketize::{Depacketized, DepacketizerSpec, TrackDepacketizer};
use serde_json::Value;

fn data(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/mpeg").join(path)
}

fn base64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::new();
    let (mut bits, mut have) = (0u32, 0);
    for c in text.bytes().filter_map(value) {
        bits = (bits << 6) | u32::from(c);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    out
}

/// What the first media section of an SDP says.
fn spec_of(sdp: &str) -> Option<(DepacketizerSpec, Codec)> {
    let mut lines = sdp.lines().map(str::trim);
    let media = lines.find(|l| l.starts_with("m="))?;
    let mut fields = media[2..].split(' ');
    let kind = fields.next().unwrap_or("");
    let pt: u8 = fields.nth(2)?.parse().ok()?;
    let rest: Vec<&str> = lines.take_while(|l| !l.starts_with("m=")).collect();
    let rtpmap = rest.iter().find_map(|l| l.strip_prefix(&format!("a=rtpmap:{pt} ")));
    let fmtp = rest.iter().find_map(|l| l.strip_prefix(&format!("a=fmtp:{pt} "))).map(str::to_owned);
    let (name, clock, channels) = match (rtpmap, pt) {
        (Some(map), _) => {
            let mut parts = map.split('/');
            let name = parts.next()?.to_ascii_lowercase();
            let clock: u32 = parts.next()?.parse().ok()?;
            (name, clock, parts.next().and_then(|c| c.parse::<u16>().ok()))
        }
        (None, 14) => ("mpa".to_owned(), 90_000, None),
        (None, 32) => ("mpv".to_owned(), 90_000, None),
        _ => return None,
    };
    let codec = match name.as_str() {
        "mp4v-es" => Codec::Mpeg4Video,
        "mpv" => Codec::Mpeg12Video,
        "mpa" => Codec::MpegAudio,
        "ac3" => Codec::Ac3,
        "eac3" => Codec::Eac3,
        "mp4a-latm" => Codec::Aac,
        _ => return None,
    };
    let media = if kind.is_empty() { codec.kind().as_str() } else { kind };
    Some((
        DepacketizerSpec {
            media: media.to_owned(),
            encoding: name,
            clock_rate: NonZeroU32::new(clock)?,
            channels: channels.and_then(NonZeroU16::new),
            fmtp,
        },
        codec,
    ))
}

/// One captured RTP packet, taken apart without the depacketizer's help.
struct Packet {
    raw: Vec<u8>,
    marker: bool,
    payload: std::ops::Range<usize>,
}

impl Packet {
    fn payload(&self) -> &[u8] {
        &self.raw[self.payload.clone()]
    }
}

fn packet_of(raw: Vec<u8>) -> Packet {
    let csrc = usize::from(raw[0] & 0x0F);
    let mut start = 12 + 4 * csrc;
    if raw[0] & 0x10 != 0 {
        start += 4 + 4 * usize::from(u16::from_be_bytes([raw[start + 2], raw[start + 3]]));
    }
    let end = raw.len() - if raw[0] & 0x20 != 0 { usize::from(raw[raw.len() - 1]) } else { 0 };
    Packet { marker: raw[1] & 0x80 != 0, payload: start..end, raw }
}

struct Run {
    frames: Vec<Depacketized>,
    packets: Vec<Packet>,
    params: CodecParams,
    sdp: String,
    fmtp_config: Option<Vec<u8>>,
}

/// Feeds the captured packets of `clip` from `source` through the depacketizer.
fn run(clip: &str, source: &str) -> Option<Run> {
    let text = std::fs::read_to_string(data(&format!("rtp/{clip}.{source}.json"))).ok()?;
    let json: Value = serde_json::from_str(&text).unwrap();
    let sdp = json["sdp"].as_str().unwrap().to_owned();
    let (spec, codec) = spec_of(&sdp)?;
    let fmtp_config =
        spec.fmtp.as_deref().and_then(|f| f.split(';').find_map(|p| p.trim().strip_prefix("config=")).map(hex));
    let mut depacketizer =
        TrackDepacketizer::new(spec, codec, 8 << 20).unwrap_or_else(|e| panic!("{clip} {source}: {e}"));
    let (mut frames, mut packets) = (Vec::new(), Vec::new());
    for packet in json["packets"].as_array().unwrap() {
        if packet["track"].as_u64() != Some(0) {
            continue;
        }
        let bytes = base64(packet["data"].as_str().unwrap());
        depacketizer.push(&bytes, &mut frames).unwrap_or_else(|e| panic!("{clip} {source}: {e}"));
        packets.push(packet_of(bytes));
    }
    Some(Run { frames, packets, params: depacketizer.params(), sdp, fmtp_config })
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
}

const SOURCES: [&str; 3] = ["camera", "mediamtx", "go2rtc"];

/// Every (clip, source) pair that has captured packets and a media section the depacketizers read.
fn runs(clips: &[&str]) -> Vec<(String, String, Run)> {
    let mut found = Vec::new();
    for clip in clips {
        for source in SOURCES {
            if let Some(run) = run(clip, source) {
                found.push(((*clip).to_owned(), source.to_owned(), run));
            }
        }
    }
    found
}

/// The payloads of the packets, each cut of its `header` bytes, joined: the stream the packets carry.
fn joined(run: &Run, header: usize) -> Vec<u8> {
    run.packets.iter().flat_map(|p| p.payload()[header..].to_vec()).collect()
}

/// The payloads between markers, each packet cut of its `header` bytes: the pictures as the packets cut them.
fn groups(run: &Run, header: impl Fn(&[u8]) -> usize) -> Vec<Vec<u8>> {
    let (mut all, mut current) = (Vec::new(), Vec::new());
    for p in &run.packets {
        current.extend_from_slice(&p.payload()[header(p.payload())..]);
        if p.marker {
            all.push(std::mem::take(&mut current));
        }
    }
    all
}

#[test]
fn mpeg_audio_frames_are_the_payload_bytes_in_frames() {
    let mut checked = 0;
    for clip in ["mp2_24k_mono", "mp2_44k_st", "mp3_cbr_22k_mono", "mp3_cbr_44k_st", "mp3_cbr_48k_st", "mp3_vbr_44k_st"]
    {
        for (_, source, run) in runs(&[clip]) {
            assert!(run.frames.len() >= 10, "{clip} {source}: {} frames", run.frames.len());
            // What the packets carry, split into frames by the parser: the frames out are those, whole.
            let stream = joined(&run, 4);
            let want = mpa::split_frames(&stream);
            assert!(want.len() >= run.frames.len(), "{clip} {source}");
            let rate = want[0].header.sample_rate;
            for (n, frame) in run.frames.iter().enumerate() {
                let f = &want[n];
                assert!(frame.data[..] == stream[f.offset..f.offset + f.len], "{clip} {source} frame {n}");
                assert!(frame.keyframe);
                // FFmpeg's packets are dated by the count of samples, to the tick. MediaMTX 1.21.3
                // and go2rtc 1.9.15 date theirs by their own clocks (a 24 kHz stream and a VBR one
                // in samples rather than 90 kHz ticks): their timestamps are followed as they come (MediaMTX stamps
                // aggregated packets by an increment of its own, 14976 over three frames).
                let exact = mpa::ticks(u64::from(f.header.samples()) * n as u64, 1, rate, 90_000) as i64;
                if source == "camera" {
                    assert!((frame.pts - run.frames[0].pts - exact).abs() <= 4, "{clip} frame {n}: pts {}", frame.pts);
                }
            }
            // Nothing is lost: all but a frame cut by the end of the capture came out.
            assert!(want.len() - run.frames.len() <= 1, "{clip} {source}: {} of {}", run.frames.len(), want.len());
            let CodecParams::MpegAudio { layer, sample_rate, .. } = run.params else {
                panic!("{clip} {source}: no parameters after {} frames", run.frames.len());
            };
            assert_eq!((layer, sample_rate), (want[0].header.layer.number(), rate), "{clip} {source}");
            assert!(run.frames[0].new_parameters, "{clip} {source}");
            checked += 1;
        }
    }
    assert!(checked >= 15, "{checked} runs");
}

#[test]
fn ac3_frames_are_the_payload_bytes_in_frames() {
    let mut checked = 0;
    for clip in ["ac3_st", "ac3_51"] {
        for (_, source, run) in runs(&[clip]) {
            assert!(run.frames.len() >= 10, "{clip} {source}: {} frames", run.frames.len());
            let stream = joined(&run, 2);
            let want = oxrtc_codec::ac3::split(&stream);
            assert!(want.len() - run.frames.len() <= 1, "{clip} {source}: {} of {}", run.frames.len(), want.len());
            for (n, frame) in run.frames.iter().enumerate() {
                let f = &want[n];
                assert!(frame.data[..] == stream[f.offset..f.offset + f.frame.len()], "{clip} {source} frame {n}");
                assert!(oxrtc_codec::ac3::crc_ok(&frame.data), "{clip} {source} frame {n}: crc");
                // The clock is the sample rate: 1536 ticks a frame, exactly.
                assert_eq!(frame.pts - run.frames[0].pts, 1536 * n as i64, "{clip} {source} frame {n}");
            }
            let first = oxrtc_codec::ac3::parse_ac3(&stream).unwrap();
            assert_eq!(run.params, first.params().unwrap(), "{clip} {source}");
            checked += 1;
        }
    }
    assert!(checked >= 4, "{checked} runs");
}

#[test]
fn latm_access_units_are_the_payloads_without_their_length() {
    let mut checked = 0;
    for (_, source, run) in runs(&["aac_48k_st"]) {
        assert!(run.frames.len() >= 10, "{source}: {} frames", run.frames.len());
        // One element a packet: PayloadLengthInfo (255s and a byte), then the access unit.
        for (n, (frame, packet)) in run.frames.iter().zip(&run.packets).enumerate() {
            let payload = packet.payload();
            let prefix = 1 + payload.iter().take_while(|&&b| b == 255).count();
            assert!(
                frame.data[..] == payload[prefix..payload.len().min(prefix + frame.data.len())],
                "{source} frame {n}"
            );
            // go2rtc dates its packets from its own wall clock: the frames follow it.
            let slack = if source == "camera" { 0 } else { 512 };
            assert!((frame.pts - run.frames[0].pts - 1024 * n as i64).abs() <= slack, "{source} frame {n}");
        }
        assert_eq!(run.frames.len(), run.packets.len(), "{source}");
        let CodecParams::Aac { config } = &run.params else { panic!("{source}: {:?}", run.params) };
        let mux = latm::parse_stream_mux_config(run.fmtp_config.as_ref().unwrap()).unwrap();
        assert_eq!(&config[..], &mux.asc[..], "{source}");
        assert!(run.sdp.contains("MP4A-LATM"), "{source}");
        checked += 1;
    }
    assert_eq!(checked, 3);
}

#[test]
fn mpeg4_visual_frames_are_the_vops_between_markers() {
    let mut checked = 0;
    for clip in ["mpeg4_bf0", "mpeg4_bf2"] {
        for (_, source, run) in runs(&[clip]) {
            let pictures = groups(&run, |_| 0);
            let config = mpeg4v::parse_config(run.fmtp_config.as_deref().unwrap()).unwrap();
            assert!(run.frames.len() >= 20, "{clip} {source}: {} frames", run.frames.len());
            // A server's capture may start in the middle of a group: the pictures before
            // the first intra one cannot be decoded and are the ones left out.
            let is_key =
                |p: &Vec<u8>| p.windows(5).find(|w| w[..4] == [0, 0, 1, mpeg4v::VOP]).is_some_and(|w| w[4] >> 6 == 0);
            let skipped = pictures.iter().take_while(|p| !is_key(p)).count();
            assert!(skipped == 0 || source != "camera", "{clip} {source}");
            assert_eq!(
                run.frames.len(),
                pictures.len() - skipped,
                "{clip} {source}: every picture after the first intra one came out"
            );
            for (n, (frame, picture)) in run.frames.iter().zip(&pictures[skipped..]).enumerate() {
                let vop = picture.windows(5).find(|w| w[..4] == [0, 0, 1, mpeg4v::VOP]).map(|w| w[4] >> 6);
                assert_eq!(frame.keyframe, vop == Some(0), "{clip} {source} frame {n}");
                // A key frame carries the layer ahead of it, put there if the stream had none.
                let ok =
                    frame.data[..] == picture[..] || frame.data[..] == [&config.bytes[..], &picture[..]].concat()[..];
                assert!(ok, "{clip} {source} frame {n}: {} bytes, the picture is {}", frame.data.len(), picture.len());
                if frame.keyframe {
                    assert!(
                        frame.data.starts_with(&[0, 0, 1])
                            && frame.data.windows(4).any(|w| w[..3] == [0, 0, 1] && (0x20..0x30).contains(&w[3])),
                        "{clip} {source} frame {n}: key frame with no layer"
                    );
                }
            }
            assert_eq!(run.params, config.params().unwrap(), "{clip} {source}");
            assert!(run.frames[0].keyframe, "{clip} {source}");
            checked += 1;
        }
    }
    assert!(checked >= 4, "{checked} runs");
}

/// RFC 2250's header: 4 bytes, 8 when `T` is set.
fn mpv_header(payload: &[u8]) -> usize {
    if payload[0] & 0x04 != 0 { 8 } else { 4 }
}

#[test]
fn mpeg_video_frames_are_the_pictures_between_markers() {
    let mut checked = 0;
    for clip in ["mpeg1_bf2", "mpeg2_prog_bf2", "mpeg2_interlaced_bf2", "mpeg2_422_bf2"] {
        for (_, source, run) in runs(&[clip]) {
            let pictures = groups(&run, mpv_header);
            assert!(run.frames.len() >= 3, "{clip} {source}: {} frames", run.frames.len());
            // Frames before the first sequence header are not decodable: they are the ones left out.
            let skipped = pictures.len() - run.frames.len();
            // MediaMTX 1.21.3 sends its first GOP with no sequence header: nothing can
            // decode those pictures, and they are the ones left out.
            let allowed = if source == "mediamtx" { 24 } else { 2 };
            assert!(skipped <= allowed, "{clip} {source}: {skipped} pictures left out");
            let sequence = mpeg12v::parse_sequence(&run.frames[0].data).unwrap();
            for (n, (frame, picture)) in run.frames.iter().zip(&pictures[skipped..]).enumerate() {
                let key = mpeg12v::scan_pictures(picture).first().is_some_and(|p| p.is_key());
                assert_eq!(frame.keyframe, key, "{clip} {source} frame {n}");
                let ok =
                    frame.data[..] == picture[..] || frame.data[..] == [&sequence.bytes[..], &picture[..]].concat()[..];
                assert!(ok, "{clip} {source} frame {n}: {} bytes, the picture is {}", frame.data.len(), picture.len());
            }
            assert_eq!(run.params, sequence.params().unwrap(), "{clip} {source}");
            assert!(run.frames[0].keyframe && run.frames[0].new_parameters, "{clip} {source}");
            checked += 1;
        }
    }
    assert!(checked >= 8, "{checked} runs");
}
