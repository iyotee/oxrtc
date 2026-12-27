//! The scanner on hand-built fragments: every way a `trun` says where its
//! data is and what a sample is, and every file that must stop the scan.

use super::tests::fixture;
use super::*;

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut inner = (u32::from(version) << 24 | flags).to_be_bytes().to_vec();
    inner.extend_from_slice(body);
    boxed(kind, &inner)
}

fn be32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// The init of a one-track file (`vide`, avc1 with a minimal `avcC`), with
/// `trex` defaults.
fn init_bytes(track: u32, trex: [u32; 3]) -> Vec<u8> {
    let mvhd = full(b"mvhd", 0, 0, &be32(&[0, 0, 1000, 0, 0x0001_0000, 0x0100, 0, 0]));
    let avcc = boxed(b"avcC", &[1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 2, 0x67, 1, 1, 0, 1, 0x68]);
    let mut entry = vec![0u8; 6];
    entry.extend_from_slice(&[0, 1]);
    entry.extend_from_slice(&[0u8; 16]);
    entry.extend_from_slice(&[0, 64, 0, 48]);
    entry.extend_from_slice(&[0u8; 50]);
    entry.extend_from_slice(&avcc);
    let stsd = full(b"stsd", 0, 0, &[&be32(&[1])[..], &boxed(b"avc1", &entry)].concat());
    let stbl = boxed(b"stbl", &stsd);
    let minf = boxed(b"minf", &stbl);
    let hdlr = full(b"hdlr", 0, 0, &[&be32(&[0])[..], b"vide", &[0u8; 13]].concat());
    let mdhd = full(b"mdhd", 0, 0, &be32(&[0, 0, 90_000, 0, 0]));
    let mdia = boxed(b"mdia", &[mdhd, hdlr, minf].concat());
    let tkhd = full(b"tkhd", 0, 3, &be32(&[0, 0, track, 0, 0]));
    let trak = boxed(b"trak", &[tkhd, mdia].concat());
    let trex = full(b"trex", 0, 0, &be32(&[track, 1, trex[0], trex[1], trex[2]]));
    let mvex = boxed(b"mvex", &trex);
    let moov = boxed(b"moov", &[mvhd, trak, mvex].concat());
    [boxed(b"ftyp", b"isom\0\0\0\0isom"), moov].concat()
}

/// One part: a `moof` whose `trun` (flags `trun_flags`) and `tfhd` (flags
/// `tfhd_flags`, its tail `tfhd_tail`) are given, then an `mdat` of `payload`.
/// `fields` is what `trun` carries after its count, `data_offset` the offset
/// patched in when the flag is set (from the `moof`'s first byte).
struct Part<'a> {
    tfhd_flags: u32,
    tfhd_tail: Vec<u8>,
    tfdt: Option<(u8, u64)>,
    trun_version: u8,
    trun_flags: u32,
    count: u32,
    data_offset: Option<i32>,
    fields: Vec<u8>,
    payload: &'a [u8],
}

impl<'a> Part<'a> {
    fn new(payload: &'a [u8]) -> Self {
        Self {
            tfhd_flags: 0x02_0000,
            tfhd_tail: Vec::new(),
            tfdt: Some((1, 0)),
            trun_version: 0,
            trun_flags: 0,
            count: 0,
            data_offset: None,
            fields: Vec::new(),
            payload,
        }
    }

    fn build(&self, track: u32) -> Vec<u8> {
        let tfhd = full(b"tfhd", 0, self.tfhd_flags, &[&be32(&[track])[..], &self.tfhd_tail].concat());
        let tfdt = self.tfdt.map(|(v, t)| {
            if v == 1 { full(b"tfdt", 1, 0, &t.to_be_bytes()) } else { full(b"tfdt", 0, 0, &(t as u32).to_be_bytes()) }
        });
        let mut trun_body = be32(&[self.count]);
        if let Some(offset) = self.data_offset {
            trun_body.extend_from_slice(&offset.to_be_bytes());
        }
        trun_body.extend_from_slice(&self.fields);
        let trun = full(b"trun", self.trun_version, self.trun_flags, &trun_body);
        let traf = boxed(b"traf", &[tfhd, tfdt.unwrap_or_default(), trun].concat());
        let moof = boxed(b"moof", &[full(b"mfhd", 0, 0, &be32(&[1])), traf].concat());
        [moof, boxed(b"mdat", self.payload)].concat()
    }

    /// With `trun`'s data offset pointing at the `mdat`'s first byte.
    fn aimed(mut self, track: u32) -> Vec<u8> {
        self.trun_flags |= 1;
        self.data_offset = Some(0);
        let moof_len = self.build(track).len() - self.payload.len() - 8;
        self.data_offset = Some((moof_len + 8) as i32);
        self.build(track)
    }
}

fn scan(file: &[u8]) -> (Vec<SampleRef>, ScanEnd, u64) {
    let init = Init::parse(file).unwrap();
    let mut scanner = Scanner::new(file, &init).unwrap();
    let samples = scanner.by_ref().map(Result::unwrap).collect();
    (samples, scanner.end().unwrap(), scanner.valid_len())
}

fn file_of(trex: [u32; 3], parts: &[Vec<u8>]) -> Vec<u8> {
    [init_bytes(7, trex), parts.concat()].concat()
}

#[test]
fn every_field_in_the_trun() {
    // duration, size, flags, cts per sample; version 1: signed offsets.
    let mut part = Part::new(&[1, 2, 3, 4, 5, 6]);
    part.tfdt = Some((1, 5_000_000_000));
    part.trun_version = 1;
    part.trun_flags = 0x100 | 0x200 | 0x400 | 0x800;
    part.count = 2;
    part.fields = be32(&[40, 4, 0x0200_0000, (-20i32) as u32, 50, 2, 0x0101_0000, 10]);
    let file = file_of([0, 0, 0], &[part.aimed(7)]);
    let (samples, end, valid) = scan(&file);
    assert_eq!((end, valid), (ScanEnd::Clean, file.len() as u64));
    let first =
        SampleRef { track: 7, dts: 5_000_000_000, cts_offset: -20, duration: 40, size: 4, offset: 0, sync: true };
    let offset = file.len() as u64 - 6;
    assert_eq!(samples[0], SampleRef { offset, ..first });
    assert_eq!(
        samples[1],
        SampleRef {
            dts: 5_000_000_040,
            cts_offset: 10,
            duration: 50,
            size: 2,
            offset: offset + 4,
            sync: false,
            ..first
        }
    );
}

#[test]
fn a_version_0_composition_offset_is_unsigned() {
    let mut part = Part::new(&[0; 2]);
    part.trun_flags = 0x100 | 0x200 | 0x800;
    part.count = 1;
    part.fields = be32(&[10, 2, 0xffff_ff00]);
    let (samples, ..) = scan(&file_of([0, 0, 0], &[part.aimed(7)]));
    assert_eq!(samples[0].cts_offset, 0xffff_ff00);
}

#[test]
fn defaults_come_from_tfhd_then_trex_and_the_first_sample_flags_win_for_the_first() {
    // trex: duration 33, size 3, flags non-sync. tfhd overrides only the size.
    let mut part = Part::new(&[0; 10]);
    part.tfhd_flags = 0x02_0000 | 0x10;
    part.tfhd_tail = be32(&[5]);
    part.trun_flags = 0x4;
    part.count = 2;
    part.fields = Vec::new();
    // first_sample_flags is written before the per-sample fields: after the data offset.
    let mut body = part.aimed(7);
    // `aimed` put the data offset at trun's body start + 4 (after the count); first_sample_flags follows.
    let at = body.windows(4).position(|w| w == b"trun").unwrap() + 4 + 4 + 4 + 4;
    body.splice(at..at, 0u32.to_be_bytes());
    // Shift the offset by the 4 bytes the moof grew.
    let off = at - 4;
    let value = i32::from_be_bytes(body[off..off + 4].try_into().unwrap()) + 4;
    body[off..off + 4].copy_from_slice(&value.to_be_bytes());
    // Grow the enclosing boxes' sizes.
    for kind in [b"trun", b"traf", b"moof"] {
        let pos = body.windows(4).position(|w| w == kind).unwrap() - 4;
        let size = u32::from_be_bytes(body[pos..pos + 4].try_into().unwrap()) + 4;
        body[pos..pos + 4].copy_from_slice(&size.to_be_bytes());
    }
    let (samples, end, _) = scan(&file_of([33, 3, 0x0001_0000], &[body]));
    assert_eq!(end, ScanEnd::Clean);
    assert_eq!(
        samples.iter().map(|s| (s.duration, s.size, s.sync)).collect::<Vec<_>>(),
        [(33, 5, true), (33, 5, false)]
    );
    assert_eq!(samples[1].dts, 33);
}

#[test]
fn a_run_with_no_data_offset_starts_where_the_mdat_does() {
    let mut part = Part::new(&[9; 6]);
    part.tfhd_flags = 0; // no default-base-is-moof: the first traf's base is the moof
    part.trun_flags = 0x200;
    part.count = 2;
    part.fields = be32(&[2, 4]);
    // Without a data offset the data starts at the base, the moof's first byte: not in the mdat.
    let file = file_of([0, 0, 0], &[part.build(7)]);
    let init = Init::parse(&file).unwrap();
    let mut scanner = Scanner::new(&file[..], &init).unwrap();
    assert_eq!(scanner.by_ref().count(), 0);
    assert!(matches!(scanner.end(), Some(ScanEnd::Corrupt(_))), "{:?}", scanner.end());
    // With base_data_offset set to the mdat's data it is the file's, wherever it is.
    part.tfhd_flags = 0x1;
    part.tfhd_tail = 0u64.to_be_bytes().to_vec();
    let data_at = file_of([0, 0, 0], &[part.build(7)]).len() as u64 - 6;
    part.tfhd_tail = data_at.to_be_bytes().to_vec();
    let (samples, end, _) = scan(&file_of([0, 0, 0], &[part.build(7)]));
    assert_eq!(end, ScanEnd::Clean);
    assert_eq!(samples.iter().map(|s| (s.offset, s.size)).collect::<Vec<_>>(), [(data_at, 2), (data_at + 2, 4)]);
}

#[test]
fn the_decode_time_continues_from_the_part_before_without_a_tfdt() {
    let mut a = Part::new(&[0; 2]);
    a.tfdt = Some((0, 1000));
    a.trun_flags = 0x100 | 0x200;
    a.count = 1;
    a.fields = be32(&[40, 2]);
    let mut b = Part::new(&[0; 2]);
    b.tfdt = None;
    b.trun_flags = 0x100 | 0x200;
    b.count = 1;
    b.fields = be32(&[40, 2]);
    let (samples, ..) = scan(&file_of([0, 0, 0], &[a.aimed(7), b.aimed(7)]));
    assert_eq!(samples.iter().map(|s| s.dts).collect::<Vec<_>>(), [1000, 1040]);
}

#[test]
fn a_sample_outside_the_mdat_stops_the_scan_before_its_part() {
    let mut good = Part::new(&[0; 4]);
    good.trun_flags = 0x100 | 0x200;
    good.count = 1;
    good.fields = be32(&[40, 4]);
    let mut bad = Part::new(&[0; 4]);
    bad.trun_flags = 0x100 | 0x200;
    bad.count = 1;
    bad.fields = be32(&[40, 5000]);
    let first = good.aimed(7);
    let file = file_of([0, 0, 0], &[first.clone(), bad.aimed(7), first]);
    let (samples, end, valid) = scan(&file);
    assert_eq!(samples.len(), 1);
    assert!(matches!(end, ScanEnd::Corrupt("a sample outside the mdat that follows its moof")), "{end:?}");
    assert_eq!(valid, init_bytes(7, [0; 3]).len() as u64 + good_len(&file), "the end of the first part");
}

fn good_len(file: &[u8]) -> u64 {
    let init = Init::parse(file).unwrap();
    let mut at = init.header_len as usize;
    for _ in 0..2 {
        at += u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    }
    at as u64 - init.header_len
}

#[test]
fn a_trun_over_the_run_limit_and_a_moof_with_no_mdat_stop_the_scan() {
    let mut many = Part::new(&[]);
    many.trun_flags = 0x100;
    many.count = MAX_RUN_SAMPLES + 1;
    many.fields = vec![0; 4 * (MAX_RUN_SAMPLES as usize + 1)];
    let (_, end, _) = scan(&file_of([1, 1, 0], &[many.aimed(7)]));
    assert_eq!(end, ScanEnd::Corrupt("a trun with more samples than the reader walks"));
    let mut part = Part::new(&[1]);
    part.trun_flags = 0x200;
    part.count = 1;
    part.fields = be32(&[1]);
    let built = part.aimed(7);
    let moof_len = u32::from_be_bytes(built[..4].try_into().unwrap()) as usize;
    let twice = [built[..moof_len].to_vec(), built].concat();
    let (_, end, _) = scan(&file_of([0; 3], &[twice]));
    assert_eq!(end, ScanEnd::Corrupt("a moof with no mdat after it"));
}

#[test]
fn boxes_between_parts_and_64_bit_and_open_ended_sizes_are_walked() {
    let mut part = Part::new(&[7, 7, 7]);
    part.trun_flags = 0x100 | 0x200;
    part.count = 1;
    part.fields = be32(&[40, 3]);
    let one = part.aimed(7);
    let moof_len = u32::from_be_bytes(one[..4].try_into().unwrap()) as usize;
    // A free box between the moof and its mdat; a sidx and a free box after.
    let split = [one[..moof_len].to_vec(), boxed(b"free", &[0; 12]), one[moof_len..].to_vec()].concat();
    // The data offset now points 20 bytes too early: the free box is in the way, so aim past it.
    let mut fixed = split.clone();
    let at = fixed.windows(4).position(|w| w == b"trun").unwrap() + 4 + 4 + 4;
    let value = i32::from_be_bytes(fixed[at..at + 4].try_into().unwrap()) + 20;
    fixed[at..at + 4].copy_from_slice(&value.to_be_bytes());
    let file = file_of([0; 3], &[fixed, boxed(b"sidx", &[0; 8]), boxed(b"free", &[])]);
    let (samples, end, valid) = scan(&file);
    assert_eq!((samples.len(), end), (1, ScanEnd::Clean));
    assert!(valid < file.len() as u64, "the trailing boxes are not part of the last part");
    // An mdat that runs to the end of the file (size 0) is complete.
    let mut open = one.clone();
    let mdat_at = moof_len;
    open[mdat_at..mdat_at + 4].copy_from_slice(&0u32.to_be_bytes());
    let (samples, end, valid) = scan(&file_of([0; 3], &[open.clone()]));
    assert_eq!(
        (samples.len(), end, valid),
        (1, ScanEnd::Clean, init_bytes(7, [0; 3]).len() as u64 + open.len() as u64)
    );
    // A 64-bit size on the mdat.
    let mut wide = one[..mdat_at].to_vec();
    wide.extend_from_slice(&1u32.to_be_bytes());
    wide.extend_from_slice(b"mdat");
    wide.extend_from_slice(&(8u64 + 8 + 3).to_be_bytes());
    wide.extend_from_slice(&[7, 7, 7]);
    let at = wide.windows(4).position(|w| w == b"trun").unwrap() + 4 + 4 + 4;
    let value = i32::from_be_bytes(wide[at..at + 4].try_into().unwrap()) + 8;
    wide[at..at + 4].copy_from_slice(&value.to_be_bytes());
    let (samples, end, _) = scan(&file_of([0; 3], &[wide]));
    assert_eq!((samples.len(), end), (1, ScanEnd::Clean));
}

#[test]
fn the_init_limits_hold() {
    let file = fixture("h264aac/2026-12-08_09-59-55-717514_+0100.mp4");
    // A part before the moov.
    let ftyp_len = u32::from_be_bytes(file[..4].try_into().unwrap()) as usize;
    let early = [file[..ftyp_len].to_vec(), boxed(b"mdat", &[1, 2, 3])].concat();
    assert_eq!(Init::parse(&early).unwrap_err(), ReadError::NotInit("a part before the moov"));
    // A moov over 4 MiB.
    let mut huge = file[..ftyp_len].to_vec();
    huge.extend_from_slice(&((MAX_INIT_BYTES + 16) as u32).to_be_bytes());
    huge.extend_from_slice(b"moov");
    huge.resize(ftyp_len + MAX_INIT_BYTES + 16, 0);
    assert!(matches!(Init::parse(&huge), Err(ReadError::TooLarge { .. })), "{:?}", Init::parse(&huge));
    assert!(matches!(Init::read(&huge), Err(ReadError::TooLarge { .. })));
    // Nine tracks.
    let moov_at = ftyp_len;
    let moov_len = u32::from_be_bytes(file[moov_at..moov_at + 4].try_into().unwrap()) as usize;
    let moov = &file[moov_at + 8..moov_at + moov_len];
    let one = &init_bytes(1, [0; 3]);
    let trak_at = one.windows(4).position(|w| w == b"trak").unwrap() - 4;
    let trak_len = u32::from_be_bytes(one[trak_at..trak_at + 4].try_into().unwrap()) as usize;
    let trak = &one[trak_at..trak_at + trak_len];
    let mvhd_len = u32::from_be_bytes(moov[..4].try_into().unwrap()) as usize;
    let nine = boxed(b"moov", &[&moov[..mvhd_len], &trak.repeat(MAX_TRACKS + 1)].concat());
    let many = [file[..ftyp_len].to_vec(), nine].concat();
    assert!(matches!(Init::parse(&many), Err(ReadError::TooLarge { what: "tracks", .. })), "{:?}", Init::parse(&many));
}

const MAX_TRACKS: usize = crate::MAX_TRACKS;
