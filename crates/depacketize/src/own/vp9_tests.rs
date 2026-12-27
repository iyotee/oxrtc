//! The VP9 depacketizer: descriptor, pictures, layers, key frames, gaps. The
//! frames are the ones libvpx wrote (`tests/data/web_video/es`).

use oxrtc_codec::vp9::{self, superframe};
use oxrtc_core::{Codec, CodecParams, Subsampling};

use super::super::testing::{CAP, feed, ivf, rtp, track};
use super::descriptor;

/// The packets of one layer frame: the 3-byte descriptor of the non-flexible
/// mode with a 15-bit PictureID (`B` and `E` as the layer's packets say).
fn layer(first_seq: u16, ts: u32, data: &[u8], mtu: usize, last_layer: bool) -> Vec<Vec<u8>> {
    let pieces: Vec<&[u8]> = data.chunks(mtu).collect();
    pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            let begin = if i == 0 { 0x08 } else { 0 };
            let end = if i + 1 == pieces.len() { 0x04 } else { 0 };
            let mut payload = vec![0x80 | begin | end, 0x80 | 0x12, 0x34];
            payload.extend_from_slice(piece);
            rtp(first_seq.wrapping_add(i as u16), ts, last_layer && i + 1 == pieces.len(), &payload)
        })
        .collect()
}

fn picture(first_seq: u16, ts: u32, data: &[u8], mtu: usize) -> Vec<Vec<u8>> {
    layer(first_seq, ts, data, mtu, true)
}

/// How many packets `picture` makes of `data`.
fn count(data: &[u8], mtu: usize) -> u16 {
    u16::try_from(data.len().div_ceil(mtu)).unwrap()
}

#[test]
fn the_descriptor_is_read_in_every_shape() {
    for (bytes, begin, end, len) in [
        (&[0x0c, 7][..], true, true, 1usize),
        (&[0x08, 7][..], true, false, 1),
        (&[0x04, 7][..], false, true, 1),
        (&[0x8c, 0x7f, 7][..], true, true, 2),
        (&[0x8c, 0xff, 0xff, 7][..], true, true, 3),
        // L, non-flexible: layer byte and TL0PICIDX.
        (&[0x2c, 0x00, 0x05, 7][..], true, true, 3),
        // L and F: the layer byte only.
        (&[0x3c, 0x00, 7][..], true, true, 2),
        // F and P: one reference difference, then two.
        (&[0x5c, 0x04, 7][..], true, true, 2),
        (&[0x5c, 0x05, 0x04, 7][..], true, true, 3),
        // V: one spatial layer with its size (Y), then none.
        (&[0x0e, 0x10, 0x02, 0x80, 0x01, 0x68, 7][..], true, true, 6),
        (&[0x0e, 0x00, 7][..], true, true, 2),
        // V with a group: N_G = 1, one group with R = 1 and its P_DIFF.
        (&[0x0e, 0x08, 0x01, 0x04, 0x01, 7][..], true, true, 5),
    ] {
        let d = descriptor(bytes).unwrap_or_else(|e| panic!("{bytes:02x?}: {e}"));
        assert_eq!((d.begin, d.end, d.len), (begin, end, len), "{bytes:02x?}");
    }
}

#[test]
fn a_descriptor_cut_short_or_with_no_payload_or_too_many_references_is_refused() {
    for bytes in [
        &[][..],
        &[0x80][..],
        &[0x8c, 0x80, 7][..],
        &[0x2c, 0x00][..],
        &[0x5c][..],
        &[0x0c][..],
        &[0x0e, 0x10, 0x02, 0x80][..],
        // Four reference differences.
        &[0x5c, 0x05, 0x05, 0x05, 0x04, 7][..],
    ] {
        assert!(descriptor(bytes).is_err(), "{bytes:02x?}");
    }
}

#[test]
fn a_key_frame_is_a_unit_with_its_size_profile_and_depth() {
    let frames = ivf("vp9_p0_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let (out, failures) = feed(&mut d, &picture(0, 0, &frames[0], 1000));
    assert_eq!(failures, 0);
    assert_eq!(out.len(), 1);
    assert_eq!(&out[0].data[..], &frames[0][..]);
    assert!(out[0].keyframe && out[0].new_parameters);
    assert_eq!(d.params(), CodecParams::vp9(0, 8, Subsampling::Yuv420, 640, 360).unwrap());
}

#[test]
fn a_ten_bit_profile_two_stream_is_carried() {
    let frames = ivf("vp9_p2_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let (out, _) = feed(&mut d, &picture(0, 0, &frames[0], 1000));
    assert_eq!(out.len(), 1);
    assert_eq!(d.params(), CodecParams::vp9(2, 10, Subsampling::Yuv420, 640, 360).unwrap());
}

#[test]
fn every_frame_of_a_clip_comes_out_as_it_went_in() {
    let frames = ivf("vp9_arf_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let mut seq = 0u16;
    let mut all = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let packets = picture(seq, 3000 * i as u32, frame, 900);
        seq = seq.wrapping_add(packets.len() as u16);
        all.extend(packets);
    }
    let (out, failures) = feed(&mut d, &all);
    assert_eq!(failures, 0);
    assert_eq!(out.len(), frames.len());
    for (got, want) in out.iter().zip(&frames) {
        assert_eq!(&got.data[..], &want[..]);
    }
    assert!(out[0].keyframe);
}

#[test]
fn nothing_comes_out_before_a_key_frame() {
    let frames = ivf("vp9_p0_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let (out, failures) = feed(&mut d, &picture(0, 0, &frames[1], 1000));
    assert_eq!((out.len(), failures), (0, 0));
    let seq = count(&frames[1], 1000);
    let (out, _) = feed(&mut d, &picture(seq, 3000, &frames[0], 1000));
    assert_eq!(out.len(), 1);
    let seq = seq + count(&frames[0], 1000);
    let (out, _) = feed(&mut d, &picture(seq, 6000, &frames[1], 1000));
    assert_eq!((out.len(), out[0].keyframe), (1, false));
}

#[test]
fn spatial_layers_are_one_superframe() {
    let frames = ivf("vp9_p0_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let first = count(&frames[0], 700);
    let mut contiguous = layer(0, 0, &frames[0], 700, false);
    contiguous.extend(layer(first, 0, &frames[1], 700, true));
    let (out, failures) = feed(&mut d, &contiguous);
    assert_eq!(failures, 0);
    assert_eq!(out.len(), 1);
    let split = superframe::split(&out[0].data).unwrap();
    assert_eq!(split.frames, [&frames[0][..], &frames[1][..]]);
    assert!(out[0].keyframe);
}

#[test]
fn a_layer_frame_that_is_a_superframe_gives_its_frames_to_the_one_index() {
    let frames = ivf("vp9_arf_640x360");
    let hidden = frames.iter().position(|f| superframe::split(f).is_ok_and(|s| s.is_superframe())).unwrap();
    let inner = superframe::split(&frames[hidden]).unwrap().frames.len();
    let key = ivf("vp9_p0_640x360").remove(0);
    let mut all = layer(0, 0, &key, 700, false);
    all.extend(layer(count(&key, 700), 0, &frames[hidden], 700, true));
    let mut d = track("vp9", Codec::Vp9, CAP);
    let (out, _) = feed(&mut d, &all);
    assert_eq!(superframe::split(&out[0].data).unwrap().frames.len(), 1 + inner);
}

#[test]
fn a_gap_inside_a_picture_drops_it_and_the_pictures_up_to_the_next_key_frame() {
    let frames = ivf("vp9_p0_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let mut all = picture(0, 0, &frames[0], 1000);
    let seq = count(&frames[0], 1000);
    let mut lossy = picture(seq, 3000, &frames[1], 300);
    assert!(lossy.len() > 3);
    lossy.remove(1);
    let next = seq + count(&frames[1], 300);
    all.extend(lossy);
    all.extend(picture(next, 6000, &frames[2], 1000));
    let after = next + count(&frames[2], 1000);
    all.extend(picture(after, 9000, &frames[0], 1000));
    let (out, _) = feed(&mut d, &all);
    let kinds: Vec<(i64, bool)> = out.iter().map(|f| (f.pts, f.keyframe)).collect();
    assert_eq!(kinds, [(0, true), (9000, true)]);
}

#[test]
fn a_picture_joined_in_the_middle_is_skipped() {
    let frames = ivf("vp9_p0_640x360");
    let mut all = picture(0, 0, &frames[0], 500);
    all.remove(0);
    let seq = count(&frames[0], 500);
    all.extend(picture(seq, 3000, &frames[0], 500));
    let mut d = track("vp9", Codec::Vp9, CAP);
    let (out, failures) = feed(&mut d, &all);
    assert_eq!((out.len(), failures), (1, 0));
    assert_eq!(out[0].pts, 3000);
}

#[test]
fn a_picture_that_does_not_parse_is_an_error_and_the_next_key_frame_recovers() {
    let frames = ivf("vp9_p0_640x360");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let (out, failures) = feed(&mut d, &picture(0, 0, &[0x00, 0x11, 0x22, 0x33], 1000));
    assert_eq!((out.len(), failures), (0, 1));
    let (out, failures) = feed(&mut d, &picture(1, 3000, &frames[0], 1000));
    assert_eq!((out.len(), failures), (1, 0));
}

#[test]
fn a_resolution_switch_says_new_parameters() {
    let frames = ivf("vp9_ressw_640x360_1280x720");
    let mut d = track("vp9", Codec::Vp9, CAP);
    let mut seq = 0u16;
    let mut sizes = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let packets = picture(seq, 3000 * i as u32, frame, 1100);
        seq = seq.wrapping_add(packets.len() as u16);
        let (out, failures) = feed(&mut d, &packets);
        assert_eq!(failures, 0, "frame {i}");
        if out.iter().any(|f| f.new_parameters)
            && let CodecParams::Vp9 { width, height, .. } = d.params()
        {
            sizes.push((width, height));
        }
    }
    assert_eq!(sizes.first(), Some(&(640, 360)));
    assert!(sizes.contains(&(1280, 720)), "{sizes:?}");
    assert!(vp9::parse_header(&frames[0]).unwrap().is_key_frame());
}

#[test]
fn a_picture_over_the_cap_is_refused() {
    let frames = ivf("vp9_p0_640x360");
    let mut d = track("vp9", Codec::Vp9, 3000);
    let big = frames.iter().position(|f| f.len() > 3000).unwrap();
    let (out, failures) = feed(&mut d, &picture(0, 0, &frames[big], 1000));
    assert_eq!(out.len(), 0);
    assert!(failures >= 1);
}

#[test]
fn a_picture_of_more_than_eight_layer_frames_is_refused() {
    let frames = ivf("vp9_p0_640x360");
    let mut all = Vec::new();
    let mut seq = 0u16;
    for i in 0..9 {
        let packets = layer(seq, 0, &frames[0], 1 << 20, i == 8);
        seq += u16::try_from(packets.len()).unwrap();
        all.extend(packets);
    }
    let mut d = track("vp9", Codec::Vp9, 1 << 30);
    let (out, failures) = feed(&mut d, &all);
    assert_eq!((out.len(), failures), (0, 1));
}
