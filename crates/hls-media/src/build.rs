//! A small writer of init segments for the tests and the fuzz harness, apart
//! from the parser and from `oxrtc-mp4`'s writer: whatever box the parser must
//! read, this can make, with the fields set the way a test needs.

/// Parameter sets of libx264 (FFmpeg 8.0.1, High 640x360) and of libx265 (Main 1080p).
pub const H264_SPS: [u8; 26] = [
    0x67, 0x64, 0x00, 0x1e, 0xac, 0xd9, 0x40, 0xa0, 0x2f, 0xf9, 0x70, 0x11, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x00,
    0x03, 0x00, 0x32, 0x0f, 0x16, 0x2d, 0x96,
];
/// The PPS beside [`H264_SPS`].
pub const H264_PPS: [u8; 6] = [0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0];
/// An H.265 VPS.
pub const H265_VPS: [u8; 24] = [
    0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03,
    0x00, 0x78, 0x95, 0x98, 0x09,
];
/// An H.265 SPS (Main, 1920x1080).
pub const H265_SPS: [u8; 42] = [
    0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x78, 0xa0,
    0x03, 0xc0, 0x80, 0x10, 0xe5, 0x96, 0x56, 0x69, 0x24, 0xca, 0xf0, 0x16, 0x80, 0x80, 0x00, 0x00, 0x03, 0x00, 0x80,
    0x00, 0x00, 0x0c, 0x84,
];
/// An H.265 PPS.
pub const H265_PPS: [u8; 7] = [0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
/// An AAC-LC `AudioSpecificConfig`, 48 kHz stereo.
pub const ASC_LC_48K_STEREO: [u8; 2] = [0x11, 0x90];

/// A box.
pub fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(body.len() + 8).unwrap_or(u32::MAX).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// A box with a 64-bit size.
pub fn bx64(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = 1u32.to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(&u64::try_from(body.len() + 16).unwrap_or(u64::MAX).to_be_bytes());
    out.extend_from_slice(body);
    out
}

/// A full box.
pub fn full(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
    bx(kind, &[&[version, 0, 0, 0], body].concat())
}

fn sized(set: &[u8]) -> Vec<u8> {
    [&u16::try_from(set.len()).unwrap_or(u16::MAX).to_be_bytes()[..], set].concat()
}

/// An `avcC` box.
pub fn avcc(length_size: u8, sps: &[&[u8]], pps: &[&[u8]]) -> Vec<u8> {
    let mut body = vec![1, 0x64, 0, 0x1e, 0xFC | (length_size - 1), 0xE0 | u8::try_from(sps.len()).unwrap_or(0)];
    sps.iter().for_each(|s| body.extend(sized(s)));
    body.push(u8::try_from(pps.len()).unwrap_or(0));
    pps.iter().for_each(|s| body.extend(sized(s)));
    bx(b"avcC", &body)
}

/// An `hvcC` box with arrays of (NAL type, sets).
pub fn hvcc(length_size: u8, arrays: &[(u8, &[&[u8]])]) -> Vec<u8> {
    let mut body = vec![1];
    body.extend([0u8; 20]);
    body.push(0xFC | (length_size - 1));
    body.push(u8::try_from(arrays.len()).unwrap_or(0));
    for (kind, sets) in arrays {
        body.push(0x80 | kind);
        body.extend(u16::try_from(sets.len()).unwrap_or(0).to_be_bytes());
        sets.iter().for_each(|s| body.extend(sized(s)));
    }
    bx(b"hvcC", &body)
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    // Four-byte length form, as FFmpeg writes it.
    let n = body.len();
    let mut out = vec![
        tag,
        0x80 | u8::try_from((n >> 21) & 0x7F).unwrap_or(0),
        0x80 | u8::try_from((n >> 14) & 0x7F).unwrap_or(0),
    ];
    out.push(0x80 | u8::try_from((n >> 7) & 0x7F).unwrap_or(0));
    out.push(u8::try_from(n & 0x7F).unwrap_or(0));
    out.extend_from_slice(body);
    out
}

/// An `esds` box.
pub fn esds(object_type: u8, asc: &[u8]) -> Vec<u8> {
    let mut dc = vec![object_type, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    dc.extend(descriptor(5, asc));
    let mut es = vec![0, 1, 0];
    es.extend(descriptor(4, &dc));
    es.extend(descriptor(6, &[2]));
    full(b"esds", 0, &descriptor(3, &es))
}

/// A `dOps` box.
pub fn dops(channels: u8, family: u8) -> Vec<u8> {
    bx(b"dOps", &[0, channels, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, family])
}

/// A `dfLa` box with a STREAMINFO of this rate and channel count.
pub fn dfla(rate: u32, channels: u8) -> Vec<u8> {
    let mut info = vec![0u8; 34];
    let word = (rate << 12) | (u32::from(channels - 1) << 9) | (15 << 4);
    info.splice(10..14, word.to_be_bytes());
    full(b"dfLa", 0, &[&[0x80, 0, 0, 34][..], &info].concat())
}

/// A visual sample entry.
pub fn visual(fourcc: &[u8; 4], width: u16, height: u16, children: &[u8]) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0, 0, 0, 0, 1];
    body.extend([0u8; 16]);
    body.extend(width.to_be_bytes());
    body.extend(height.to_be_bytes());
    body.extend([0u8; 50]);
    body.extend_from_slice(children);
    bx(fourcc, &body)
}

/// An audio sample entry of version 0.
pub fn audio(fourcc: &[u8; 4], channels: u16, rate: u32, children: &[u8]) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0, 0, 0, 0, 1, 0, 0];
    body.extend([0u8; 6]);
    body.extend(channels.to_be_bytes());
    body.extend([0, 16, 0, 0, 0, 0]);
    body.extend((rate << 16).to_be_bytes());
    body.extend_from_slice(children);
    bx(fourcc, &body)
}

/// A `sinf` box: the original format, a scheme and a `tenc` of this key.
pub fn sinf(original: &[u8; 4], scheme: &[u8; 4], pattern: Option<(u8, u8)>, constant_iv: Option<&[u8]>) -> Vec<u8> {
    let schm = full(b"schm", 0, &[&scheme[..], &[0, 1, 0, 0][..]].concat());
    let mut tenc =
        vec![0, if pattern.is_some() { (pattern.map_or(0, |p| p.0) << 4) | pattern.map_or(0, |p| p.1) } else { 0 }];
    tenc.push(1);
    tenc.push(if constant_iv.is_some() { 0 } else { 8 });
    tenc.extend([0x42u8; 16]);
    if let Some(iv) = constant_iv {
        tenc.push(u8::try_from(iv.len()).unwrap_or(0));
        tenc.extend_from_slice(iv);
    }
    let tenc = full(b"tenc", u8::from(pattern.is_some()), &tenc);
    bx(b"sinf", &[bx(b"frma", original), schm, bx(b"schi", &tenc)].concat())
}

/// What a `trak` is made of.
pub struct TrackSpec<'a> {
    /// `tkhd`'s id.
    pub id: u32,
    /// `hdlr`'s type.
    pub handler: &'a [u8; 4],
    /// `mdhd`'s timescale.
    pub timescale: u32,
    /// `mdhd`'s language code, 15 bits.
    pub language: u16,
    /// A whole sample entry box.
    pub entry: Vec<u8>,
    /// A leading empty edit and the first media time.
    pub edit: Option<(u32, i32)>,
    /// Whether `mdhd` and `tkhd` use their 64-bit versions.
    pub wide: bool,
}

/// A `trak` box.
pub fn trak(spec: &TrackSpec<'_>) -> Vec<u8> {
    let v = u8::from(spec.wide);
    let skip = if spec.wide { 16 } else { 8 };
    let tkhd = full(b"tkhd", v, &[&vec![0u8; skip][..], &spec.id.to_be_bytes()[..], &[0u8; 72][..]].concat());
    let mdhd = full(
        b"mdhd",
        v,
        &[
            &vec![0u8; skip][..],
            &spec.timescale.to_be_bytes()[..],
            &vec![0u8; if spec.wide { 8 } else { 4 }][..],
            &spec.language.to_be_bytes()[..],
            &[0, 0][..],
        ]
        .concat(),
    );
    let hdlr = full(b"hdlr", 0, &[&[0u8; 4][..], &spec.handler[..], &[0u8; 12][..], &[0][..]].concat());
    let stsd = full(b"stsd", 0, &[&1u32.to_be_bytes()[..], &spec.entry[..]].concat());
    let stbl = bx(b"stbl", &stsd);
    let minf = bx(b"minf", &stbl);
    let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
    let mut parts = vec![tkhd, mdia];
    if let Some((empty, media)) = spec.edit {
        let mut list = 2u32.to_be_bytes().to_vec();
        list.extend([&empty.to_be_bytes()[..], &(-1i32).to_be_bytes()[..], &[0, 1, 0, 0][..]].concat());
        list.extend([&0u32.to_be_bytes()[..], &media.to_be_bytes()[..], &[0, 1, 0, 0][..]].concat());
        parts.push(bx(b"edts", &full(b"elst", 0, &list)));
    }
    bx(b"trak", &parts.concat())
}

/// `ftyp` and `moov` of these `trak` boxes, with a `trex` for each of ids 1 to `trex`.
pub fn init(traks: &[Vec<u8>], trex: u32, extra: &[u8]) -> Vec<u8> {
    let ftyp = bx(b"ftyp", &[&b"iso6"[..], &[0, 0, 0, 1][..], &b"iso6cmfc"[..]].concat());
    let mvhd = full(b"mvhd", 0, &[&[0u8; 8][..], &1000u32.to_be_bytes()[..], &[0u8; 4][..], &[0u8; 80][..]].concat());
    let mut moov = mvhd;
    moov.extend(traks.concat());
    let trexes: Vec<u8> = (1..=trex)
        .flat_map(|id| full(b"trex", 0, &[&id.to_be_bytes()[..], &1u32.to_be_bytes()[..], &[0u8; 12][..]].concat()))
        .collect();
    moov.extend(bx(b"mvex", &trexes));
    moov.extend_from_slice(extra);
    [ftyp, bx(b"moov", &moov)].concat()
}

/// A track of an AVC video with the parameter sets above.
pub fn avc_track(id: u32) -> Vec<u8> {
    let entry = visual(b"avc1", 640, 360, &avcc(4, &[&H264_SPS], &[&H264_PPS]));
    trak(&TrackSpec { id, handler: b"vide", timescale: 90_000, language: 0x55C4, entry, edit: None, wide: false })
}

/// A track of AAC-LC 48 kHz stereo.
pub fn aac_track(id: u32) -> Vec<u8> {
    let entry = audio(b"mp4a", 2, 48_000, &esds(0x40, &ASC_LC_48K_STEREO));
    trak(&TrackSpec {
        id,
        handler: b"soun",
        timescale: 48_000,
        language: 0x55C4,
        entry,
        edit: Some((0, 1024)),
        wide: false,
    })
}
