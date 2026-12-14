use super::*;
use crate::samples;

fn verdict(data: &[u8]) -> Sniff {
    sniff(data)
}

fn is(format: Format) -> Sniff {
    Sniff::Is(format, 0)
}

#[test]
fn each_format_is_told_from_its_start() {
    for (name, data, want) in [
        ("h264", samples::h264(), is(Format::H264)),
        ("h264 with delimiters", samples::h264_with_aud(), is(Format::H264)),
        ("h264 with 3-byte codes", samples::h264_short_codes(), is(Format::H264)),
        ("h264 joined mid-way", samples::h264_mid_gop(), is(Format::H264)),
        ("h265", samples::h265(), is(Format::H265)),
        ("ts 188", samples::ts(188, 0, 6), is(Format::MpegTs { stride: 188 })),
        ("ts 204", samples::ts(204, 0, 6), is(Format::MpegTs { stride: 204 })),
        ("m2ts", samples::ts(192, 4, 6), is(Format::MpegTs { stride: 192 })),
        ("adts", samples::adts(5), is(Format::Adts)),
        ("wav", samples::wav(), is(Format::Wav)),
        ("y4m", samples::y4m(), is(Format::Y4m)),
        ("flv", samples::flv(), is(Format::Flv)),
        ("mjpeg", samples::mjpeg(), is(Format::Mjpeg)),
        ("mpjpeg", samples::mpjpeg(), is(Format::MultipartJpeg)),
    ] {
        assert_eq!(verdict(&data), want, "{name}");
        assert_eq!(sniff_at_end(&data), want, "{name} at the end");
    }
}

#[test]
fn a_picture_behind_junk_is_found_and_the_junk_skipped() {
    let data = samples::junk_then_mjpeg();
    let junk = data.len() - samples::jpeg().len();
    // The junk is text a first read can hold; the verdict waits for the picture's first segment to end.
    assert_eq!(verdict(&data), Sniff::Is(Format::Mjpeg, junk));
    assert!(matches!(verdict(data.get(..junk + 5).unwrap()), Sniff::NeedMore(_)));
}

#[test]
fn what_is_not_a_camera_stream_is_refused_at_once() {
    for (name, data) in samples::false_positives() {
        let seen = verdict(&data);
        assert!(matches!(seen, Sniff::Not | Sniff::NeedMore(_)), "{name}: {seen:?}");
        assert_eq!(sniff_at_end(&data), Sniff::Not, "{name} at the end");
    }
    // Recognised by signature: no need to wait for more.
    for name in ["http 404", "http request", "json", "html", "png", "zip", "ssh banner"] {
        let data = samples::false_positives().into_iter().find(|(n, _)| *n == name).unwrap().1;
        assert_eq!(verdict(&data), Sniff::Not, "{name}");
    }
}

#[test]
fn the_letter_g_is_not_a_transport_stream() {
    // go2rtc takes a stream whose first byte is 0x47 for MPEG-TS: an error page that starts with G.
    assert_eq!(verdict(b"GET /index.html HTTP/1.1\r\n\r\n"), Sniff::Not);
    assert_eq!(verdict(b"GARBAGE GARBAGE"), Sniff::NeedMore(189), "waits to see 0x47 again one packet on");
    let mut text = b"G".to_vec();
    text.resize(600, b'x');
    assert_eq!(verdict(&text), Sniff::Not);
}

#[test]
fn a_transport_stream_needs_its_sync_byte_three_times_after_the_first() {
    let data = samples::ts(188, 0, 8);
    assert_eq!(verdict(data.get(..564).unwrap()), Sniff::NeedMore(565));
    assert_eq!(verdict(data.get(..565).unwrap()), is(Format::MpegTs { stride: 188 }));
    let mut broken = data.clone();
    broken[376] = 0x00;
    assert_eq!(verdict(&broken), Sniff::Not);
}

#[test]
fn adts_needs_three_headers_that_chain_and_agree() {
    let data = samples::adts(4);
    assert!(matches!(verdict(data.get(..30).unwrap()), Sniff::NeedMore(_)));
    // Only a syncword is not ADTS.
    let mut lone = samples::adts_frame(40);
    lone.extend_from_slice(&[0u8; 200]);
    assert_eq!(verdict(&lone), Sniff::Not);
    // A second header with another sampling rate does not chain.
    let mut other = samples::adts_frame(40);
    let mut second = samples::adts_frame(40);
    second[2] = (1 << 6) | (3 << 2);
    other.extend_from_slice(&second);
    other.extend_from_slice(&samples::adts_frame(40));
    assert_eq!(verdict(&other), Sniff::Not);
    // A file of one frame, or two, is ADTS once it has ended.
    let one = samples::adts_frame(40);
    assert!(matches!(verdict(&one), Sniff::NeedMore(_)));
    assert_eq!(sniff_at_end(&one), is(Format::Adts));
    assert_eq!(sniff_at_end(&samples::adts(2)), is(Format::Adts));
    assert_eq!(sniff_at_end(one.get(..30).unwrap()), Sniff::Not, "a frame cut short is not evidence");
}

#[test]
fn annexb_is_told_from_unit_headers_and_never_took_mpeg_ps() {
    assert_eq!(verdict(&[0, 0, 1, 0xba, 0x44, 0, 4, 0x40, 4, 1, 0, 0, 3, 0xf8]), Sniff::Not);
    // Units that are not the same codec's, with no parameter set first.
    let mixed = samples::annexb(&[samples::SLICE264, samples::VPS265, samples::PPS264]);
    assert_eq!(verdict(&mixed), Sniff::Not);
    // A lone slice is not enough for a verdict, a parameter set alone is.
    let slice = samples::annexb(&[samples::SLICE264]);
    assert!(matches!(verdict(&slice), Sniff::NeedMore(_)));
    assert_eq!(sniff_at_end(&slice), Sniff::Not);
    assert_eq!(sniff_at_end(&samples::annexb(&[samples::SPS264])), is(Format::H264));
    assert_eq!(sniff_at_end(&samples::annexb(&[samples::VPS265])), is(Format::H265));
    // Zero bytes before a start code are allowed up to a few.
    assert_eq!(verdict(&[&[0u8; 5][..], &[1], &samples::h264()[4..]].concat()), is(Format::H264));
    assert_eq!(verdict(&[0u8; 20]), Sniff::Not);
}

#[test]
fn multipart_needs_a_boundary_line_and_a_part_header() {
    assert_eq!(verdict(&samples::mpjpeg()), is(Format::MultipartJpeg));
    assert_eq!(verdict(b"--boundary\nContent-Type: image/jpeg\n\n"), is(Format::MultipartJpeg));
    // Headers and no `Content-` among them, then something that is no picture.
    assert_eq!(verdict(b"--boundary\r\nX-Other: 1\r\n\r\nhello"), Sniff::Not);
    assert_eq!(verdict(b"--boundary\r\nSELECT * FROM t\r\n"), Sniff::Not);
    assert_eq!(verdict(b"--a\r\n--a\r\n--a\r\n--a\r\n"), Sniff::Not);
    // A head that never reaches `Content-` within its bound.
    let long = [&b"--boundary\r\n"[..], &b"X-Pad: 0123456789\r\n".repeat(60), b"Content-Type: image/jpeg\r\n"].concat();
    assert_eq!(verdict(&long), Sniff::Not);
    assert_eq!(verdict(b"---\n"), Sniff::Not);
    assert_eq!(verdict(b"-- not a boundary\n"), Sniff::Not);
    assert!(matches!(verdict(b"--bound"), Sniff::NeedMore(_)));
    assert_eq!(verdict(&[b"--".to_vec(), vec![b'a'; 90]].concat()), Sniff::Not);
}

/// The verdict of `data`, which no shorter cut of it may contradict.
fn settled(data: &[u8]) -> Sniff {
    let whole = verdict(data);
    for k in 0..data.len() {
        let seen = verdict(&data[..k]);
        assert!(matches!(seen, Sniff::NeedMore(_)) || seen == whole, "{seen:?} at {k}, then {whole:?}");
    }
    whole
}

/// What go2rtc 1.9.15 reads on a `tcp://` source (measured, D77), and what it
/// answers HTTP 500 to and is as much a camera's stream.
#[test]
fn the_part_heads_cameras_send_are_all_read() {
    let part = |head: &str| [head.as_bytes(), &samples::jpeg()].concat();
    let typed = "Content-Type: image/jpeg\r\n\r\n";
    for (name, data, skip) in [
        ("another header first", part(&format!("--b\r\nX-Timestamp: 1.5\r\n{typed}")), 0),
        ("the boundary twice", part(&format!("--b\r\n--b\r\n{typed}")), 0),
        ("a line end before it", part(&format!("\r\n--b\r\n{typed}")), 2),
        ("no header at all", part("--b\r\n\r\n"), 0),
        ("a space inside the boundary", part(&format!("--my boundary\r\n{typed}")), 0),
        ("a length and no type", part("--b\r\nX_Id: 7\r\nContent-Length: 9\r\n\r\n"), 0),
    ] {
        assert_eq!(settled(&data), Sniff::Is(Format::MultipartJpeg, skip), "{name}");
    }
}

/// Found by `raw_sniff` under libFuzzer: a second delimiter still arriving was
/// judged as a header's name, so the stream was no format until its line ended.
#[test]
fn a_boundary_sent_again_is_not_refused_while_it_arrives() {
    let typed = "Content-Type: image/jpeg\r\n\r\n";
    for boundary in ["my boundary", "=_frame=", "a'(b)+c,d./e:f?g"] {
        let data = [format!("--{boundary}\r\n--{boundary}\r\n{typed}").as_bytes(), &samples::jpeg()].concat();
        assert_eq!(settled(&data), is(Format::MultipartJpeg), "{boundary}");
    }
    // What is no delimiter is still refused before its line ends.
    assert_eq!(verdict(b"--a\r\n--a\"b"), Sniff::Not);
    assert_eq!(verdict(b"--a\r\n--a\r\n--a\r\n--a"), Sniff::Not);
}

#[test]
fn fill_bytes_before_a_pictures_first_marker_are_jpegs_own() {
    let jpeg = samples::jpeg();
    let filled = |n: usize| [&jpeg[..2], &vec![0xff; n][..], &jpeg[2..]].concat();
    assert_eq!(settled(&filled(1)), is(Format::Mjpeg));
    assert_eq!(settled(&filled(8)), is(Format::Mjpeg));
    assert_eq!(settled(&filled(20)), Sniff::Not);
}

#[test]
fn a_parameter_set_first_decides_whatever_follows_it() {
    // An SPS, a PPS and an SVC prefix unit (type 14), which no rule names.
    let svc = samples::annexb(&[samples::SPS264, &[0x6e, 0xc0, 0x80, 0x07], samples::PPS264]);
    assert_eq!(settled(&svc), is(Format::H264));
    // A video parameter set followed by a reserved unit type of H.265.
    let reserved = samples::annexb(&[samples::VPS265, &[0x54, 0x01, 0x00], samples::VPS265]);
    assert_eq!(settled(&reserved), is(Format::H265));
}

#[test]
fn riff_must_be_wave_and_flv_must_be_a_header() {
    assert_eq!(verdict(b"RIFF\x10\0\0\0AVI LIST"), Sniff::Not);
    assert_eq!(verdict(b"RIFF\x10\0\0\0WEBPVP8 "), Sniff::Not);
    assert_eq!(verdict(b"FLV\x02\x05\0\0\0\x09"), Sniff::Not);
    assert_eq!(verdict(b"FLV\x01\xff\0\0\0\x09"), Sniff::Not, "reserved flag bits");
    assert_eq!(verdict(b"YUV4MPEG2X"), Sniff::Not);
}

#[test]
fn a_jpeg_after_junk_needs_its_segment_chain_not_just_a_marker() {
    // FF D8 FF DB in the middle of text, without a segment that ends at a marker.
    let mut text = b"hello \xff\xd8\xff\xdb\x00\x43".to_vec();
    text.extend_from_slice(&[0x08; 20]);
    text.resize(5000, b'x');
    assert_eq!(verdict(&text), Sniff::Not);
    // A ZIP that stores a picture is a ZIP.
    let zip = [&b"PK\x03\x04"[..], &[0u8; 20], &samples::jpeg()].concat();
    assert_eq!(verdict(&zip), Sniff::Not);
}

#[test]
fn nothing_yet_waits_and_nothing_at_the_end_is_not() {
    assert_eq!(verdict(&[]), Sniff::NeedMore(1));
    assert_eq!(sniff_at_end(&[]), Sniff::Not);
}

#[test]
fn a_verdict_never_changes_at_any_cut_of_any_format() {
    for (name, data) in samples::formats().into_iter().chain(samples::false_positives()) {
        let mut decided: Option<Sniff> = None;
        for k in 0..=data.len() {
            let seen = verdict(&data[..k]);
            match seen {
                Sniff::NeedMore(n) => {
                    assert!(decided.is_none(), "{name}: undecided after {decided:?} at {k}");
                    assert!(n > k && n <= MAX_SNIFF, "{name}: NeedMore({n}) at {k}");
                }
                Sniff::Is(_, skip) => {
                    assert!(skip <= k, "{name}: skip {skip} at {k}");
                    assert!(decided.is_none() || decided == Some(seen), "{name}: {decided:?} then {seen:?} at {k}");
                    decided = Some(seen);
                }
                Sniff::Not => {
                    assert!(decided.is_none() || decided == Some(seen), "{name}: {decided:?} then {seen:?} at {k}");
                    decided = Some(seen);
                }
            }
        }
        // A text that only might become a stream (a lone G) waits for more bytes.
        if samples::formats().iter().any(|(n, _)| *n == name) {
            assert!(decided.is_some(), "{name}: never decided in {} bytes", data.len());
        }
    }
}

#[test]
fn the_end_of_the_input_only_settles_what_was_waiting() {
    for (name, data) in samples::formats().into_iter().chain(samples::false_positives()) {
        for k in 0..=data.len() {
            let prefix = &data[..k];
            let end = sniff_at_end(prefix);
            assert!(!matches!(end, Sniff::NeedMore(_)), "{name}: at the end of {k} bytes");
            if let seen @ (Sniff::Is(..) | Sniff::Not) = verdict(prefix) {
                assert_eq!(end, seen, "{name}: {k} bytes");
            }
        }
    }
}

/// Found by a review probe that strung the sniffer's own tokens at random: the
/// verdict was given and taken back when four bytes at offset 4 spelled an MP4
/// box type (a JPEG told at its fourth byte became "none" at its eighth; a WAVE
/// whose size field spells "free" was "none" until its twelfth byte said WAVE).
#[test]
fn bytes_that_spell_a_box_type_never_take_back_a_verdict() {
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xc0];
    jpeg.extend_from_slice(b"ftyp");
    jpeg.extend_from_slice(&[0x47, 0x40, 0x00, 0x10, 0x7b, 0x22]);
    assert_eq!(settled(&jpeg), is(Format::Mjpeg));
    for tag in ["ftyp", "moov", "mdat", "free", "wide", "skip"] {
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(tag.as_bytes());
        wav.extend_from_slice(&samples::wav()[8..]);
        assert_eq!(settled(&wav), is(Format::Wav), "{tag}");
    }
}
