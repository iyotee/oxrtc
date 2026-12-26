use std::sync::Arc;
use std::time::{Duration, SystemTime};

use proptest::prelude::*;

use super::*;

fn request_since(width: u32, height: u32, since: SystemTime, config: impl FnOnce(&mut GapConfig)) -> GapRequest {
    let mut cfg = GapConfig::default();
    (cfg.width, cfg.height) = (width, height);
    config(&mut cfg);
    GapRequest {
        stream: "porch".to_owned(),
        cause: GapCause::Away,
        shape: vec![TrackInfo::video(Codec::H264)],
        since,
        config: Arc::new(cfg),
    }
}

fn request(width: u32, height: u32, config: impl FnOnce(&mut GapConfig)) -> GapRequest {
    request_since(width, height, SystemTime::now(), config)
}

fn poll(slate: &mut H264Slate, at: Duration) -> Vec<GapFrame> {
    let mut out = Vec::new();
    slate.poll(at, &mut out);
    out
}

/// Polls every picture of `seconds` seconds, one call per picture.
fn run(slate: &mut H264Slate, from: u64, seconds: u64) -> Vec<GapFrame> {
    let fps = u64::from(slate.fps());
    let mut out = Vec::new();
    for n in from * fps..(from + seconds) * fps {
        slate.poll(Duration::from_nanos(n * 1_000_000_000 / fps), &mut out);
    }
    out
}

#[test]
fn the_first_poll_is_the_idr_with_the_parameter_sets_in_band() {
    let mut slate = H264Slate::open(&request(640, 360, |_| {})).unwrap();
    let frames = poll(&mut slate, Duration::ZERO);
    assert_eq!(frames.len(), 1);
    let first = frames.first().unwrap();
    assert!(first.keyframe && first.pts == 0 && first.track == 0);
    let mut at = 0;
    let mut types = Vec::new();
    while at + 4 <= first.data.len() {
        let len = u32::from_be_bytes(first.data[at..at + 4].try_into().unwrap()) as usize;
        types.push(first.data[at + 4] & 0x1f);
        at += 4 + len;
    }
    assert_eq!(types, [7, 8, 5]);
    assert_eq!(at, first.data.len());
    let tracks = slate.tracks();
    let CodecParams::H264 { sps, pps } = &tracks[0].params else { panic!("no parameter sets") };
    assert_eq!((sps[0] & 0x1f, pps[0] & 0x1f), (7, 8));
}

#[test]
fn a_keyframe_opens_every_group_and_the_pts_stay_on_the_clock() {
    let mut slate = H264Slate::open(&request(320, 240, |c| c.fps = Some(25))).unwrap();
    let mut frames = Vec::new();
    for ms in (0..=4000).step_by(10) {
        slate.poll(Duration::from_millis(ms), &mut frames);
    }
    assert_eq!(frames.len(), 101);
    let keys: Vec<usize> = frames.iter().enumerate().filter(|(_, f)| f.keyframe).map(|(i, _)| i).collect();
    assert_eq!(keys, [0, 50, 100]);
    for (n, frame) in frames.iter().enumerate() {
        assert_eq!(frame.pts, n as i64 * 3600);
    }
}

#[test]
fn a_stalled_timer_catches_up_one_picture_not_a_burst() {
    let mut slate = H264Slate::open(&request(320, 240, |_| {})).unwrap();
    poll(&mut slate, Duration::ZERO);
    let frames = poll(&mut slate, Duration::from_secs(600));
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].pts, 600 * 90_000);
    assert_eq!(slate.next_due(), Duration::from_millis(600_100));
    // And the clock is what the picture stands for: the text is the one of ten minutes in.
    assert!(slate.text().ends_with("10 min 00 s") || slate.text().ends_with("9 min 59 s"), "{}", slate.text());
}

#[test]
fn a_pause_then_normal_pace_sends_no_extra_pictures() {
    let mut slate = H264Slate::open(&request(320, 240, |_| {})).unwrap();
    poll(&mut slate, Duration::ZERO);
    poll(&mut slate, Duration::from_secs(30));
    let frames = run(&mut slate, 31, 2);
    assert_eq!(frames.len(), 20);
    let pts: Vec<i64> = frames.iter().map(|f| f.pts).collect();
    assert!(pts.windows(2).all(|w| w[1] - w[0] == 9000), "{pts:?}");
}

#[test]
fn the_pts_do_not_drift_over_days() {
    let mut slate = H264Slate::open(&request(16, 16, |c| c.fps = Some(7))).unwrap();
    let day = Duration::from_secs(86_400 * 3);
    poll(&mut slate, day);
    let frames = poll(&mut slate, day + Duration::from_secs(1));
    // Seven pictures a second do not divide 90 kHz: the pts are rounded down from the count, never summed.
    let last = frames.last().unwrap();
    let count = slate.next - 1;
    assert_eq!(last.pts, i64::try_from(u128::from(count) * 90_000 / 7).unwrap());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Over 24 simulated hours of polls at irregular moments (and pauses of the timer), every picture's
    /// time is its index on the clock, the indexes only go up, and no two pictures share a time.
    #[test]
    fn no_drift_of_the_pts_over_24_hours(fps in 1u32..=30, steps in proptest::collection::vec(1u64..=180_000, 40..400)) {
        let mut slate = H264Slate::open(&request(16, 16, |c| c.fps = Some(fps))).unwrap();
        let (mut at_ms, mut last_pts, mut last_index) = (0u64, -1i64, None::<u64>);
        let mut out = Vec::new();
        for step in steps {
            at_ms = (at_ms + step).min(86_400_000);
            out.clear();
            slate.poll(Duration::from_millis(at_ms), &mut out);
            for frame in &out {
                prop_assert!(frame.pts > last_pts, "{} after {}", frame.pts, last_pts);
                last_pts = frame.pts;
                // The picture's index is its pts on the clock, rounded.
                let index = (u128::try_from(frame.pts).unwrap() * u128::from(fps)).div_ceil(90_000);
                let index = u64::try_from(index).unwrap();
                prop_assert_eq!(i64::try_from(u128::from(index) * 90_000 / u128::from(fps)).unwrap(), frame.pts);
                prop_assert!(last_index.is_none_or(|l| index > l));
                last_index = Some(index);
                // Never ahead of the moment polled.
                prop_assert!(u128::from(index) * 1000 <= u128::from(at_ms) * u128::from(fps));
            }
        }
    }
}

#[test]
fn a_new_cause_that_changes_a_digit_is_a_small_p_picture_and_the_next_group_starts_with_its_idr() {
    let mut slate = H264Slate::open(&request(640, 360, |c| {
        c.clock = false;
        c.text.away = Some("STATUS\nCODE 1".to_owned());
        c.text.refused = Some("STATUS\nCODE 2".to_owned());
    }))
    .unwrap();
    let first = poll(&mut slate, Duration::ZERO).remove(0);
    slate.update(GapCause::Away, SystemTime::now());
    let quiet = poll(&mut slate, Duration::from_millis(100));
    assert!(!quiet[0].keyframe && quiet[0].data.len() <= 24, "the same text: nothing to redraw");
    slate.update(GapCause::Refused, SystemTime::now());
    let redrawn = poll(&mut slate, Duration::from_millis(200));
    assert!(!redrawn[0].keyframe, "a P picture, not an IDR");
    assert!(redrawn[0].data.len() < 1200, "{} bytes for a digit", redrawn[0].data.len());
    assert_eq!(slate.text(), "STATUS\nCODE 2");
    let after = poll(&mut slate, Duration::from_millis(300));
    assert!(!after[0].keyframe && after[0].data.len() <= 24);
    // The group boundary: an IDR of the current text.
    let frames = run(&mut slate, 1, 2);
    let boundary = frames.iter().find(|f| f.keyframe).unwrap();
    assert_ne!(boundary.data, first.data);
    assert_eq!(boundary.data, slate.idr);
}

#[test]
fn a_new_text_that_is_not_cheaper_than_an_idr_is_an_idr() {
    let mut slate = H264Slate::open(&request(640, 360, |c| c.clock = false)).unwrap();
    poll(&mut slate, Duration::ZERO);
    slate.update(GapCause::Refused, SystemTime::now());
    let frame = poll(&mut slate, Duration::from_millis(100)).remove(0);
    assert_eq!(slate.text(), "porch\nACCESS REFUSED");
    assert!(frame.keyframe && frame.data == slate.idr, "the whole picture moved: an IDR says it in fewer bytes");
}

#[test]
fn the_elapsed_line_ticks_once_a_second_as_small_pictures() {
    let mut slate = H264Slate::open(&request(1280, 720, |_| {})).unwrap();
    let frames = run(&mut slate, 0, 4);
    assert_eq!(frames.len(), 40);
    let big: Vec<usize> = frames.iter().enumerate().filter(|(_, f)| f.data.len() > 24).map(|(i, _)| i).collect();
    // The IDR, then one picture a second at most (the wall time the picture stands for is the open's, so
    // the seconds roll at the open's own fraction of a second).
    assert!(big.contains(&0) && big.len() <= 5, "{big:?}");
    let ticks: usize = frames.iter().skip(1).filter(|f| f.data.len() > 24 && !f.keyframe).map(|f| f.data.len()).sum();
    assert!(ticks < 12 * 1024, "{ticks} bytes of changes in 4 s");
    assert!(frames.iter().filter(|f| f.keyframe).count() == 2, "an IDR every two seconds");
}

#[test]
fn clock_off_sends_nothing_but_skips_after_the_first_picture() {
    let mut slate = H264Slate::open(&request(640, 360, |c| c.clock = false)).unwrap();
    let frames = run(&mut slate, 0, 5);
    let sizes: Vec<usize> = frames.iter().filter(|f| !f.keyframe).map(|f| f.data.len()).collect();
    assert!(sizes.iter().all(|&n| n <= 24), "{sizes:?}");
    assert_eq!(frames.iter().filter(|f| f.keyframe).count(), 3);
    // The group's IDR repeats: the same bytes, nothing redrawn.
    let keys: Vec<&Bytes> = frames.iter().filter(|f| f.keyframe).map(|f| &f.data).collect();
    assert!(keys.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn colours_are_the_configured_ones() {
    let mut slate = H264Slate::open(&request(320, 240, |c| {
        c.background = [0x10, 0x30, 0xA0];
        c.foreground = [0xF0, 0xF0, 0x20];
        c.clock = false;
    }))
    .unwrap();
    poll(&mut slate, Duration::ZERO);
    let bg = Rgb(0x10, 0x30, 0xA0).to_yuv();
    let canvas = slate.canvas();
    assert_eq!((canvas.luma()[0], canvas.cb()[0], canvas.cr()[0]), (bg.y, bg.u, bg.v));
    let ink = Rgb(0xF0, 0xF0, 0x20).to_yuv();
    assert!(canvas.luma().contains(&ink.y) && canvas.cb().contains(&ink.u));
}

#[test]
fn the_cached_group_of_a_one_hour_slate_stays_under_the_bound() {
    // Away since 59 min 50 s: the hour rolls at 10 s, "59 min 59 s" -> "1 h 00 min" changes the text's width.
    let since = SystemTime::now() - Duration::from_secs(3590);
    let mut slate = H264Slate::open(&request_since(640, 360, since, |_| {})).unwrap();
    let frames = run(&mut slate, 0, 3600);
    let mut worst = 0usize;
    let mut group = 0usize;
    for frame in &frames {
        if frame.keyframe {
            group = 0;
        }
        group += frame.data.len();
        worst = worst.max(group);
    }
    assert!(worst < GROUP_BUDGET, "{worst} bytes in a group");
    // After the hour the elapsed time moves a minute at a time: the picture is quiet.
    let last = &frames[frames.len() - 100..];
    assert!(last.iter().filter(|f| !f.keyframe && f.data.len() > 24).count() <= 1);
    assert!(slate.text().contains("2 h 00 min") || slate.text().contains("1 h 59 min"), "{}", slate.text());
}

#[test]
fn the_group_budget_forces_an_idr_instead_of_growing() {
    let mut slate = H264Slate::open(&request(640, 360, |c| c.fps = Some(30))).unwrap();
    slate.group_bytes = slate.budget() - 8;
    poll(&mut slate, Duration::ZERO);
    slate.group_bytes = slate.budget() - 8;
    slate.update(GapCause::Failed, SystemTime::now());
    let frame = poll(&mut slate, Duration::from_millis(40)).remove(0);
    assert!(frame.keyframe, "no room in the group: an IDR starts the next one");
    assert!(slate.group_bytes < GROUP_BUDGET);
}

#[test]
fn an_idr_of_1080p_is_far_under_the_bound() {
    let mut slate = H264Slate::open(&request(1920, 1080, |c| c.clock = false)).unwrap();
    let idr = poll(&mut slate, Duration::ZERO).remove(0);
    assert!(idr.data.len() < 128 * 1024, "{} bytes", idr.data.len());
    let skip = poll(&mut slate, Duration::from_millis(100)).remove(0);
    assert!(skip.data.len() <= 24, "{} bytes", skip.data.len());
}

#[test]
fn long_text_at_8k_is_drawn_smaller_until_it_fits() {
    let text = "WWWW WWWW ".repeat(25);
    let mut slate = H264Slate::open(&request(8192, 4320, |c| c.text.away = Some(text.clone()))).unwrap();
    let idr = poll(&mut slate, Duration::ZERO).remove(0);
    assert!(idr.data.len() <= MAX_IDR_BYTES + 100, "{} bytes", idr.data.len());
}

#[test]
fn the_camera_size_wins_over_the_configured_one() {
    let params = Params::after_camera(None, (640, 360));
    let sps = Bytes::from(params.sps_nal());
    let mut req = request(1280, 720, |_| {});
    req.shape = vec![TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps, pps: Bytes::new() })];
    let slate = H264Slate::open(&req).unwrap();
    assert_eq!(slate.size(), (640, 360));
    // Parameter sets that are not a camera's (garbage) fall back to the configured size.
    req.shape = vec![
        TrackInfo::video(Codec::H264)
            .with_params(CodecParams::H264 { sps: Bytes::from_static(&[0x67, 1, 2]), pps: Bytes::new() }),
    ];
    assert_eq!(H264Slate::open(&req).unwrap().size(), (1280, 720));
}
