//! The VP8 depacketizer: descriptor, frames, key frames, gaps.

use oxrtc_core::{Codec, CodecParams};

use super::super::testing::{CAP, feed, rtp, track};
use super::descriptor;

/// A VP8 frame: the tag, the key frame header, then a first partition of `body` bytes.
fn frame(key: bool, width: u16, height: u16, body: usize) -> Vec<u8> {
    let head = if key { 10 } else { 3 };
    let first = u32::try_from(body).unwrap();
    // show_frame = 1, version 0, the first partition holds all of `body`.
    let tag = (first << 5) | 0x10 | u32::from(!key);
    let mut out = tag.to_le_bytes()[..3].to_vec();
    if key {
        out.extend_from_slice(&[0x9d, 0x01, 0x2a]);
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
    }
    out.resize(head + body, 0x5a);
    out
}

/// The packets of one frame at `mtu` bytes of payload, with a 1-byte descriptor
/// (or the 3-byte one with a 15-bit PictureID when `picture_id`).
fn packets(first_seq: u16, ts: u32, data: &[u8], mtu: usize, picture_id: Option<u16>) -> Vec<Vec<u8>> {
    let pieces: Vec<&[u8]> = data.chunks(mtu).collect();
    pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            let start = if i == 0 { 0x10 } else { 0 };
            let mut payload = match picture_id {
                Some(id) => vec![0x80 | start, 0x80, 0x80 | (id >> 8) as u8, id as u8],
                None => vec![start],
            };
            payload.extend_from_slice(piece);
            rtp(first_seq.wrapping_add(i as u16), ts, i + 1 == pieces.len(), &payload)
        })
        .collect()
}

#[test]
fn the_descriptor_is_read_in_every_shape() {
    for (bytes, start, partition, len) in [
        (&[0x10, 9][..], true, 0u8, 1usize),
        (&[0x00, 9][..], false, 0, 1),
        (&[0x12, 9][..], true, 2, 1),
        (&[0x82, 0x00, 9][..], false, 2, 2),
        (&[0x90, 0x80, 0x7f, 9][..], true, 0, 3),
        (&[0x90, 0x80, 0xff, 0xff, 9][..], true, 0, 4),
        (&[0x90, 0x40, 0x11, 9][..], true, 0, 3),
        (&[0x90, 0x20, 0x11, 9][..], true, 0, 3),
        (&[0x90, 0x10, 0x11, 9][..], true, 0, 3),
        (&[0x90, 0xf0, 0xff, 0xff, 0x01, 0x02, 9][..], true, 0, 6),
    ] {
        let d = descriptor(bytes).unwrap();
        assert_eq!((d.start, d.partition, d.len), (start, partition, len), "{bytes:02x?}");
    }
}

#[test]
fn a_descriptor_cut_short_or_with_no_payload_is_refused() {
    for bytes in
        [&[][..], &[0x90][..], &[0x90, 0x80][..], &[0x90, 0x80, 0xff, 0x01][..], &[0x10][..], &[0x90, 0x80, 0x7f][..]]
    {
        assert!(descriptor(bytes).is_err(), "{bytes:02x?}");
    }
}

#[test]
fn a_key_frame_in_three_packets_is_one_frame_with_its_size() {
    let key = frame(true, 640, 360, 2500);
    let mut d = track("vp8", Codec::Vp8, CAP);
    let (out, failures) = feed(&mut d, &packets(10, 9000, &key, 1000, None));
    assert_eq!(failures, 0);
    assert_eq!(out.len(), 1);
    assert_eq!(&out[0].data[..], &key[..]);
    assert!(out[0].keyframe && out[0].new_parameters);
    assert_eq!(out[0].pts, 0);
    assert_eq!(d.params(), CodecParams::vp8(640, 360).unwrap());
}

#[test]
fn the_picture_id_does_not_change_the_frame() {
    let key = frame(true, 320, 240, 700);
    let mut d = track("vp8", Codec::Vp8, CAP);
    let (out, _) = feed(&mut d, &packets(0, 0, &key, 300, Some(0x1234)));
    assert_eq!(out.len(), 1);
    assert_eq!(&out[0].data[..], &key[..]);
}

#[test]
fn nothing_comes_out_before_a_key_frame() {
    let mut d = track("vp8", Codec::Vp8, CAP);
    let inter = frame(false, 0, 0, 400);
    let (out, failures) = feed(&mut d, &packets(0, 0, &inter, 1000, None));
    assert_eq!((out.len(), failures), (0, 0));
    let key = frame(true, 640, 360, 400);
    let (out, _) = feed(&mut d, &packets(1, 3000, &key, 1000, None));
    assert_eq!(out.len(), 1);
    assert!(out[0].keyframe);
    let (out, _) = feed(&mut d, &packets(2, 6000, &inter, 1000, None));
    assert_eq!((out.len(), out[0].keyframe, out[0].new_parameters), (1, false, false));
    assert_eq!(out[0].pts, 6000);
}

#[test]
fn a_stream_joined_in_the_middle_of_a_picture_waits_for_the_next_one() {
    let key = frame(true, 640, 360, 3000);
    let mut all = packets(0, 0, &key, 1000, None);
    all.remove(0);
    all.extend(packets(3, 3000, &key, 1000, None));
    let mut d = track("vp8", Codec::Vp8, CAP);
    let (out, failures) = feed(&mut d, &all);
    assert_eq!(failures, 0);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].pts, 3000);
}

#[test]
fn a_gap_inside_a_frame_drops_it_and_the_frames_up_to_the_next_key_frame() {
    let mut d = track("vp8", Codec::Vp8, CAP);
    let key = frame(true, 640, 360, 300);
    let inter = frame(false, 0, 0, 3000);
    let mut all = packets(0, 0, &key, 1000, None);
    // The middle packet of the second frame is lost.
    let mut lossy = packets(1, 3000, &inter, 1000, None);
    lossy.remove(1);
    all.extend(lossy);
    all.extend(packets(5, 6000, &frame(false, 0, 0, 300), 1000, None));
    all.extend(packets(6, 9000, &key, 1000, None));
    let (out, _) = feed(&mut d, &all);
    let kinds: Vec<(i64, bool)> = out.iter().map(|f| (f.pts, f.keyframe)).collect();
    assert_eq!(kinds, [(0, true), (9000, true)]);
}

#[test]
fn a_frame_whose_last_packet_was_lost_is_dropped_when_the_next_one_begins() {
    let mut d = track("vp8", Codec::Vp8, CAP);
    let key = frame(true, 640, 360, 300);
    let mut all = packets(0, 0, &key, 1000, None);
    let mut inter = packets(1, 3000, &frame(false, 0, 0, 2500), 1000, None);
    inter.pop();
    all.extend(inter);
    all.extend(packets(4, 6000, &frame(false, 0, 0, 300), 1000, None));
    all.extend(packets(5, 9000, &key, 1000, None));
    let (out, _) = feed(&mut d, &all);
    let pts: Vec<i64> = out.iter().map(|f| f.pts).collect();
    assert_eq!(pts, [0, 9000]);
}

#[test]
fn a_frame_that_is_not_one_is_an_error_and_the_next_key_frame_recovers() {
    let mut d = track("vp8", Codec::Vp8, CAP);
    // A key frame with a bad start code.
    let mut broken = frame(true, 640, 360, 100);
    broken[3] = 0;
    let (out, failures) = feed(&mut d, &packets(0, 0, &broken, 1000, None));
    assert_eq!((out.len(), failures), (0, 1));
    // A first partition that runs past the frame.
    let mut long = frame(true, 640, 360, 100);
    long.truncate(50);
    let (out, failures) = feed(&mut d, &packets(1, 3000, &long, 1000, None));
    assert_eq!((out.len(), failures), (0, 1));
    let (out, failures) = feed(&mut d, &packets(2, 6000, &frame(true, 640, 360, 100), 1000, None));
    assert_eq!((out.len(), failures), (1, 0));
}

#[test]
fn a_new_picture_size_says_new_parameters() {
    let mut d = track("vp8", Codec::Vp8, CAP);
    let (out, _) = feed(&mut d, &packets(0, 0, &frame(true, 640, 360, 100), 1000, None));
    assert!(out[0].new_parameters);
    let (out, _) = feed(&mut d, &packets(1, 3000, &frame(true, 640, 360, 100), 1000, None));
    assert!(!out[0].new_parameters);
    let (out, _) = feed(&mut d, &packets(2, 6000, &frame(true, 1280, 720, 100), 1000, None));
    assert!(out[0].new_parameters);
    assert_eq!(d.params(), CodecParams::vp8(1280, 720).unwrap());
}

#[test]
fn a_frame_over_the_cap_is_refused_and_the_next_one_comes_out() {
    let mut d = track("vp8", Codec::Vp8, 2000);
    let key = frame(true, 640, 360, 5000);
    let (out, failures) = feed(&mut d, &packets(0, 0, &key, 1000, None));
    assert_eq!((out.len(), failures >= 1), (0, true));
    let small = frame(true, 640, 360, 500);
    let (out, _) = feed(&mut d, &packets(10, 90_000, &small, 1000, None));
    assert_eq!(out.len(), 1);
}

#[test]
fn an_other_encoding_is_not_claimed() {
    let spec = crate::DepacketizerSpec {
        media: "audio".into(),
        encoding: "vp8".into(),
        clock_rate: std::num::NonZeroU32::new(90_000).unwrap(),
        channels: None,
        fmtp: None,
    };
    assert!(super::build(&spec).is_none());
}
