#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use oxrtc_mp4::reader::{ReadSample, read_fragment, read_init};

use super::*;

pub(super) fn h264() -> TrackInfo {
    TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) })
}

pub(super) fn aac() -> TrackInfo {
    TrackInfo::audio(Codec::Aac, 48_000, 2).with_params(CodecParams::Aac { config: Bytes::from_static(&[0x11, 0x90]) })
}

pub(super) fn picture(pts: i64, key: bool, len: usize) -> Arc<Frame> {
    let mut data = u32::try_from(len + 1).unwrap().to_be_bytes().to_vec();
    data.push(if key { 0x65 } else { 0x41 });
    data.resize(len + 5, 7);
    Arc::new(Frame::new(0, pts, key, Bytes::from(data)))
}

pub(super) fn sound(pts: i64) -> Arc<Frame> {
    Arc::new(Frame::new(1, pts, true, Bytes::from(vec![0x21; 40])))
}

fn settings(part_ms: u64, segment_ms: u64) -> RecordSettings {
    RecordSettings {
        part: Duration::from_millis(part_ms),
        segment: Duration::from_millis(segment_ms),
        ..RecordSettings::default()
    }
}

fn segmenter(part_ms: u64, segment_ms: u64) -> Segmenter {
    Segmenter::new(&settings(part_ms, segment_ms), SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
}

/// A segment as a sink would have it.
#[derive(Debug)]
pub(super) struct Segment {
    pub(super) start: SegmentStart,
    pub(super) parts: Vec<Part>,
    pub(super) end: Option<SegmentEnd>,
}

impl Segment {
    /// The samples of track `id`, read back by the independent reader.
    fn samples(&self, id: u32) -> Vec<ReadSample> {
        let init = read_init(&self.start.init).unwrap();
        let runs = self.parts.iter().flat_map(|part| read_fragment(&part.bytes, &init.trex).unwrap().runs);
        runs.filter(|run| run.track_id == id).flat_map(|run| run.samples).collect()
    }

    fn reason(&self) -> Option<EndReason> {
        self.end.map(|end| end.reason)
    }
}

/// The actions as segments, checking their order: open, parts, close.
pub(super) fn segments(actions: &[Action]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for action in actions {
        match action {
            Action::Open(start) => {
                assert!(out.last().is_none_or(|s| s.end.is_some()), "one segment open at a time");
                out.push(Segment { start: (**start).clone(), parts: Vec::new(), end: None });
            }
            Action::Part(part) => {
                let segment = out.last_mut().unwrap();
                assert!(segment.end.is_none());
                segment.parts.push(part.clone());
            }
            Action::Close(end) => {
                let segment = out.last_mut().unwrap();
                assert!(segment.end.is_none());
                assert_eq!(end.parts as usize, segment.parts.len());
                assert_eq!(end.bytes, segment.parts.iter().map(|p| p.bytes.len() as u64).sum::<u64>());
                segment.end = Some(*end);
            }
        }
    }
    out
}

/// `seconds` of a camera: 25 pictures a second with a keyframe each second,
/// and AAC beside it, the sound arriving `lag_ms` behind the picture.
pub(super) fn camera(segmenter: &mut Segmenter, seconds: i64, lag_ms: i64, out: &mut Vec<Action>) -> (usize, usize) {
    let mut frames: Vec<(i64, usize, Arc<Frame>)> = Vec::new();
    for i in 0..seconds * 25 {
        frames.push((i * 40, 0, picture(i * 3600, i % 25 == 0, 60)));
    }
    let mut audio = 0;
    for i in 0.. {
        let ms = i * 1024 * 1000 / 48_000;
        if ms >= seconds * 1000 {
            break;
        }
        frames.push((ms + lag_ms, 1, sound(i * 1024)));
        audio += 1;
    }
    // In order of arrival.
    frames.sort_by_key(|f| (f.0, f.1));
    for (_, track, frame) in frames {
        segmenter.frame(track, frame, out);
    }
    (usize::try_from(seconds * 25).unwrap(), audio)
}

#[test]
fn a_segment_is_cut_at_the_first_keyframe_once_it_holds_its_length() {
    for lag_ms in [0, 300] {
        let mut s = segmenter(500, 2500);
        let mut out = Vec::new();
        assert_eq!(s.tracks(&[h264(), aac()], &mut out), Taken::Ready);
        let (pictures, sounds) = camera(&mut s, 10, lag_ms, &mut out);
        s.finish(EndReason::Stopped, &mut out);
        let segments = segments(&out);
        // Keyframes each second: the first at or past 2.5 s is at 3 s.
        let starts: Vec<u128> = segments.iter().map(|s| s.start.start.as_millis()).collect();
        assert_eq!(starts, [0, 3000, 6000, 9000], "lag {lag_ms}");
        assert_eq!(segments.iter().map(|s| s.start.number).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert!(segments.iter().all(|s| s.start.run == segments[0].start.run), "one run");
        for segment in &segments[..3] {
            assert_eq!(segment.reason(), Some(EndReason::Rotation));
            let duration = segment.end.unwrap().duration;
            assert!((2990..=3030).contains(&duration.as_millis()), "{duration:?}");
            assert_eq!(
                segment.start.wall,
                SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000) + segment.start.start
            );
        }
        assert_eq!(segments[3].reason(), Some(EndReason::Stopped));
        // Every segment starts at zero, on a keyframe.
        for segment in &segments {
            let video = segment.samples(1);
            assert_eq!(video[0].decode_time, 0);
            assert!(segment.parts[0].independent);
        }
        // Nothing is lost at a cut, whichever track is behind.
        let written = |id| segments.iter().map(|s| s.samples(id).len()).sum::<usize>();
        assert_eq!((written(1), written(2)), (pictures, sounds), "lag {lag_ms}");
        // And the sound of a segment is that of its own time.
        for segment in &segments {
            let first = segment.samples(2)[0].decode_time * 1000 / 48_000;
            assert!(first < 25, "lag {lag_ms}: the sound starts at {first} ms");
        }
    }
}

#[test]
fn a_part_is_closed_once_it_holds_part_ms() {
    let mut s = segmenter(200, 60_000);
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    for i in 0..50 {
        s.frame(0, picture(i * 3600, i % 25 == 0, 60), &mut out);
    }
    let segments = segments(&out);
    // 5 pictures of 40 ms a part; the tenth is still being filled.
    assert_eq!(segments[0].parts.len(), 9);
    assert!(segments[0].parts.windows(2).all(|w| w[1].end - w[0].end == Duration::from_millis(200)));
    assert!(s.pending());
    let mut flushed = Vec::new();
    s.flush_part(&mut flushed);
    assert!(matches!(&flushed[..], [Action::Part(part)] if part.end == Duration::from_secs(2)));
    assert!(!s.pending());
}

#[test]
fn a_part_is_closed_before_it_would_pass_max_part() {
    let mut limits = settings(10_000, 60_000);
    limits.max_part_bytes = 5000;
    let mut s = Segmenter::new(&limits, SystemTime::UNIX_EPOCH);
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    for i in 0..20 {
        s.frame(0, picture(i * 3600, i == 0, 2000), &mut out);
    }
    // A picture larger than the bound is a part of its own, not an error.
    s.frame(0, picture(20 * 3600, false, 9000), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    let segments = segments(&out);
    let parts = &segments[0].parts;
    assert_eq!(segments[0].samples(1).len(), 21);
    assert_eq!(parts.len(), 11, "two pictures of 2000 bytes a part, the large one alone");
    assert!(parts[..10].iter().all(|p| p.bytes.len() <= 5000 + 200), "moof aside");
}

#[test]
fn nothing_is_written_before_the_first_keyframe() {
    let mut s = segmenter(1000, 60_000);
    let mut out = Vec::new();
    s.tracks(&[h264(), aac()], &mut out);
    for i in 0..10 {
        s.frame(0, picture(i * 3600, false, 60), &mut out);
        s.frame(1, sound(i * 1920), &mut out);
    }
    assert!(out.is_empty(), "{out:?}");
    s.frame(0, picture(36_000, true, 60), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    let segments = segments(&out);
    assert_eq!(segments[0].start.start, Duration::from_millis(400));
    assert_eq!(segments[0].samples(1).len(), 1);
}

#[test]
fn a_new_track_list_ends_the_run() {
    let mut s = segmenter(1000, 60_000);
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    s.frame(0, picture(0, true, 60), &mut out);
    s.frame(0, picture(3600, false, 60), &mut out);
    // The same list again changes nothing.
    let before = out.len();
    assert_eq!(s.tracks(&[h264()], &mut out), Taken::Same);
    assert_eq!(out.len(), before);
    assert_eq!(s.tracks(&[h264(), aac()], &mut out), Taken::Ready);
    s.frame(0, picture(7200, true, 60), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    let segments = segments(&out);
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].reason(), Some(EndReason::Tracks));
    assert_eq!(segments[0].samples(1).len(), 2);
    assert_ne!(segments[0].start.run, segments[1].start.run);
    assert_eq!(segments[1].start.number, 0);
    assert_eq!(segments[1].start.tracks.len(), 2);
}

#[test]
fn lost_frames_and_a_failed_sink_end_the_run() {
    let mut s = segmenter(1000, 60_000);
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    s.frame(0, picture(0, true, 60), &mut out);
    s.finish(EndReason::Lost, &mut out);
    s.frame(0, picture(90_000, true, 60), &mut out);
    s.abandon();
    out.push(Action::Close(SegmentEnd { duration: Duration::ZERO, parts: 0, bytes: 0, reason: EndReason::Lost }));
    s.frame(0, picture(180_000, true, 60), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    let segments = segments(&out);
    assert_eq!(segments.len(), 3);
    assert!(segments.windows(2).all(|w| w[0].start.run != w[1].start.run));
    assert!(segments.iter().all(|s| s.start.number == 0));
}

#[test]
fn sound_alone_is_cut_at_any_frame() {
    let mut s = segmenter(500, 1000);
    let mut out = Vec::new();
    assert_eq!(s.tracks(&[aac()], &mut out), Taken::Ready);
    for i in 0..150 {
        s.frame(0, sound(i * 1024), &mut out);
    }
    s.finish(EndReason::Stopped, &mut out);
    let segments = segments(&out);
    assert_eq!(segments.len(), 4, "3.2 s in segments of 1 s");
    assert_eq!(segments.iter().map(|s| s.samples(1).len()).sum::<usize>(), 150);
}

#[test]
fn a_track_waits_for_its_configuration_and_what_cannot_be_written_is_named() {
    let mut s = segmenter(1000, 60_000);
    let mut out = Vec::new();
    assert_eq!(s.tracks(&[TrackInfo::video(Codec::H264)], &mut out), Taken::MissingConfig);
    s.frame(0, picture(0, true, 60), &mut out);
    assert!(out.is_empty());
    assert_eq!(s.tracks(&[h264()], &mut out), Taken::Ready);
    // Motion JPEG has no sample entry yet: the sound beside it is recorded.
    assert_eq!(s.tracks(&[TrackInfo::video(Codec::Jpeg)], &mut out), Taken::Unsupported);
    assert_eq!(s.skipped_codecs(), ["jpeg"]);
    let both = [TrackInfo::video(Codec::Jpeg), TrackInfo::audio(Codec::Pcma, 8000, 1)];
    assert_eq!(s.tracks(&both, &mut out), Taken::Ready);
    assert_eq!(s.skipped_codecs(), ["jpeg"]);
    s.frame(1, Arc::new(Frame::new(1, 0, true, Bytes::from(vec![0xd5; 160]))), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    assert_eq!(segments(&out)[0].start.codecs, ["flac"]);
}

#[test]
fn a_refused_picture_is_skipped_up_to_the_next_keyframe() {
    let mut s = segmenter(1000, 60_000);
    let mut out = Vec::new();
    s.tracks(&[h264()], &mut out);
    s.frame(0, picture(0, true, 60), &mut out);
    // A length that points past the end.
    s.frame(0, Arc::new(Frame::new(0, 3600, false, Bytes::from_static(&[0, 0, 0, 9, 1]))), &mut out);
    s.frame(0, picture(7200, false, 60), &mut out);
    s.frame(0, picture(10_800, true, 60), &mut out);
    s.finish(EndReason::Stopped, &mut out);
    assert_eq!(s.refused, 1);
    assert_eq!(segments(&out)[0].samples(1).len(), 2, "the two keyframes");
}

#[test]
fn b_frames_are_recorded_in_decode_order_with_their_composition_offsets() {
    let mut segmenter = segmenter(1_000, 60_000);
    let mut out = Vec::new();
    segmenter.tracks(&[h264()], &mut out);
    // I0 P3 B1 B2: decoded one frame apart, shown two frames later.
    for (n, shown) in [0, 3, 1, 2].iter().enumerate() {
        let n = i64::try_from(n).unwrap();
        let frame = (*picture((shown + 2) * 3_600, n == 0, 40)).clone().decoded_at(n * 3_600);
        segmenter.frame(0, Arc::new(frame), &mut out);
    }
    segmenter.finish(EndReason::Stopped, &mut out);
    let samples = segments(&out)[0].samples(1);
    let got: Vec<(u64, i64)> = samples.iter().map(|s| (s.decode_time, s.composition_offset)).collect();
    assert_eq!(got, vec![(0, 7_200), (3_600, 14_400), (7_200, 3_600), (10_800, 3_600)]);
}
