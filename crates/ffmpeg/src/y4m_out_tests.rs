#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

/// The header line FFmpeg 8.0.1 writes for a 640x360 gray file.
const GRAY: &[u8] = b"YUV4MPEG2 W640 H360 F15:1 Ip A1:1 Cmono XYSCSS=MONO\n";

fn file(header: &[u8], frames: usize) -> Vec<u8> {
    let head = parse_header(header).unwrap();
    let mut out = header.to_vec();
    for _ in 0..frames {
        out.extend_from_slice(b"FRAME\n");
        out.resize(out.len() + usize::try_from(head.frame_len()).unwrap(), 7);
    }
    out
}

#[test]
fn the_header_ffmpeg_writes_is_read() {
    let head = parse_header(GRAY).unwrap();
    assert_eq!((head.width, head.height, head.rate, head.chroma), (640, 360, (15, 1), Chroma::Mono));
    assert_eq!(head.length, GRAY.len());
    assert_eq!(head.frame_len(), 640 * 360);
    let head = parse_header(b"YUV4MPEG2 W640 H360 F25:1 Ip A1:1 C420jpeg XYSCSS=420JPEG\nFRAME\n").unwrap();
    assert_eq!((head.chroma, head.frame_len(), head.length), (Chroma::C420, 640 * 360 * 3 / 2, 58));
}

#[test]
fn the_frame_size_of_each_colour_space() {
    let size = |c: &str, w: u32, h: u32| {
        parse_header(format!("YUV4MPEG2 W{w} H{h} F1:1 C{c}\n").as_bytes()).unwrap().frame_len()
    };
    assert_eq!(size("mono", 4, 4), 16);
    assert_eq!(size("mono16", 4, 4), 32);
    assert_eq!(size("420jpeg", 5, 3), 15 + 2 * 3 * 2);
    assert_eq!(size("420p10", 4, 4), (16 + 8) * 2);
    assert_eq!(size("422", 4, 4), 32);
    assert_eq!(size("444", 4, 4), 48);
    assert_eq!(size("411", 8, 2), 16 + 2 * 2 * 2);
    assert_eq!(size("444alpha", 2, 2), 16);
    // No `C`: 4:2:0, as the format says.
    assert_eq!(parse_header(b"YUV4MPEG2 W4 H4\n").unwrap().frame_len(), 24);
}

#[test]
fn what_is_not_a_header_is_said() {
    assert_eq!(parse_header(b"YUV4MPEG2 W640 H36"), Err(Y4mError::Incomplete));
    assert_eq!(parse_header(b""), Err(Y4mError::Incomplete));
    assert_eq!(parse_header(b"YUV4"), Err(Y4mError::Incomplete));
    for not in [&b"RIFF"[..], b"\x00\x00\x00\x01", b"YUV4MPEG3 W1 H1\n", b"YUV4MPEG2X W1 H1\n"] {
        assert_eq!(parse_header(not), Err(Y4mError::NotY4m), "{not:?}");
    }
    assert_eq!(parse_header(&[b"YUV4MPEG2 X".to_vec(), vec![b'a'; 300]].concat()), Err(Y4mError::TooLong));
    for bad in [
        &b"YUV4MPEG2 H360\n"[..],
        b"YUV4MPEG2 W640\n",
        b"YUV4MPEG2 W0 H360\n",
        b"YUV4MPEG2 W640 H99999\n",
        b"YUV4MPEG2 W-1 H360\n",
        b"YUV4MPEG2 W640 H360 F25:0\n",
        b"YUV4MPEG2 W640 H360 F25\n",
        b"YUV4MPEG2 W640 H360 C999\n",
        b"YUV4MPEG2 W640 H360 Cmono7\n",
        b"YUV4MPEG2 W6x0 H360\n",
        b"YUV4MPEG2 W640 H360 \xff\n",
        // A tag that starts with a multi-byte character: split in the middle of it, it panicked.
        "YUV4MPEG2 W4 H4 \u{e9}\n".as_bytes(),
        "YUV4MPEG2 \u{e9}W4 H4\n".as_bytes(),
    ] {
        assert!(matches!(parse_header(bad), Err(Y4mError::Bad(_))), "{bad:?}: {:?}", parse_header(bad));
    }
}

#[test]
fn frames_are_walked_whatever_the_way_the_bytes_are_cut() {
    let bytes = file(GRAY, 5);
    let head = parse_header(&bytes).unwrap();
    for cut in [1, 2, 5, 6, 7, 1000, 230_406, 230_407, usize::MAX] {
        let mut walk = Frames::after(&head);
        let body = &bytes[head.length..];
        let mut total = 0;
        for piece in body.chunks(cut.min(body.len())) {
            total += walk.feed(piece).unwrap();
        }
        assert_eq!((total, walk.done()), (5, 5), "cut at {cut}");
    }
}

#[test]
fn a_frame_line_with_parameters_is_one() {
    let head = parse_header(b"YUV4MPEG2 W2 H2 Cmono\n").unwrap();
    let mut walk = Frames::after(&head);
    assert_eq!(walk.feed(b"FRAME Ixyz\n\x01\x02\x03\x04FRAME\n\x01\x02\x03\x04").unwrap(), 2);
}

#[test]
fn what_is_not_a_frame_ends_the_walk() {
    let head = parse_header(b"YUV4MPEG2 W2 H2 Cmono\n").unwrap();
    for bad in [&b"FRAMX\n"[..], b"FRAMEX\n", b"\n", b"X", b"FRAME\n\x01\x02\x03\x04GARBAGE\n"] {
        let mut walk = Frames::after(&head);
        assert!(matches!(walk.feed(bad), Err(Y4mError::Frame(_))), "{bad:?}");
    }
    let mut walk = Frames::after(&head);
    assert_eq!(walk.feed(b"FR"), Ok(0));
    // A line that never ends is cut where it is too long.
    let mut walk = Frames::after(&head);
    let long = [b"FRAME ".to_vec(), vec![b'a'; MAX_FRAME_LINE]].concat();
    assert!(matches!(walk.feed(&long), Err(Y4mError::Frame(_))));
}
