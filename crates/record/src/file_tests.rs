#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use oxrtc_mp4::read::Init;
use tempfile::TempDir;

use super::*;
use crate::segmenter::{Action, Segmenter};
use crate::sink::EndReason;

/// A segment as the segmenter makes it.
struct Made {
    start: SegmentStart,
    parts: Vec<Part>,
    end: SegmentEnd,
}

fn picture(pts: i64, key: bool) -> Arc<Frame> {
    let mut data = 61u32.to_be_bytes().to_vec();
    data.push(if key { 0x65 } else { 0x41 });
    data.resize(65, 7);
    Arc::new(Frame::new(0, pts, key, Bytes::from(data)))
}

/// `seconds` of a 25 a second camera with a keyframe each second, cut in
/// segments of 2 s and parts of 500 ms.
fn camera(seconds: i64) -> Vec<Made> {
    camera_of(segmented(RecordSettings::default()), seconds)
}

fn segmented(settings: RecordSettings) -> RecordSettings {
    RecordSettings { part: Duration::from_millis(500), segment: Duration::from_secs(2), ..settings }
}

fn camera_of(settings: RecordSettings, seconds: i64) -> Vec<Made> {
    let mut segmenter = Segmenter::new(&settings, UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    let mut actions = Vec::new();
    let track = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) });
    segmenter.tracks(&[track], &mut actions);
    for i in 0..seconds * 25 {
        segmenter.frame(0, picture(i * 3600, i % 25 == 0), &mut actions);
    }
    segmenter.finish(EndReason::Stopped, &mut actions);
    let mut out: Vec<Made> = Vec::new();
    for action in actions {
        match action {
            Action::Open(start) => out.push(Made { start: *start, parts: Vec::new(), end: SegmentEnd::EMPTY }),
            Action::Part(part) => out.last_mut().unwrap().parts.push(part),
            Action::Close(end) => out.last_mut().unwrap().end = end,
        }
    }
    out
}

impl SegmentEnd {
    const EMPTY: Self = Self { duration: Duration::ZERO, parts: 0, bytes: 0, reason: EndReason::Stopped };
}

fn template_in(dir: &TempDir) -> String {
    format!("{}/%path/%Y-%m-%d_%H-%M-%S-%f_%z", dir.path().display().to_string().replace('\\', "/"))
}

fn sinks(dir: &TempDir, template: Option<&str>) -> (Box<dyn SegmentSink>, Events, RecordSettings) {
    let settings =
        RecordSettings { path: template.map_or_else(|| template_in(dir), str::to_owned), ..RecordSettings::default() };
    let events = Events::default();
    let factory = FileSinks::new(events.clone(), TimeZone::UTC);
    (factory.sink("cam_1", &settings), events, settings)
}

async fn record(sink: &mut dyn SegmentSink, made: &Made) {
    sink.open(&made.start).await.unwrap();
    for part in &made.parts {
        sink.write(part.clone()).await.unwrap();
    }
    sink.close(made.end).await.unwrap();
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(next).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() { stack.push(path) } else { out.push(path) }
        }
    }
    out.sort();
    out
}

#[tokio::test]
async fn a_segment_is_a_file_named_by_its_first_sample_and_playable_to_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, events, settings) = sinks(&dir, None);
    let mut seen = events.subscribe();
    let segments = camera(7);
    assert!(segments.len() >= 3, "{}", segments.len());
    for made in &segments {
        record(sink.as_mut(), made).await;
    }
    let files = files_under(dir.path());
    assert_eq!(files.len(), segments.len());
    let template = PathTemplate::parse(&settings.path, Container::Fmp4).unwrap();
    for (path, made) in files.iter().zip(&segments) {
        // The name says when the first sample was.
        let name = template.decode(path, &TimeZone::UTC).unwrap();
        assert_eq!(name.stream, "cam_1");
        assert_eq!(name.start, made.start.wall, "{}", path.display());
        let bytes = fs::read(path).unwrap();
        let init = Init::parse(&bytes).unwrap();
        // The header says what the segment is the next of.
        let mtxi = init.mtxi.expect("mtxi");
        assert_eq!(mtxi.stream_id, made.start.run);
        assert_eq!(mtxi.segment_number, made.start.number);
        assert_eq!(u128::try_from(mtxi.dts_ns).unwrap(), made.start.start.as_nanos());
        // The duration is the one the segment lasted, in milliseconds.
        assert_eq!(u128::from(init.duration), made.end.duration.as_millis());
        // And what follows the header is the parts, byte for byte.
        let body: Vec<u8> = made.parts.iter().flat_map(|p| p.bytes.to_vec()).collect();
        assert_eq!(bytes.get(usize::try_from(init.header_len).unwrap()..), Some(body.as_slice()));
    }
    // One event for each file made and one for each completed.
    let mut created = 0;
    let mut complete = 0;
    while let Ok(event) = seen.try_recv() {
        match event {
            RecordEvent::SegmentCreated { stream, path } => {
                assert_eq!(stream, "cam_1");
                assert!(files.contains(&path));
                created += 1;
            }
            RecordEvent::SegmentComplete { path, duration, bytes, .. } => {
                assert_eq!(bytes, fs::metadata(&path).unwrap().len());
                assert!(duration >= Duration::from_secs(1));
                complete += 1;
            }
        }
    }
    assert_eq!((created, complete), (segments.len(), segments.len()));
}

#[tokio::test]
async fn an_open_segment_says_a_duration_of_0_and_the_header_is_patched_at_close() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, _, _) = sinks(&dir, None);
    let made = &camera(3)[0];
    sink.open(&made.start).await.unwrap();
    assert!(files_under(dir.path()).is_empty(), "nothing is made before the first part");
    sink.write(made.parts[0].clone()).await.unwrap();
    let path = files_under(dir.path()).remove(0);
    assert_eq!(Init::parse(&fs::read(&path).unwrap()).unwrap().duration, 0);
    for part in &made.parts[1..] {
        sink.write(part.clone()).await.unwrap();
    }
    sink.close(made.end).await.unwrap();
    assert!(Init::parse(&fs::read(&path).unwrap()).unwrap().duration > 0);
}

#[tokio::test]
async fn a_segment_that_held_nothing_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, events, _) = sinks(&dir, None);
    let mut seen = events.subscribe();
    let made = &camera(3)[0];
    sink.open(&made.start).await.unwrap();
    sink.close(made.end).await.unwrap();
    assert!(files_under(dir.path()).is_empty());
    assert!(seen.try_recv().is_err(), "nothing was made, nothing is announced");
}

#[tokio::test]
async fn a_name_that_is_taken_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, _, _) = sinks(&dir, None);
    let made = &camera(3)[0];
    // Two recorders of one stream (a restart, a clock set back) in the same
    // microsecond.
    record(sink.as_mut(), made).await;
    let first = files_under(dir.path());
    let before = fs::read(&first[0]).unwrap();
    record(sink.as_mut(), made).await;
    let both = files_under(dir.path());
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(fs::read(&first[0]).unwrap(), before, "the first is as it was");
    // The second is named a microsecond later.
    let template = PathTemplate::parse(&template_in(&dir), Container::Fmp4).unwrap();
    let starts: Vec<_> = both.iter().map(|p| template.decode(p, &TimeZone::UTC).unwrap().start).collect();
    assert_eq!(starts[1].duration_since(starts[0]).unwrap(), Duration::from_micros(1));
}

#[tokio::test]
async fn a_template_with_no_microseconds_moves_by_a_second() {
    let dir = tempfile::tempdir().unwrap();
    let text = format!("{}/%path/%Y-%m-%d_%H-%M-%S_%z", dir.path().display().to_string().replace('\\', "/"));
    let (mut sink, _, _) = sinks(&dir, Some(&text));
    let made = &camera(3)[0];
    record(sink.as_mut(), made).await;
    record(sink.as_mut(), made).await;
    assert_eq!(files_under(dir.path()).len(), 2);
}

#[tokio::test]
async fn a_disk_that_fails_is_reported_and_the_next_segment_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, _, _) = sinks(&dir, None);
    let segments = camera(7);
    // The stream's directory cannot be made: a file stands where it goes.
    fs::write(dir.path().join("cam_1"), b"in the way").unwrap();
    sink.open(&segments[0].start).await.unwrap();
    let error = sink.write(segments[0].parts[0].clone()).await.unwrap_err();
    assert!(!error.0.is_empty());
    sink.abandon().await;
    // The operator cleared it: the next segment is written.
    fs::remove_file(dir.path().join("cam_1")).unwrap();
    record(sink.as_mut(), &segments[1]).await;
    assert_eq!(files_under(dir.path()).len(), 1);
}

#[tokio::test]
async fn an_abandoned_segment_keeps_what_it_wrote_with_the_duration_of_its_parts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, _, _) = sinks(&dir, None);
    let made = &camera(3)[0];
    sink.open(&made.start).await.unwrap();
    sink.write(made.parts[0].clone()).await.unwrap();
    sink.write(made.parts[1].clone()).await.unwrap();
    sink.abandon().await;
    let file = fs::read(files_under(dir.path()).remove(0)).unwrap();
    let init = Init::parse(&file).unwrap();
    assert_eq!(u128::from(init.duration), made.parts[1].end.as_millis());
}

#[cfg(unix)]
#[tokio::test]
async fn a_stream_directory_that_is_a_link_out_of_the_root_takes_nothing() {
    let (root, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::os::unix::fs::symlink(elsewhere.path(), root.path().join("cam_1")).unwrap();
    let (mut sink, _, _) = sinks(&root, None);
    let made = &camera(3)[0];
    sink.open(&made.start).await.unwrap();
    let error = sink.write(made.parts[0].clone()).await.unwrap_err();
    assert!(error.0.contains("leads out"), "{error}");
    assert!(files_under(elsewhere.path()).is_empty());
}

#[tokio::test]
async fn a_bad_template_fails_at_open_naming_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let made = &camera(3)[0];
    let (mut sink, _, _) = sinks(&dir, Some("./no-stream-name/%Y"));
    assert!(sink.open(&made.start).await.unwrap_err().0.contains("record.path"));
}

#[tokio::test]
async fn an_mpegts_segment_is_a_ts_file_of_its_parts_alone() {
    let dir = tempfile::tempdir().unwrap();
    let settings =
        RecordSettings { format: Format::MpegTs, path: template_in(&dir), ..segmented(RecordSettings::default()) };
    let events = Events::default();
    let mut seen = events.subscribe();
    let mut sink = FileSinks::new(events, TimeZone::UTC).sink("cam_1", &settings);
    let segments = camera_of(settings.clone(), 5);
    assert_eq!(segments.len(), 3);
    for made in &segments {
        record(&mut *sink, made).await;
    }
    let files = files_under(dir.path());
    assert_eq!(files.len(), 3, "{files:?}");
    for (file, made) in files.iter().zip(&segments) {
        assert_eq!(file.extension().and_then(|e| e.to_str()), Some("ts"), "{file:?}");
        let written = fs::read(file).unwrap();
        let parts: Vec<u8> = made.parts.iter().flat_map(|p| p.bytes.to_vec()).collect();
        assert_eq!(written, parts, "no header, no patch");
        // The sync byte and the program association table's PID.
        assert_eq!(written[..3], [0x47, 0x40, 0x00]);
        assert!(matches!(seen.try_recv().unwrap(), RecordEvent::SegmentCreated { .. }));
        let RecordEvent::SegmentComplete { bytes, duration, .. } = seen.try_recv().unwrap() else {
            panic!("not complete")
        };
        assert_eq!(bytes, written.len() as u64);
        assert_eq!(duration, made.end.duration);
    }
}

#[tokio::test]
async fn the_modification_time_stays_at_the_last_part() {
    let dir = tempfile::tempdir().unwrap();
    let (mut sink, _, _) = sinks(&dir, None);
    let made = &camera(3)[0];
    sink.open(&made.start).await.unwrap();
    for part in &made.parts {
        sink.write(part.clone()).await.unwrap();
    }
    let path = files_under(dir.path()).remove(0);
    let at_last_part = fs::metadata(&path).unwrap().modified().unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    sink.close(made.end).await.unwrap();
    let after = fs::metadata(&path).unwrap().modified().unwrap();
    let moved = after.duration_since(at_last_part).unwrap_or_else(|e| e.duration());
    assert!(moved < Duration::from_millis(500), "the header patch moved the time by {moved:?}");
}

#[test]
fn the_pool_is_as_wide_as_the_machine_up_to_four() {
    assert!((1..=4).contains(&io_threads()));
    let pool = FileSinks::with_io_threads(Events::default(), TimeZone::UTC, 0);
    assert_eq!(pool.pool.available_permits(), 1);
}

#[tokio::test]
async fn every_fsync_policy_writes_the_same_file() {
    let mut seen = Vec::new();
    let segments = camera(3);
    for fsync in [Fsync::None, Fsync::Part, Fsync::Segment] {
        let dir = tempfile::tempdir().unwrap();
        let settings = RecordSettings { path: template_in(&dir), fsync, ..RecordSettings::default() };
        let mut sink = FileSinks::new(Events::default(), TimeZone::UTC).sink("cam_1", &settings);
        record(sink.as_mut(), &segments[0]).await;
        seen.push(fs::read(files_under(dir.path()).remove(0)).unwrap());
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[1], seen[2]);
}
