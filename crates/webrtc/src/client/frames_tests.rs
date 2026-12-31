#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::client::test_support::{capture, capture_with};
use oxrtc_core::Limits;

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
async fn the_senders_reports_bring_sound_and_picture_together_when_the_network_delayed_one() {
    use crate::client::timing::Report;
    let cap = capture("lip").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let start = Instant::now();
    let ntp = std::time::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    // The sender captured both lines at the same instant (RTP 5 000 000 of
    // the sound's clock and 9 000 000 of the picture's are `ntp`); the network
    // brought the picture 100 ms after the sound.
    let (audio_base, video_base) = (5_000_000u64, 9_000_000u64);
    let sent = |base: u64| Some(Report { ntp, rtp: u32::try_from(base).unwrap() });
    let (a, v) = ([1u8], video(true));
    let mut audio_date = 0;
    let mut video_date = 0;
    for step in 0..400u64 {
        let at = start + Duration::from_millis(step * 20);
        let mut unit = unit("a", at, audio_base + step * 960, false, &a);
        unit.sender = sent(audio_base);
        publisher.push(&unit, at);
        audio_date =
            publisher.lines.iter_mut().find(|l| l.mid == Mid::from("a")).unwrap().timing.date(audio_base + step * 960);
        if step % 2 == 0 {
            let late = at + Duration::from_millis(100);
            let mut unit = unit_for_video(late, video_base + step / 2 * 3600, &v);
            unit.sender = sent(video_base);
            publisher.push(&unit, late);
            video_date = publisher
                .lines
                .iter_mut()
                .find(|l| l.mid == Mid::from("v"))
                .unwrap()
                .timing
                .date(video_base + step / 2 * 3600);
        }
    }
    let (audio_ms, video_ms) = (audio_date * 1000 / 48_000, video_date * 1000 / 90_000);
    // Both lines were captured together: the same capture time is the same date.
    let audio_capture = 399 * 20;
    let video_capture = 398 / 2 * 40;
    let gap = (audio_ms - audio_capture) - (video_ms - video_capture);
    assert!(gap.abs() < 40, "sound and picture are {gap} ms apart (100 ms without the reports)");
    assert!(publisher.stats().aligned >= 2, "{:?}", publisher.stats());
}

fn unit_for_video(at: Instant, time: u64, data: &[u8]) -> Incoming<'_> {
    unit("v", at, time, true, data)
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

/// A camera with a long group of pictures: its picture arrives at once, its
/// first keyframe seconds later. A list of the sound alone, announced
/// meanwhile, would be the whole stream for every reader that subscribes then:
/// a reader never takes a track kind its first list did not have.
#[tokio::test]
async fn a_picture_that_is_arriving_is_waited_for_and_its_keyframe_is_kept() {
    let cap = capture("late").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let start = Instant::now();
    publisher.push(&unit("v", start, 0, false, &video(false)), start);
    // 5.8 s of sound, more units than may wait.
    for n in 0..290u64 {
        let at = start + Duration::from_millis(20 * n);
        publisher.push(&unit("a", at, n * 960, false, &[1]), at);
        publisher.tick(at);
    }
    assert!(cap.sink.tracks().is_none(), "announced without the picture that is arriving");
    let at = start + Duration::from_millis(5800);
    publisher.push(&unit("v", at, 522_000, true, &video(true)), at);
    assert_eq!(cap.sink.tracks().unwrap().len(), 2);
    assert_eq!(publisher.stats().keyframes, 1, "the keyframe that was waited for is published");
}

#[tokio::test]
async fn a_picture_that_never_starts_costs_the_picture_wait_and_no_more() {
    let cap = capture("never").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(2);
    let start = Instant::now();
    publisher.push(&unit("v", start, 0, false, &video(false)), start);
    publisher.push(&unit("a", start, 0, false, &[1]), start);
    assert_eq!(publisher.deadline(), Some(start + PICTURE_WAIT));
    publisher.tick(start + PICTURE_WAIT);
    let tracks = cap.sink.tracks().unwrap();
    assert_eq!((tracks.len(), tracks[0].codec), (1, Codec::Opus));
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

/// An IDR access unit whose sets are `sps_byte`'s (a camera of another size).
fn video_with_sets(sps_byte: u8) -> Vec<u8> {
    let sps = [&START[..], &[0x67], &[sps_byte; 9]].concat();
    [sps, nal(0x68, 3), nal(0x65, 40)].concat()
}

#[tokio::test]
async fn a_keyframe_with_other_sets_announces_the_list_again_and_the_same_sets_do_not() {
    let cap = capture("h").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(1);
    let now = Instant::now();
    publisher.push(&unit("v", now, 0, true, &video_with_sets(0x11)), now);
    let first = cap.sink.tracks().unwrap();
    publisher.push(&unit("v", now, 3600, true, &video_with_sets(0x11)), now);
    assert_eq!(publisher.stats().reannounced, 0, "the same sets, the same list");
    publisher.push(&unit("v", now, 7200, true, &video_with_sets(0x22)), now);
    assert_eq!(publisher.stats().reannounced, 1);
    let second = cap.sink.tracks().unwrap();
    assert_ne!(first[0].params, second[0].params, "the readers' list carries the new sets");
    assert_eq!(publisher.stats().frames, 3, "the keyframe that changed the sets is published, after the list");
    assert_eq!(publisher.stats().keyframes, 3);
}

#[tokio::test]
async fn a_picture_over_the_frame_bound_is_dropped_counted_and_asks_for_a_keyframe() {
    let limits = Limits { max_frame_bytes: 4096, ..Limits::default() };
    let cap = capture_with("i", limits).await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(1);
    let now = Instant::now();
    publisher.push(&unit("v", now, 0, true, &video(true)), now);
    let big = nal(0x41, 5000);
    assert!(publisher.push(&unit("v", now, 3600, false, &big), now).keyframe_wanted);
    assert_eq!(publisher.stats().oversize, 1);
    let small = nal(0x41, 40);
    assert!(publisher.push(&unit("v", now, 7200, false, &small), now).keyframe_wanted, "waits for a keyframe");
    assert_eq!(publisher.stats().frames, 1);
    let huge_sound = vec![1u8; 5000];
    assert!(!publisher.push(&unit("a", now, 0, false, &huge_sound), now).keyframe_wanted, "sound has none to ask");
    assert_eq!(publisher.stats().oversize, 2);
    assert!(!publisher.push(&unit("v", now, 10_800, true, &video(true)), now).keyframe_wanted);
    assert_eq!(publisher.stats().frames, 2);
}

#[tokio::test]
async fn an_empty_unit_is_dropped_and_neither_breaks_the_picture_nor_asks_for_a_keyframe() {
    let cap = capture("j").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(1);
    let now = Instant::now();
    publisher.push(&unit("v", now, 0, true, &video(true)), now);
    let pushed = publisher.push(&unit("v", now, 3600, false, &[]), now);
    assert!(!pushed.keyframe_wanted);
    assert_eq!((publisher.stats().empty, publisher.stats().dropped), (1, 0));
    publisher.push(&unit("v", now, 7200, false, &video(false)), now);
    assert_eq!(publisher.stats().frames, 2, "the picture goes on");
}

#[tokio::test]
async fn a_picture_dropped_before_the_publisher_makes_the_next_wait_for_a_keyframe() {
    let cap = capture("lost").await;
    let mut publisher = Publisher::new(cap.sink.clone(), GATHER);
    publisher.expect(1);
    let now = Instant::now();
    publisher.push(&unit("v", now, 0, true, &video(true)), now);
    let p = video(false);
    publisher.push(&unit("v", now, 3600, false, &p), now);
    assert_eq!(publisher.stats().frames, 2);
    // The unit at 7200 was dropped for the rate and never pushed: its sequence numbers leave no gap.
    publisher.lost(Mid::from("v"));
    assert!(publisher.video_waiting(Mid::from("v")), "the request for a picture must outlive the next unit");
    assert!(publisher.push(&unit("v", now, 10_800, false, &p), now).keyframe_wanted);
    assert_eq!(publisher.stats().frames, 2, "a picture without its reference is not published");
    publisher.push(&unit("v", now, 14_400, true, &video(true)), now);
    assert_eq!(publisher.stats().frames, 3);
}
