use super::*;

/// A 128 kbit/s 44.1 kHz stereo Layer III header, with the padding bit as asked.
fn header(padding: bool) -> [u8; 4] {
    [0xFF, 0xFB, 0x90 | if padding { 2 } else { 0 }, 0x00]
}

fn frame(padding: bool) -> Vec<u8> {
    let len = parse_header(&header(padding)).map_or(0, |h| h.frame_len());
    let mut out = vec![0u8; len];
    if let Some(h) = out.get_mut(..4) {
        h.copy_from_slice(&header(padding));
    }
    out
}

#[test]
fn reads_the_header_and_lengths_of_each_layer() {
    let h = parse_header(&header(false)).expect("header");
    assert_eq!((h.version, h.layer, h.bit_rate, h.sample_rate), (Version::V1, Layer::Three, 128_000, 44_100));
    assert_eq!((h.frame_len(), h.samples(), h.channels()), (417, 1152, 2));
    assert_eq!(parse_header(&header(true)).map(|h| h.frame_len()), Some(418));
    // MPEG-1 layer II, 192 kbit/s, 48 kHz: 576 bytes.
    assert_eq!(parse_header(&[0xFF, 0xFD, 0xA4, 0xC0]).map(|h| (h.frame_len(), h.channels())), Some((576, 1)));
    // MPEG-1 layer I, 384 kbit/s, 32 kHz: (12 * 384000 / 32000) * 4 = 576.
    assert_eq!(parse_header(&[0xFF, 0xFF, 0xC8, 0x00]).map(|h| (h.frame_len(), h.samples())), Some((576, 384)));
    // MPEG-2 layer III, 64 kbit/s, 22.05 kHz: 72 * 64000 / 22050 = 208, 576 samples.
    let v2 = parse_header(&[0xFF, 0xF3, 0x80, 0xC0]).expect("v2");
    assert_eq!((v2.frame_len(), v2.samples(), v2.sample_rate), (208, 576, 22_050));
    assert!(v2.params().is_ok());
    // MPEG-2.5 at 11.025 kHz.
    assert_eq!(parse_header(&[0xFF, 0xE3, 0x80, 0xC0]).map(|h| h.sample_rate), Some(11_025));
}

#[test]
fn refuses_reserved_and_free_format_headers() {
    for bad in [
        [0xFF, 0xE9, 0x90, 0], // reserved version 01
        [0xFF, 0xF9, 0x90, 0], // reserved layer 00
        [0xFF, 0xFB, 0x00, 0], // free format
        [0xFF, 0xFB, 0xF0, 0], // bit rate 1111
        [0xFF, 0xFB, 0x9C, 0], // sample rate 11
        [0xFE, 0xFB, 0x90, 0],
    ] {
        assert!(parse_header(&bad).is_none(), "{bad:02x?}");
    }
}

#[test]
fn splits_frames_past_a_tag_and_garbage() {
    let mut data = vec![b'I', b'D', b'3', 4, 0, 0, 0, 0, 0, 5, 1, 2, 3, 4, 5]; // a 5-byte ID3v2 tag
    let mut info = frame(false);
    if let Some(t) = info.get_mut(36..40) {
        t.copy_from_slice(b"Info");
    }
    data.extend(&info);
    let mut expected = Vec::new();
    for i in 0..6 {
        if i == 3 {
            data.extend([0x55; 7]); // garbage between frames
        }
        expected.push(data.len());
        data.extend(frame(i % 2 == 1));
    }
    data.extend(frame(false).get(..100).unwrap_or(&[])); // a cut last frame
    let frames = split_frames(&data);
    assert_eq!(frames.iter().map(|f| f.offset).collect::<Vec<_>>(), expected);
    assert_eq!(frames.iter().map(|f| f.len).collect::<Vec<_>>(), [417, 418, 417, 418, 417, 418]);
}

#[test]
fn the_clock_does_not_drift() {
    // 1152 samples at 44.1 kHz on a 90 kHz clock: 2351.02 ticks, whole after 4410 frames.
    assert_eq!(ticks(1152, 1, 44_100, 90_000), 2351);
    assert_eq!(ticks(1152, 4410, 44_100, 90_000), 10_368_000);
}

#[test]
fn survives_every_cut_and_noise() {
    let mut data = frame(false);
    data.extend(frame(true));
    for cut in 0..data.len() {
        let _ = split_frames(data.get(..cut).unwrap_or(&[]));
    }
    assert!(split_frames(&[0xFF; 3000]).is_empty());
    assert_eq!(id3v2_len(&[b'I', b'D', b'3', 3, 0, 0x10, 0, 0, 1, 0]), Some(10 + 128 + 10));
    assert_eq!(id3v2_len(&[b'I', b'D', b'3', 3, 0, 0, 0x80, 0, 0, 0]), None);
}
