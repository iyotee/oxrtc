//! Small byte streams of each format, built by hand, for the unit tests and
//! the fuzz seeds. The real-path tests use FFmpeg's own files instead.

/// Annex B with the given units (4-byte start codes).
pub fn annexb(units: &[&[u8]]) -> Vec<u8> {
    units.iter().flat_map(|u| [&[0u8, 0, 0, 1][..], u].concat()).collect()
}

pub const SPS264: &[u8] = &[0x67, 0x42, 0x00, 0x1f, 0xe9, 0x40, 0x50, 0x1e, 0xd0];
pub const PPS264: &[u8] = &[0x68, 0xce, 0x3c, 0x80];
pub const IDR264: &[u8] = &[0x65, 0x88, 0x84, 0x00, 0x33, 0xff, 0x12, 0x34];
pub const SLICE264: &[u8] = &[0x41, 0x9a, 0x24, 0x6c, 0x41, 0xff];
pub const AUD264: &[u8] = &[0x09, 0xf0];
pub const VPS265: &[u8] = &[0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60];
pub const SPS265: &[u8] = &[0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90];
pub const PPS265: &[u8] = &[0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
pub const IDR265: &[u8] = &[0x26, 0x01, 0xaf, 0x08, 0x40, 0x12, 0x34];

pub fn h264() -> Vec<u8> {
    annexb(&[SPS264, PPS264, IDR264, SLICE264, SLICE264])
}

pub fn h264_with_aud() -> Vec<u8> {
    annexb(&[AUD264, SPS264, PPS264, IDR264, AUD264, SLICE264])
}

/// Three-byte start codes.
pub fn h264_short_codes() -> Vec<u8> {
    [SPS264, PPS264, IDR264].iter().flat_map(|u| [&[0u8, 0, 1][..], u].concat()).collect()
}

/// A stream joined mid-way: delimiter and slices, no parameter set.
pub fn h264_mid_gop() -> Vec<u8> {
    annexb(&[AUD264, SLICE264, AUD264, SLICE264, SLICE264])
}

pub fn h265() -> Vec<u8> {
    annexb(&[VPS265, SPS265, PPS265, IDR265, IDR265])
}

/// `n` transport packets of `stride` bytes, their sync byte `phase` bytes in.
pub fn ts(stride: usize, phase: usize, n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..n {
        let mut packet = vec![0x11u8; stride];
        if let Some(b) = packet.get_mut(phase) {
            *b = 0x47;
        }
        for (k, b) in packet.iter_mut().enumerate().skip(phase + 1).take(3) {
            *b = [0x40, 0x00, 0x10 | (i as u8 & 0x0f)][k - phase - 1];
        }
        out.extend_from_slice(&packet);
    }
    out
}

/// An ADTS frame of `len` bytes in total: AAC-LC, 44.1 kHz, stereo.
pub fn adts_frame(len: usize) -> Vec<u8> {
    let mut frame = vec![
        0xff,
        0xf1,
        (1 << 6) | (4 << 2),
        (2 << 6) | ((len >> 11) & 3) as u8,
        ((len >> 3) & 0xff) as u8,
        (((len & 7) << 5) | 0x1f) as u8,
        0xfc,
    ];
    frame.resize(len, 0x21);
    frame
}

pub fn adts(frames: usize) -> Vec<u8> {
    (0..frames).flat_map(|i| adts_frame(40 + i * 3)).collect()
}

pub fn wav() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32 + 160).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&8000u32.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&160u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 160]);
    out
}

pub fn y4m() -> Vec<u8> {
    [&b"YUV4MPEG2 W16 H16 F25:1 Ip A1:1 C420jpeg\nFRAME\n"[..], &[0x80; 384]].concat()
}

pub fn flv() -> Vec<u8> {
    vec![b'F', b'L', b'V', 1, 5, 0, 0, 0, 9, 0, 0, 0, 0, 18, 0, 0, 5]
}

pub fn jpeg() -> Vec<u8> {
    let mut out = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0];
    out.extend_from_slice(&[0xff, 0xdb, 0x00, 0x43, 0x00]);
    out.extend_from_slice(&[0x08; 64]);
    out.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 8, 0, 16, 0, 16, 1, 1, 0x11, 0]);
    out.extend_from_slice(&[0xff, 0xda, 0x00, 0x08, 1, 1, 0, 0, 0x3f, 0, 0x12, 0x34, 0xff, 0xd9]);
    out
}

pub fn mjpeg() -> Vec<u8> {
    [jpeg(), jpeg()].concat()
}

pub fn mpjpeg() -> Vec<u8> {
    let picture = jpeg();
    let head = format!("--ffmpeg\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", picture.len());
    [head.as_bytes(), &picture, b"\r\n"].concat()
}

/// A part head with everything the rule steps over.
pub fn mpjpeg_heads() -> Vec<u8> {
    let head = ["", "--my cam", "--my cam", "X-Timestamp: 1.5", "Content-Type: image/jpeg", "", ""];
    [head.join("\r\n").as_bytes(), &jpeg()].concat()
}

pub fn junk_then_mjpeg() -> Vec<u8> {
    [&b"\r\nsome junk\r\n"[..], &jpeg()].concat()
}

/// Everything a camera gateway might be pointed at by mistake.
pub fn false_positives() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "http 404",
            b"HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: 9\r\n\r\nnot found".to_vec(),
        ),
        ("http request", b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_vec()),
        ("garbage", b"GARBAGE GARBAGE GARBAGE GARBAGE GARBAGE".to_vec()),
        ("json", br#"{"error":"unauthorized","code":401}"#.to_vec()),
        ("html", b"<!DOCTYPE html><html><body>login</body></html>".to_vec()),
        ("png", [&b"\x89PNG\r\n\x1a\n"[..], &[0u8; 64]].concat()),
        ("zip", [&b"PK\x03\x04"[..], &[0u8; 64]].concat()),
        ("ssh banner", b"SSH-2.0-OpenSSH_9.6\r\n".to_vec()),
        ("markdown rule", b"-- a comment that is not a boundary\n".to_vec()),
        ("zeros", vec![0u8; 64]),
        ("text", b"just some text, not a video at all\n".repeat(40)),
        ("one G", b"G".to_vec()),
    ]
}

/// Every format, as a name and its bytes.
pub fn formats() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("h264", h264()),
        ("h264_aud", h264_with_aud()),
        ("h264_short_codes", h264_short_codes()),
        ("h264_mid_gop", h264_mid_gop()),
        ("h265", h265()),
        ("ts188", ts(188, 0, 6)),
        ("ts204", ts(204, 0, 6)),
        ("m2ts", ts(192, 4, 6)),
        ("adts", adts(5)),
        ("wav", wav()),
        ("y4m", y4m()),
        ("flv", flv()),
        ("mjpeg", mjpeg()),
        ("mpjpeg", mpjpeg()),
        ("mpjpeg_heads", mpjpeg_heads()),
        ("junk_mjpeg", junk_then_mjpeg()),
    ]
}

/// The pieces the sniffer's rules look for (start codes, NAL headers, sync bytes,
/// markers, boundary and header lines, signatures): what a property test strings
/// together at random.
pub fn tokens() -> Vec<Vec<u8>> {
    let t = |s: &[u8]| s.to_vec();
    let mut v = vec![
        t(&[0, 0, 1]),
        t(&[0, 0, 0, 1]),
        t(&[0]),
        t(&[0x67, 0x42, 0x00, 0x1f, 0xe9]),
        t(&[0x68, 0xce, 0x3c, 0x80]),
        t(&[0x65, 0x88, 0x84, 0x00]),
        t(&[0x41, 0x9a, 0x24]),
        t(&[0x09, 0xf0]),
        t(&[0x06, 0x05]),
        t(&[0x40, 0x01, 0x0c, 0x01]),
        t(&[0x42, 0x01, 0x01]),
        t(&[0x44, 0x01]),
        t(&[0x26, 0x01]),
        t(&[0x6e, 0xc0]),
        t(&[0x47]),
        t(&[0x47, 0x40, 0x00, 0x10]),
        t(&[0xff]),
        t(&[0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc]),
        t(&[0xff, 0xf9, 0x50, 0x80, 0x01, 0x7f, 0xfc]),
        t(&[0xff, 0xd8]),
        t(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, b'J', b'F', b'I', b'F']),
        t(&[0xff, 0xd8, 0xff, 0xdb, 0x00, 0x04, 0, 0]),
        t(&[0xff, 0xdb]),
        t(&[0xff, 0xc0]),
        t(b"--"),
        t(b"-"),
        t(b"--b\r\n"),
        t(b"--my b\r\n"),
        t(b"--b\n"),
        t(b"Content-Type: image/jpeg\r\n"),
        t(b"Content-Length: 12\r\n"),
        t(b"X-Timestamp: 1\r\n"),
        t(b"X_Id: 7\r\n"),
        t(b"\r\n"),
        t(b"\n"),
        t(b"\r"),
        t(b" "),
        t(b":"),
        t(b"RIFF"),
        t(b"WAVE"),
        t(b"YUV4MPEG2"),
        t(b"FLV\x01\x05\0\0\0\x09"),
        t(b"FLV"),
        t(b"HTTP/1.1 200"),
        t(b"GET /"),
        t(b"SSH-2"),
        t(b"<html"),
        t(b"{\""),
        t(b"ftyp"),
        t(&[0x1a, 0x45, 0xdf, 0xa3]),
    ];
    // a transport packet's worth of filler between sync bytes, on the three strides
    for stride in [188usize, 192, 204] {
        v.push(vec![0x11; stride - 4]);
        v.push(vec![0x47, 0x40, 0x00, 0x10]);
    }
    v
}
