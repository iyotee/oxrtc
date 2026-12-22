//! The init segment and the scanner on real files: what MediaMTX 1.21.3
//! recorded (the S1 fixtures) and what the writer writes, the independent
//! test reader (`crate::reader`) as the oracle.

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::*;
use crate::fuzzing::{H264_PPS, H264_SPS, H265_PPS, H265_SPS, H265_VPS, hex};
use crate::reader::{read_fragment, read_init};
use crate::{Fragmenting, Options, Writer};

pub(super) const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../recstore/tests/fixtures/rec");

pub(super) fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}/{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

const H264_AAC: [&str; 2] =
    ["h264aac/2026-12-08_09-59-55-717514_+0100.mp4", "h264aac/2026-12-08_09-59-59-622291_+0100.mp4"];
const MJPEG_G711: [&str; 2] =
    ["mjpegg711/2026-12-08_09-59-53-435935_+0100.mp4", "mjpegg711/2026-12-08_09-59-56-163788_+0100.mp4"];

/// Every sample of `file` as the test reader sees it, in file order, with the
/// offset of its bytes: the oracle of the scanner.
pub(super) fn oracle(file: &[u8]) -> Vec<SampleRef> {
    let init = read_init(file).unwrap();
    let mut out = Vec::new();
    let tops = crate::reader::atoms(file, 0).unwrap();
    let mut moof = None;
    for top in &tops {
        match &top.kind {
            b"moof" => moof = Some(top),
            b"mdat" => {
                let moof = moof.take().unwrap();
                let from = moof.offset;
                let fragment =
                    read_fragment(file.get(from..top.offset + top.whole.len()).unwrap(), &init.trex).unwrap();
                let mut at = top.offset + top.whole.len() - top.body.len();
                // Samples sit in the mdat in run order: the writers here write them so.
                for run in &fragment.runs {
                    for s in &run.samples {
                        out.push(SampleRef {
                            track: run.track_id,
                            dts: s.decode_time,
                            cts_offset: s.composition_offset,
                            duration: s.duration,
                            size: s.data.len() as u32,
                            offset: at as u64,
                            sync: s.flags & 0x0001_0000 == 0,
                        });
                        assert_eq!(file.get(at..at + s.data.len()).unwrap(), &s.data[..], "oracle offsets");
                        at += s.data.len();
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn scan(file: &[u8]) -> (Init, Vec<SampleRef>, ScanEnd, u64) {
    let init = Init::parse(file).unwrap();
    let mut scanner = Scanner::new(file, &init).unwrap();
    let samples: Vec<SampleRef> = scanner.by_ref().map(Result::unwrap).collect();
    (init, samples, scanner.end().unwrap(), scanner.valid_len())
}

#[test]
fn mediamtx_h264_and_aac_init_reads_to_the_cores_tracks() {
    let file = fixture(H264_AAC[0]);
    let init = Init::parse(&file).unwrap();
    assert_eq!(init.timescale, 1000);
    assert!(init.fragmented);
    assert_eq!(init.tracks.len(), 2);
    let (video, audio) = (&init.tracks[0], &init.tracks[1]);
    assert!(video.is_video() && audio.is_audio());
    assert_eq!(&video.entry.fourcc, b"avc1");
    assert_eq!((video.entry.width, video.entry.height), (128, 96));
    assert_eq!(&video.entry.config_kind, b"avcC");
    let info = video.track_info().unwrap();
    assert_eq!((info.codec, info.clock_rate), (Codec::H264, video.timescale));
    assert!(matches!(info.params, CodecParams::H264 { .. }), "{:?}", info.params);
    assert_eq!(&audio.entry.fourcc, b"mp4a");
    assert_eq!((audio.entry.channels, audio.entry.object_type), (1, Some(0x40)));
    let info = audio.track_info().unwrap();
    assert_eq!((info.codec, info.channels, info.clock_rate), (Codec::Aac, 1, 16_000));
    assert!(matches!(info.params, CodecParams::Aac { ref config } if !config.is_empty()));
    assert!(init.mtxi.is_some(), "MediaMTX's mtxi");
    assert!(init.header_len > 0 && init.header_len < file.len() as u64);
}

#[test]
fn mediamtx_mjpeg_and_g711_entries_are_named_and_hide_nothing() {
    let file = fixture(MJPEG_G711[0]);
    let init = Init::parse(&file).unwrap();
    assert_eq!(init.tracks.len(), 2);
    let (video, audio) = (&init.tracks[0], &init.tracks[1]);
    assert_eq!(&video.entry.fourcc, b"mp4v");
    assert_eq!(video.entry.object_type, Some(0x6C), "JPEG");
    assert_eq!(&audio.entry.fourcc, b"ipcm");
    assert_eq!(&audio.entry.config_kind, b"pcmC");
    assert_eq!((audio.entry.channels, audio.entry.rate), (1, 8000));
    assert_eq!(video.track_info().unwrap_err(), ReadError::UnsupportedEntry(*b"mp4v"));
    assert_eq!(audio.track_info().unwrap_err(), ReadError::UnsupportedEntry(*b"ipcm"));
    // The samples are all there for the scanner.
    let (_, samples, end, valid) = scan(&file);
    assert!(samples.len() > 20 && end == ScanEnd::Clean && valid == file.len() as u64, "{end:?}");
    let of = |id| samples.iter().filter(|s| s.track == id).count();
    // MediaMTX's M-JPEG segments hold sound only, in both fixtures (ffprobe sees 47 and 31
    // packets, all audio): the pictures are not in the files, whatever was published.
    assert_eq!((of(video.id), of(audio.id)), (0, 47));
    let (_, later, ..) = scan(&fixture(MJPEG_G711[1]));
    assert_eq!(later.iter().filter(|s| s.track == audio.id).count(), 31);
    assert!(later.iter().all(|s| s.track == audio.id));
}

#[test]
fn mediamtx_fixtures_scan_to_the_oracles_samples() {
    for name in H264_AAC.iter().chain(&MJPEG_G711) {
        let file = fixture(name);
        let (_, samples, end, valid) = scan(&file);
        assert_eq!(samples, oracle(&file), "{name}");
        assert_eq!((end, valid), (ScanEnd::Clean, file.len() as u64), "{name}");
        assert!(samples.iter().filter(|s| s.sync).count() >= 1, "{name}");
    }
}

#[test]
fn init_read_through_a_file_is_init_parse() {
    let name = H264_AAC[0];
    let from_file = Init::read(&std::fs::File::open(format!("{FIXTURES}/{name}")).unwrap()).unwrap();
    assert_eq!(from_file, Init::parse(&fixture(name)).unwrap());
}

/// An H.264 + AAC + Opus + A-law file of the writer, its frames written one
/// fragment each, B-frame offsets in the video.
pub(super) fn writer_file(fragmenting: Fragmenting) -> (Vec<u8>, Vec<TrackInfo>) {
    let tracks = vec![
        TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) }),
        TrackInfo::audio(Codec::Aac, 48_000, 2)
            .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x11, 0x90]) }),
        TrackInfo::audio(Codec::Pcma, 8000, 1),
    ];
    let mut writer = Writer::new(&tracks, Options { fragmenting, ..Options::default() }).unwrap();
    let mut out = writer.init_segment().to_vec();
    let nal = |key: bool, fill: u8, n: usize| {
        let mut unit = ((n + 1) as u32).to_be_bytes().to_vec();
        unit.push(if key { 0x65 } else { 0x41 });
        unit.extend(std::iter::repeat_n(fill, n));
        Bytes::from(unit)
    };
    for i in 0..60i64 {
        let dts = 900_000 + i * 3600;
        let key = i % 15 == 0;
        let frame = Frame::new(0, dts + 7200 * (i % 2), key, nal(key, i as u8, 40 + i as usize));
        out.extend(writer.push_decoded(0, &frame, dts).unwrap().iter().flat_map(|f| f.bytes.to_vec()));
        let audio = 900_000 * 48_000 / 90_000 + i * 1024;
        let frame = Frame::new(1, audio, true, Bytes::from(vec![i as u8; 30]));
        out.extend(writer.push_decoded(1, &frame, audio).unwrap().iter().flat_map(|f| f.bytes.to_vec()));
        let pcm = 8000 * 10 + i * 160;
        let frame = Frame::new(2, pcm, true, Bytes::from(vec![0xd5; 160]));
        out.extend(writer.push_decoded(2, &frame, pcm).unwrap().iter().flat_map(|f| f.bytes.to_vec()));
    }
    out.extend(writer.flush().unwrap().iter().flat_map(|f| f.bytes.to_vec()));
    (out, tracks)
}

#[test]
fn the_writers_init_reads_back_to_the_tracks_it_was_given() {
    let (file, tracks) = writer_file(Fragmenting::EveryFrame);
    let init = Init::parse(&file).unwrap();
    assert_eq!(init.tracks.len(), 3);
    assert_eq!(init.mtxi, None, "the writer writes none");
    let video = init.tracks[0].track_info().unwrap();
    assert_eq!((video.codec, video.params.clone()), (Codec::H264, tracks[0].params.clone()));
    let aac = init.tracks[1].track_info().unwrap();
    assert_eq!(
        (aac.codec, aac.channels, aac.clock_rate, aac.params),
        (Codec::Aac, 2, 48_000, tracks[1].params.clone())
    );
    let flac = init.tracks[2].track_info().unwrap();
    assert_eq!((flac.codec, flac.channels, flac.clock_rate), (Codec::Flac, 1, 8000));
    let CodecParams::Flac { streaminfo } = flac.params else { panic!("{:?}", flac.params) };
    assert_eq!(streaminfo.get(10..13), Some(&[0x01, 0xf4, 0x00][..]), "8000 Hz, mono, in STREAMINFO");
    assert_eq!(init.tracks[2].trex.flags & 0x0001_0000, 0, "audio is all sync");
}

#[test]
fn h265_and_opus_round_trip_through_the_init() {
    let tracks = [
        TrackInfo::video(Codec::H265).with_params(CodecParams::H265 {
            vps: hex(H265_VPS),
            sps: hex(H265_SPS),
            pps: hex(H265_PPS),
        }),
        TrackInfo::audio(Codec::Opus, 48_000, 2),
    ];
    for hevc in [crate::HevcEntry::Hvc1, crate::HevcEntry::Hev1] {
        let writer = Writer::new(&tracks, Options { hevc, ..Options::default() }).unwrap();
        let init = Init::parse(writer.init_segment()).unwrap();
        let video = init.tracks[0].track_info().unwrap();
        // hev1 carries its sets in band: the reader says the sets are not in the box.
        match hevc {
            crate::HevcEntry::Hvc1 => assert_eq!(video.params, tracks[0].params),
            crate::HevcEntry::Hev1 => assert!(matches!(video.params, CodecParams::H265 { .. } | CodecParams::None)),
        }
        let opus = init.tracks[1].track_info().unwrap();
        assert_eq!((opus.codec, opus.channels, opus.clock_rate), (Codec::Opus, 2, 48_000));
    }
}

#[test]
fn the_scanner_agrees_with_the_oracle_on_the_writers_output() {
    for fragmenting in [
        Fragmenting::EveryFrame,
        Fragmenting::GroupOfPictures,
        Fragmenting::Duration(std::time::Duration::from_millis(250)),
    ] {
        let (file, _) = writer_file(fragmenting);
        let (_, samples, end, valid) = scan(&file);
        assert_eq!(samples, oracle(&file), "{fragmenting:?}");
        assert_eq!((end, valid), (ScanEnd::Clean, file.len() as u64));
        let video: Vec<_> = samples.iter().filter(|s| s.track == 1).collect();
        assert_eq!(video.len(), 60);
        assert_eq!(video.iter().filter(|s| s.sync).count(), 4, "a keyframe every 15");
        assert!(video.iter().any(|s| s.cts_offset != 0), "composition offsets");
    }
}

#[test]
fn a_file_cut_anywhere_ends_at_its_last_complete_part() {
    for source in [writer_file(Fragmenting::GroupOfPictures).0, fixture(H264_AAC[0]), fixture(MJPEG_G711[1])] {
        let whole = Init::parse(&source).unwrap();
        let mut ends = vec![whole.header_len];
        let tops = crate::reader::atoms(&source, 0).unwrap();
        ends.extend(tops.iter().filter(|a| &a.kind == b"mdat").map(|a| (a.offset + a.whole.len()) as u64));
        let total = scan(&source).1;
        let step = (source.len() / 200).max(1);
        for cut in (whole.header_len as usize..=source.len()).step_by(step).chain([source.len() - 1]) {
            let file = source.get(..cut).unwrap();
            let (_, samples, end, valid) = scan(file);
            let want = ends.iter().copied().filter(|e| *e <= cut as u64).max().unwrap();
            assert_eq!(valid, want, "cut at {cut}");
            assert!(valid <= cut as u64);
            assert_eq!(end, if cut as u64 == want { ScanEnd::Clean } else { ScanEnd::Torn }, "cut at {cut}");
            let expected: Vec<_> = total.iter().filter(|s| s.offset + u64::from(s.size) <= want).copied().collect();
            assert_eq!(samples, expected, "cut at {cut}");
            assert!(samples.iter().all(|s| s.offset + u64::from(s.size) <= cut as u64));
        }
    }
}

#[test]
fn the_duration_comes_from_the_parts_when_mvhd_says_zero() {
    let (file, _) = writer_file(Fragmenting::GroupOfPictures);
    let init = Init::parse(&file).unwrap();
    assert_eq!(init.duration, 0, "the writer leaves mvhd at 0");
    let summary = summarize(&file, &init).unwrap();
    // 60 frames of 3600 ticks at 90 kHz: 2.4 s.
    assert_eq!(summary.duration_ns, 2_400_000_000, "{:?}", summary.spans);
    assert_eq!((summary.parts > 1, summary.samples), (true, 180));
    assert_eq!(summary.duration_ns_with(&init), summary.duration_ns);
    // The MediaMTX fixture has its own.
    let file = fixture(H264_AAC[0]);
    let init = Init::parse(&file).unwrap();
    let summary = summarize(&file, &init).unwrap();
    assert!(init.duration > 0);
    let from_mvhd = summary.duration_ns_with(&init);
    assert!(from_mvhd.abs_diff(summary.duration_ns) < 400_000_000, "{from_mvhd} against {}", summary.duration_ns);
}

#[test]
fn mvhd_duration_is_patched_in_place_in_milliseconds() {
    let (mut file, _) = writer_file(Fragmenting::GroupOfPictures);
    let before = file.len();
    assert!(patch_mvhd_duration(&mut file, 2_400));
    assert_eq!(file.len(), before);
    let init = Init::parse(&file).unwrap();
    assert_eq!((init.timescale, init.duration), (1000, 2400));
    assert_eq!(summarize(&file, &init).unwrap().duration_ns_with(&init), 2_400_000_000);
    // MediaMTX's file, in its own timescale; the fragments are untouched.
    let mut file = fixture(H264_AAC[0]);
    let original = file.clone();
    assert!(patch_mvhd_duration(&mut file, 3_210));
    let init = Init::parse(&file).unwrap();
    assert_eq!(init.duration * 1000 / u64::from(init.timescale), 3_210);
    let differing = file.iter().zip(&original).filter(|(a, b)| a != b).count();
    assert!((1..=4).contains(&differing), "{differing} bytes changed");
    assert!(!patch_mvhd_duration(&mut [0u8; 40], 1));
    assert!(!patch_mvhd_duration(&mut [], 1));
}

#[test]
fn a_header_that_is_not_an_init_segment_is_refused() {
    let file = fixture(H264_AAC[0]);
    let moov_start = u32::from_be_bytes(file[..4].try_into().unwrap()) as usize;
    assert_eq!(Init::parse(&file[..moov_start]).unwrap_err(), ReadError::NotInit("no moov"));
    assert_eq!(Init::parse(&file[moov_start..]).unwrap_err(), ReadError::NotInit("no ftyp"));
    assert!(Init::parse(&[]).is_err());
    assert!(Init::parse(&file[..moov_start + 30]).is_err(), "a moov cut short");
    assert!(Init::read(&file[..moov_start + 30]).is_err());
    assert!(Init::read(&file[..]).is_ok());
}
