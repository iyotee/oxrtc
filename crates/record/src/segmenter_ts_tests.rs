#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams};
use oxrtc_mpegts::reader::{Pes, Read, read};

use super::tests::{Segment, aac, camera, h264, picture, segments};
use super::*;
use crate::section::Format;

fn settings(part_ms: u64, segment_ms: u64) -> RecordSettings {
    RecordSettings {
        format: Format::MpegTs,
        part: Duration::from_millis(part_ms),
        segment: Duration::from_millis(segment_ms),
        ..RecordSettings::default()
    }
}

fn segmenter(settings: &RecordSettings) -> Segmenter {
    Segmenter::new(settings, SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
}

fn file(segment: &Segment) -> Vec<u8> {
    segment.parts.iter().flat_map(|p| p.bytes.to_vec()).collect()
}

/// The PES of the streams of type `stream_type`.
fn of_type(stream: &Read, stream_type: u8) -> Vec<&Pes> {
    let pid = stream.streams.iter().find(|s| s.stream_type == stream_type).unwrap().pid;
    stream.pes.iter().filter(|p| p.pid == pid).collect()
}

const H264: u8 = 0x1B;
const ADTS: u8 = 0x0F;

fn five_seconds() -> (Vec<Segment>, usize, usize) {
    let mut s = segmenter(&settings(500, 2000));
    let mut out = Vec::new();
    s.tracks(&[h264(), aac()], &mut out);
    let (pictures, sounds) = camera(&mut s, 5, 30, &mut out);
    s.finish(EndReason::Stopped, &mut out);
    (segments(&out), pictures, sounds)
}

#[test]
fn each_file_starts_with_the_tables_and_a_keyframe_and_is_whole_packets() {
    let (made, ..) = five_seconds();
    assert_eq!(made.len(), 3);
    for (number, segment) in made.iter().enumerate() {
        assert_eq!(segment.start.number, number as u64);
        assert!(segment.start.init.is_empty());
        assert_eq!(segment.start.codecs, ["h264", "aac"]);
        assert!(segment.parts.iter().all(|p| p.bytes.len() % 188 == 0));
        assert_eq!(segment.parts.iter().map(|p| p.sequence).collect::<Vec<_>>()[0], 1);
        // Alone, the file is a stream a reader can start.
        let data = file(segment);
        assert_eq!(data[..3], [0x47, 0x40, 0x00], "the PAT first");
        assert_eq!((data[188], data[189] & 0x1F, data[190]), (0x47, 0x10, 0x00), "then the PMT");
        let first = of_type_alone(&data);
        assert!(first, "segment {number} starts on a random access point");
    }
    assert_eq!(made[0].end.unwrap().duration, Duration::from_secs(2), "until the next one's keyframe");
    assert_eq!(made[1].end.unwrap().duration, Duration::from_secs(2));
    assert_eq!(made[0].end.unwrap().reason, EndReason::Rotation);
    let last = made[2].end.unwrap().duration;
    assert!((Duration::from_millis(980)..=Duration::from_millis(1060)).contains(&last), "{last:?}");
}

/// Whether the first video PES of a file is marked as a random access point.
/// Its continuity counters do not start at 0 past the run's first segment, so
/// the file is read after the bytes before it were taken into account: only
/// the first video packet's adaptation field is looked at.
fn of_type_alone(data: &[u8]) -> bool {
    data.chunks(188)
        .find(|p| (u16::from(p[1] & 0x1F) << 8 | u16::from(p[2])) == 0x100 && p[1] & 0x40 != 0)
        .is_some_and(|p| p[3] & 0x20 != 0 && p[4] > 0 && p[5] & 0x40 != 0)
}

#[test]
fn the_files_put_end_to_end_are_one_stream_with_nothing_missing() {
    let (made, pictures, sounds) = five_seconds();
    let all: Vec<u8> = made.iter().flat_map(file).collect();
    // The reader refuses a continuity counter that jumps.
    let stream = read(&all).unwrap();
    let video = of_type(&stream, H264);
    assert_eq!(video.len(), pictures);
    let times: Vec<u64> = video.iter().map(|p| p.pts.unwrap()).collect();
    assert!(times.windows(2).all(|w| w[1] - w[0] == 3600), "the times go on across the files");
    assert_eq!(of_type(&stream, ADTS).len(), sounds);
}

#[test]
fn a_new_run_starts_its_times_and_tables_again() {
    let mut s = segmenter(&settings(500, 60_000));
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    s.frame(0, picture(90_000, true, 60), &mut out);
    s.finish(EndReason::Lost, &mut out);
    s.frame(0, picture(900_000, true, 60), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    let made = segments(&out);
    assert_eq!(made.len(), 2);
    assert_ne!(made[0].start.run, made[1].start.run);
    let first_pts = |s: &Segment| read(&file(s)).unwrap().pes[0].pts.unwrap();
    assert_eq!(first_pts(&made[0]), first_pts(&made[1]));
}

#[test]
fn a_part_closes_before_a_keyframe_at_part_ms_and_within_the_limit() {
    let mut s = segmenter(&settings(400, 60_000));
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    for i in 0..50 {
        s.frame(0, picture(i * 3600, i % 25 == 0, 60), &mut out);
    }
    s.finish(EndReason::Stopped, &mut out);
    let parts = &segments(&out)[0].parts;
    // 0, 400, 800, then the keyframe of 1000 before 400 ms have passed.
    let ends: Vec<u64> = parts.iter().map(|p| u64::try_from(p.end.as_millis()).unwrap()).collect();
    assert_eq!(ends, [400, 800, 1000, 1400, 1800, 2000]);
    assert_eq!(parts.iter().map(|p| p.independent).collect::<Vec<_>>(), [true, false, false, true, false, false]);

    let mut small = settings(10_000, 60_000);
    small.max_part_bytes = 4000;
    let mut s = segmenter(&small);
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    for i in 0..20 {
        s.frame(0, picture(i * 3600, i == 0, 1000), &mut out);
    }
    // Over the limit on its own: refused, and the picture waits for a keyframe.
    s.frame(0, picture(20 * 3600, false, 5000), &mut out);
    s.frame(0, picture(21 * 3600, false, 60), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    let parts = &segments(&out)[0].parts;
    assert!(parts.len() > 3);
    assert!(
        parts.iter().all(|p| p.bytes.len() <= 4000),
        "{:?}",
        parts.iter().map(|p| p.bytes.len()).collect::<Vec<_>>()
    );
    assert_eq!(s.refused, 1);
    let all: Vec<u8> = parts.iter().flat_map(|p| p.bytes.to_vec()).collect();
    assert_eq!(read(&all).unwrap().pes.len(), 20, "not the refused one, nor what depended on it");
}

#[test]
fn what_a_transport_stream_cannot_carry_is_left_out() {
    let mut s = segmenter(&settings(500, 60_000));
    let mut out = Vec::new();
    let pcma = TrackInfo::audio(Codec::Pcma, 8000, 1);
    assert_eq!(s.tracks(&[h264(), pcma.clone()], &mut out), Taken::Ready);
    assert_eq!(s.skipped_codecs(), ["pcma"]);
    let jpeg = TrackInfo::video(Codec::Jpeg);
    assert_eq!(s.tracks(&[jpeg.clone(), pcma.clone()], &mut out), Taken::Unsupported);
    assert_eq!(s.skipped_codecs(), ["jpeg", "pcma"]);
    s.frame(0, picture(0, true, 60), &mut out);
    assert!(out.is_empty());
    // AAC whose configuration has not come is waited for, as in MP4.
    let bare = TrackInfo::audio(Codec::Aac, 48_000, 2);
    assert_eq!(s.tracks(&[h264(), bare], &mut out), Taken::MissingConfig);
    let opus = TrackInfo::audio(Codec::Opus, 48_000, 2);
    assert_eq!(s.tracks(&[h264(), opus], &mut out), Taken::Ready);
    assert!(s.skipped_codecs().is_empty());
}

#[test]
fn a_recording_with_no_picture_is_cut_at_any_frame() {
    let mut s = segmenter(&settings(500, 1000));
    let mut out = Vec::new();
    s.tracks(
        &[TrackInfo::audio(Codec::Aac, 48_000, 2)
            .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x11, 0x90]) })],
        &mut out,
    );
    for i in 0..120 {
        s.frame(0, Arc::new(Frame::new(0, i * 1024, true, Bytes::from(vec![0x21; 40]))), &mut out);
    }
    s.finish(EndReason::Stopped, &mut out);
    let made = segments(&out);
    assert_eq!(made.len(), 3);
    assert!(made.iter().all(|m| file(m)[..3] == [0x47, 0x40, 0x00]));
    let all: Vec<u8> = made.iter().flat_map(file).collect();
    assert_eq!(read(&all).unwrap().pes.len(), 120);
}
