//! The MPEG and Dolby payloaders (F30 MPG4): the frames read out of the
//! captures of FFmpeg 8.0.1 and MediaMTX 1.21.3 (F30 MPG1) packetized at
//! several payload sizes and read back, the headers on the wire, and the frames
//! refused.

use std::num::{NonZeroU16, NonZeroU32};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use oxrtc_core::MediaKind;

use super::*;
use oxrtc_depacketize::{Depacketized, DepacketizerSpec, TrackDepacketizer};

const MAX_FRAME: usize = 1 << 21;
/// Payload sizes: the smallest, the default and the largest the server takes,
/// and two between.
const SIZES: [usize; 5] = [MIN_PKT_SIZE, 200, 701, MAX_PAYLOAD, MAX_PKT_SIZE];

fn spec(codec: Codec, fmtp: Option<String>) -> DepacketizerSpec {
    let (media, encoding, clock, channels) = match codec {
        Codec::Mpeg4Video => ("video", "mp4v-es", 90_000, None),
        Codec::Mpeg12Video => ("video", "mpv", 90_000, None),
        Codec::MpegAudio => ("audio", "mpa", 90_000, None),
        Codec::Ac3 => ("audio", "ac3", 48_000, NonZeroU16::new(2)),
        _ => ("audio", "eac3", 48_000, NonZeroU16::new(2)),
    };
    let clock_rate = NonZeroU32::new(clock).unwrap();
    DepacketizerSpec { media: media.to_owned(), encoding: encoding.to_owned(), clock_rate, channels, fmtp }
}

fn track(codec: Codec, params: CodecParams) -> TrackInfo {
    let mut track = match codec.kind() {
        MediaKind::Video => TrackInfo::video(codec),
        _ => TrackInfo::audio(codec, if codec == Codec::MpegAudio { 90_000 } else { 48_000 }, 2),
    };
    track.params = params;
    track
}

/// The frames of one capture of `crates/depacketize/tests/data/mpeg`, and the
/// parameters the depacketizer learned.
fn captured(name: &str, codec: Codec) -> (Vec<Depacketized>, CodecParams) {
    let path = format!("{}/../depacketize/tests/data/mpeg/rtp/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap();
    let fmtp = text.split_once("a=fmtp:96 ").map(|(_, rest)| rest.split("\\r\\n").next().unwrap().to_owned());
    let packets: Vec<Vec<u8>> =
        text.split("\"data\"").skip(1).map(|part| STANDARD.decode(part.split('"').nth(1).unwrap()).unwrap()).collect();
    let mut d = TrackDepacketizer::new(spec(codec, fmtp), codec, MAX_FRAME).unwrap();
    let mut frames = Vec::new();
    for packet in &packets {
        // A capture starts anywhere in the stream: what it cannot use is skipped.
        let _ = d.push(packet, &mut frames);
    }
    assert!(!frames.is_empty(), "{name}: no frame");
    (frames, d.params())
}

/// The RTP packets (no RTCP) a packetizer writes for `frames`.
fn packetize(frames: &[Depacketized], codec: Codec, params: &CodecParams, max: usize) -> Vec<Vec<u8>> {
    let mut packetizer = Packetizer::new(&track(codec, params.clone()), 96, 0).with_max_payload(max);
    let mut wire = BytesMut::new();
    for frame in frames {
        let frame = Frame::new(0, frame.pts, frame.keyframe, frame.data.clone());
        assert!(packetizer.packetize(&frame, params, &mut wire) > 0, "a frame was refused");
    }
    let mut rest: &[u8] = &wire;
    let mut packets = Vec::new();
    while let [b'$', channel, hi, lo, tail @ ..] = rest {
        let len = usize::from(u16::from_be_bytes([*hi, *lo]));
        if *channel == 0 {
            packets.push(tail[..len].to_vec());
        }
        rest = &tail[len..];
    }
    assert!(rest.is_empty());
    packets
}

fn read_back(packets: &[Vec<u8>], codec: Codec, fmtp: Option<String>) -> Vec<Depacketized> {
    let mut d = TrackDepacketizer::new(spec(codec, fmtp), codec, MAX_FRAME).unwrap();
    let mut out = Vec::new();
    for packet in packets {
        d.push(packet, &mut out).unwrap();
    }
    out
}

/// Every capture at every size: the frames come back byte for byte, in order,
/// each at its time, within the size.
fn loop_equality(name: &str, codec: Codec) {
    let (frames, params) = captured(name, codec);
    for max in SIZES {
        let packets = packetize(&frames, codec, &params, max);
        assert!(packets.iter().all(|p| p.len() <= RTP_HEADER + max), "{name} at {max}: a packet is too big");
        let got = read_back(&packets, codec, fmtp_of(&track(codec, params.clone())));
        assert_eq!(got.len(), frames.len(), "{name} at {max}: frames");
        for (i, (got, sent)) in got.iter().zip(&frames).enumerate() {
            assert_eq!(got.data, sent.data, "{name} at {max}: frame {i}");
            assert_eq!(got.keyframe, sent.keyframe, "{name} at {max}: frame {i}");
            let drift = (got.pts - (sent.pts - frames[0].pts)).abs();
            assert!(drift <= 1, "{name} at {max}: frame {i} is {drift} ticks off");
        }
    }
}

fn fmtp_of(track: &TrackInfo) -> Option<String> {
    crate::sdp::fmtp(track)
}

#[test]
fn mpeg4_captures_come_back_whole() {
    for name in ["mpeg4_bf0.camera", "mpeg4_bf2.camera", "mpeg4_bf2.mediamtx"] {
        loop_equality(name, Codec::Mpeg4Video);
    }
}

#[test]
fn mpeg_video_captures_come_back_whole() {
    let names = [
        "mpeg1_bf2.camera",
        "mpeg2_prog_bf2.camera",
        "mpeg2_prog_bf2.mediamtx",
        "mpeg2_interlaced_bf2.camera",
        "mpeg2_422_bf2.camera",
    ];
    for name in names {
        loop_equality(name, Codec::Mpeg12Video);
    }
}

#[test]
fn mpeg_audio_captures_come_back_whole() {
    let names = ["mp2_24k_mono.camera", "mp2_44k_st.camera", "mp3_cbr_22k_mono.camera", "mp3_vbr_44k_st.camera"];
    for name in names {
        loop_equality(name, Codec::MpegAudio);
    }
}

#[test]
fn ac3_captures_come_back_whole() {
    for name in ["ac3_st.mediamtx", "ac3_51.mediamtx"] {
        loop_equality(name, Codec::Ac3);
    }
}

#[test]
fn mpeg_video_headers_follow_rfc_2250() {
    let (frames, params) = captured("mpeg2_prog_bf2.camera", Codec::Mpeg12Video);
    let packets = packetize(&frames[..3], Codec::Mpeg12Video, &params, 700);
    let header = |p: &[u8]| (p[RTP_HEADER] & 0x04, p[RTP_HEADER + 2], p[RTP_HEADER + 3]);
    // The first packet: T = 0, the sequence header, a slice after headers only, type I.
    let (t, flags, codes) = header(&packets[0]);
    assert_eq!(t, 0);
    assert_eq!(flags & 0x37, 0x31, "S, B and picture type I: {flags:#x}");
    assert_eq!(codes, 0, "an I picture has no vector codes");
    // Every picture ends on a slice end with the marker.
    let last: Vec<&Vec<u8>> = packets.iter().filter(|p| p[1] & 0x80 != 0).collect();
    assert_eq!(last.len(), 3);
    assert!(last.iter().all(|p| p[RTP_HEADER + 2] & 0x08 != 0), "E on the last packet of a picture");
    // MPEG-2 writes 7 in the codes of a P picture (full_pel 0, f_code 111).
    let p = packets.iter().find(|p| p[RTP_HEADER + 2] & 0x07 == 2).unwrap();
    assert_eq!(p[RTP_HEADER + 3], 0x07);
}

/// A frame made of AC-3 syncframes: 48 kHz, `code` of the frame size table.
fn ac3_frame(code: u8, len: usize) -> Vec<u8> {
    let mut frame = vec![0x0B, 0x77, 0, 0, code, 0x40, 0x40];
    frame.resize(len, 0x11);
    frame
}

#[test]
fn ac3_packs_whole_frames_and_cuts_a_large_one() {
    // frmsizecod 8: 64 kbit/s at 48 kHz, 256 bytes.
    let two = [ac3_frame(8, 256), ac3_frame(8, 256)].concat();
    let frames = [Depacketized { pts: 0, keyframe: true, data: Bytes::from(two), new_parameters: false }];
    let packets = packetize(&frames, Codec::Ac3, &CodecParams::None, 700);
    assert_eq!(packets.len(), 1);
    assert_eq!(&packets[0][RTP_HEADER..RTP_HEADER + 2], [0, 2], "FT 0, two frames");
    assert_eq!(packets[0][1] & 0x80, 0x80);
    // At 256 + 2 bytes each frame has a packet of its own, 1536 ticks apart.
    let packets = packetize(&frames, Codec::Ac3, &CodecParams::None, 258);
    let time = |p: &[u8]| u32::from_be_bytes(p[4..8].try_into().unwrap());
    assert_eq!(packets.len(), 2);
    assert_eq!(time(&packets[1]).wrapping_sub(time(&packets[0])), 1536);
    // At 200 bytes a frame is two pieces: the first holds 5/8 of it (FT 1), NF 2.
    let packets = packetize(&frames, Codec::Ac3, &CodecParams::None, 200);
    let heads: Vec<[u8; 2]> = packets.iter().map(|p| [p[RTP_HEADER], p[RTP_HEADER + 1]]).collect();
    assert_eq!(heads, [[1, 2], [3, 2], [1, 2], [3, 2]]);
    let markers: Vec<bool> = packets.iter().map(|p| p[1] & 0x80 != 0).collect();
    assert_eq!(markers, [false, true, false, true]);
    // A first piece short of 5/8 says so (FT 2).
    let large = [Depacketized { pts: 0, keyframe: true, data: Bytes::from(ac3_frame(20, 768)), new_parameters: false }];
    let packets = packetize(&large, Codec::Ac3, &CodecParams::None, 200);
    assert_eq!(&packets[0][RTP_HEADER..RTP_HEADER + 2], [2, 4]);
}

#[test]
fn damaged_frames_are_refused_and_counted_not_sent() {
    let cases: [(Codec, &[u8]); 7] = [
        (Codec::Mpeg4Video, &[0, 0, 1, 0xB0, 1]),
        (Codec::Mpeg4Video, b"not a picture"),
        (Codec::Mpeg12Video, &[0, 0, 1, 0xB3, 1, 2]),
        (Codec::MpegAudio, &[0xFF, 0xFD, 0x90]),
        (Codec::Ac3, &[0x0B, 0x77, 0, 0]),
        // An E-AC-3 syncframe is not an AC-3 one: the track says ac3.
        (Codec::Ac3, &[0x0B, 0x77, 0x00, 0x03, 0x34, 0x80, 0, 0]),
        (Codec::Eac3, b""),
    ];
    for (codec, data) in cases {
        let mut packetizer = Packetizer::new(&track(codec, CodecParams::None), 96, 0);
        let frame = Frame::new(0, 0, true, Bytes::copy_from_slice(data));
        let mut wire = BytesMut::new();
        assert_eq!(packetizer.packetize(&frame, &CodecParams::None, &mut wire), 0, "{codec:?} {data:?}");
        assert!(wire.is_empty(), "{codec:?}: nothing on the wire, no report either");
    }
    let mut refused = refused::Refused::default();
    assert_eq!((refused.note("x"), refused.note("x"), refused.count()), (0, 0, 2));
}

#[test]
fn mpeg4_key_frames_carry_the_configuration() {
    let (frames, params) = captured("mpeg4_bf0.camera", Codec::Mpeg4Video);
    let CodecParams::Mpeg4Video { config } = &params else { panic!("no config: {params:?}") };
    let key = frames.iter().find(|f| f.keyframe).unwrap();
    // The same picture without the layer in front of it, as a source that keeps
    // the configuration out of band hands it on.
    let vop = key.data.windows(4).position(|w| w == [0, 0, 1, 0xB6]).unwrap();
    let bare = [Depacketized { data: key.data.slice(vop..), ..key.clone() }];
    let packets = packetize(&bare, Codec::Mpeg4Video, &params, MAX_PAYLOAD);
    let payload: Vec<u8> = packets.iter().flat_map(|p| p[RTP_HEADER..].iter().copied()).collect();
    assert!(payload.starts_with(config), "the configuration goes first");
    assert!(payload.ends_with(&bare[0].data));
}

#[test]
fn the_sdp_names_the_types_the_reference_servers_use() {
    let video = track(Codec::Mpeg12Video, CodecParams::None);
    let audio = track(Codec::MpegAudio, CodecParams::None);
    assert_eq!((payload_type(0, &video), payload_type(1, &audio)), (32, 14));
    let (_, params) = captured("mpeg4_bf0.camera", Codec::Mpeg4Video);
    let fmtp = fmtp_of(&track(Codec::Mpeg4Video, params)).unwrap();
    assert!(fmtp.starts_with("profile-level-id=1; config=000001B0"), "{fmtp}");
    assert_eq!(fmtp_of(&track(Codec::Mpeg4Video, CodecParams::None)).as_deref(), Some("profile-level-id=1"));
}
