#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::client::test_support::capture;

const START: [u8; 4] = [0, 0, 0, 1];
const GATHER: Duration = Duration::from_secs(2);

fn nal(header: u8, len: usize) -> Vec<u8> {
    [&START[..], &[header], &vec![0x11; len]].concat()
}

/// An IDR access unit with its sets, or a P picture.
fn video(key: bool) -> Vec<u8> {
    if key { [nal(0x67, 9), nal(0x68, 3), nal(0x65, 40)].concat() } else { nal(0x41, 40) }
}

fn unit<'a>(mid: &str, at: Instant, time: u64, key: bool, data: &'a [u8]) -> Incoming<'a> {
    let is_video = mid == "v";
    Incoming {
        mid: Mid::from(mid),
        codec: if is_video { RtcCodec::H264 } else { RtcCodec::Opus },
        clock_rate: if is_video { 90_000 } else { 48_000 },
        channels: if is_video { 1 } else { 2 },
        time,
        at,
        contiguous: true,
        keyframe: key,
        sender: None,
        data,
    }
}

#[tokio::test]
async fn video_starts_at_the_keyframe_and_the_tracks_come_with_its_sets() {
    let cap = capture("a").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(1);
    let now = Instant::now();
    let p = video(false);
    assert!(publisher.push(&unit("v", now, 0, false, &p), now).keyframe_wanted, "a picture before a keyframe");
    assert!(cap.sink.tracks().is_none(), "nothing is announced before a keyframe");
    let k = video(true);
    publisher.push(&unit("v", now, 3600, true, &k), now);
    let tracks = cap.sink.tracks().unwrap();
    assert_eq!(tracks.len(), 1);
    assert!(matches!(tracks[0].params, CodecParams::H264 { .. }));
    assert_eq!(publisher.stats().frames, 1, "the keyframe that announced the track is the first frame");
    assert_eq!(publisher.stats().dropped, 1);
    publisher.push(&unit("v", now, 7200, false, &p), now);
    assert_eq!(publisher.stats().frames, 2);
}

#[tokio::test]
async fn a_break_in_the_sequence_waits_for_the_next_keyframe_and_asks_for_it() {
    let cap = capture("b").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(1);
    let now = Instant::now();
    publisher.push(&unit("v", now, 0, true, &video(true)), now);
    let p = video(false);
    let mut broken = unit("v", now, 3600, false, &p);
    broken.contiguous = false;
    assert!(publisher.push(&broken, now).keyframe_wanted);
    assert!(publisher.push(&unit("v", now, 7200, false, &p), now).keyframe_wanted, "still waiting");
    assert_eq!(publisher.stats().frames, 1);
    assert!(!publisher.push(&unit("v", now, 10_800, true, &video(true)), now).keyframe_wanted);
    assert_eq!(publisher.stats().frames, 2);
}

#[tokio::test]
async fn the_list_waits_for_the_other_line_and_what_came_first_is_sent_after_it() {
    let cap = capture("c").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let now = Instant::now();
    for n in 0..3 {
        publisher.push(&unit("a", now, n * 960, false, &[1, 2, 3]), now);
    }
    assert!(cap.sink.tracks().is_none(), "sound alone is not announced while the picture is expected");
    assert_eq!(publisher.stats().frames, 0);
    publisher.push(&unit("v", now, 0, true, &video(true)), now);
    let tracks = cap.sink.tracks().unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(publisher.stats().frames, 4, "three sounds and the picture");
}

#[tokio::test]
async fn a_line_that_never_comes_costs_the_gather_time_and_one_that_comes_late_is_added() {
    let cap = capture("d").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let start = Instant::now();
    publisher.push(&unit("a", start, 0, false, &[1]), start);
    assert_eq!(publisher.deadline(), Some(start + GATHER));
    publisher.tick(start + GATHER - Duration::from_millis(1));
    assert!(cap.sink.tracks().is_none());
    publisher.tick(start + GATHER);
    let first = cap.sink.tracks().unwrap();
    assert_eq!((first.len(), first[0].codec), (1, Codec::Opus));
    let late = start + Duration::from_secs(3);
    publisher.push(&unit("v", late, 0, true, &video(true)), late);
    let both = cap.sink.tracks().unwrap();
    assert_eq!(both.len(), 2);
    assert_eq!(both[0].codec, Codec::Opus, "a track already announced keeps its place");
    assert_eq!(both[1].codec, Codec::H264);
}

#[tokio::test]
async fn sound_and_picture_keep_the_gap_between_their_first_packets() {
    let cap = capture("e").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let start = Instant::now();
    publisher.push(&unit("a", start, 5_000_000, false, &[1]), start);
    let later = start + Duration::from_millis(40);
    publisher.push(&unit("v", later, 9_000_000, true, &video(true)), later);
    assert_eq!(publisher.lines[0].timing.first_date(), 0);
    assert_eq!(publisher.lines[1].timing.first_date(), 3600, "40 ms at 90 kHz");
    assert_eq!(publisher.lines[1].timing.date(9_003_600), 7200);
}

#[tokio::test]
async fn what_waits_for_the_list_is_bounded_in_frames() {
    let cap = capture("f").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let now = Instant::now();
    for n in 0..(MAX_WAITING_FRAMES as u64 + 50) {
        publisher.push(&unit("a", now, n * 960, false, &[1, 2, 3]), now);
    }
    assert_eq!(publisher.waiting.len(), MAX_WAITING_FRAMES);
    assert_eq!(publisher.stats().dropped, 50);
}

#[tokio::test]
async fn a_codec_that_is_no_track_and_a_ninth_line_are_dropped() {
    let cap = capture("g").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    let now = Instant::now();
    let mut vp8 = unit("v", now, 0, true, &[1]);
    vp8.codec = RtcCodec::Vp8;
    publisher.push(&vp8, now);
    assert_eq!(publisher.stats().dropped, 1);
    for n in 0..=MAX_LINES {
        publisher.push(&unit(&format!("{n}"), now, 0, false, &[1]), now);
    }
    assert_eq!(publisher.lines.len(), MAX_LINES);
}
