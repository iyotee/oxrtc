//! When a slot is away, and what the slate does then (F24A2): every trigger on
//! scripted sources and the paused clock, the fake maker of numbered frames of
//! `common::gap`. The real path (FFmpeg, MediaMTX, a browser) is F24P2's.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::gap::{Ev, config, first, gap_hub, is_live, is_slate, last, watch};
use common::{After, FakeFactory, Logs, Script, limits};
use oxrtc_core::{Codec, ConsumerTag, GapCause, Limits, Want};
use tokio::time::Instant;

const MS: Duration = Duration::from_millis(1);

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

fn ms(n: u64) -> Duration {
    MS * u32::try_from(n).unwrap()
}

fn near(at: Option<Duration>, wanted: u64, slack: u64) {
    let at = at.expect("it happened");
    assert!(at >= ms(wanted) && at <= ms(wanted + slack), "at {at:?}, wanted {wanted} ms (+{slack})");
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_no_slate_is_answered_at_the_probe_deadline_as_before() {
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    let start = Instant::now();
    assert!(stream.subscribe(&Want::all(), tag()).await.is_err());
    assert!(start.elapsed() >= ms(2000), "nothing came before the probe deadline");
    assert_eq!(maker.opened(), 0);
    assert_eq!(hub.gaps_running(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_viewer_of_a_dead_source_is_answered_by_the_slate_after_connect_not_at_the_probe_deadline() {
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    hub.set_gap("cam", Some(config(300, 500))).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.expect("the slate answers");
    let events = watch(&mut sub, start, ms(1000)).await;
    near(first(&events, |ev| *ev == Ev::Tracks), 300, 40);
    assert_eq!(events[1].1, Ev::Slate(true), "a slate starts on a keyframe: {events:?}");
    assert!(first(&events, is_live).is_none());
    assert_eq!(maker.opened(), 1);
    assert_eq!(hub.gaps_running(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_ended_has_its_slate_after_the_after_delay_from_the_end() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(5));
    script.after = After::End;
    script.outage = 2..1000;
    factory.add("cam", script);
    let (hub, _) = gap_hub(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    hub.set_gap("cam", Some(config(2000, 500))).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let events = watch(&mut sub, start, ms(1500)).await;
    let ended = last(&events, is_live).expect("live frames first");
    assert!(ended <= ms(260), "the live run lasts 5 frames: {ended:?}");
    // The run ended with its last frame: the slate is `after` behind it.
    let began = first(&events, is_slate).expect("then the slate");
    assert!(began >= ended + ms(480) && began <= ended + ms(560), "{began:?} after the end at {ended:?}");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_goes_quiet_has_its_slate_after_quiet_and_the_live_keyframe_takes_over() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, [Script::gop(5), Script::gop(5)].concat());
    script.pause_at = Some((5, Duration::from_secs(4)));
    script.stall_timeout = Some(Duration::from_secs(10));
    factory.add("cam", script);
    let (hub, maker) = gap_hub(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut cfg = config(2000, 500);
    cfg.quiet = Some(ms(1000));
    hub.set_gap("cam", Some(cfg)).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let events = watch(&mut sub, start, ms(5000)).await;
    // Frame 4, the last before the pause, was published at 200 ms.
    near(first(&events, is_slate), 1200, 120);
    let live_again = events.iter().filter(|(at, ev)| is_live(ev) && *at > ms(1000)).map(|(at, _)| *at).next().unwrap();
    assert!(live_again >= ms(4200) && live_again <= ms(4300), "{live_again:?}");
    let last_slate = last(&events, is_slate).unwrap();
    assert!(last_slate <= live_again, "no slate frame after the cutover: {events:?}");
    // The slate and the source have the same shape: the readers are not told
    // a new track list, the frames just go on.
    let tracks = events.iter().filter(|(at, ev)| *at > ms(1000) && *ev == Ev::Tracks).count();
    assert_eq!(tracks, 0, "{events:?}");
    assert_eq!(maker.opened(), 1);
    assert_eq!(maker.alive(), 0, "the generator is gone after the cutover");
    assert_eq!(hub.gaps_running(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_cause_follows_the_last_error() {
    for (target, cause) in [("auth", GapCause::Refused), ("declined", GapCause::Failed), ("unreach", GapCause::Away)] {
        let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
        let stream = hub.upsert("cam", &[format!("dead:{target}")]).unwrap();
        hub.set_gap("cam", Some(config(300, 500))).unwrap();
        let _sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
        assert_eq!(maker.causes(), vec![cause], "{target}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_source_still_connecting_says_connecting_then_the_text_changes_when_it_fails() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(5));
    script.start_delay = Duration::from_secs(1);
    script.fail_first = 1000;
    factory.add("cam", script);
    let (hub, maker) = gap_hub(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    hub.set_gap("cam", Some(config(300, 500))).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let start = Instant::now();
    let _ = watch(&mut sub, start, ms(1500)).await;
    assert_eq!(maker.causes(), vec![GapCause::Connecting]);
    assert_eq!(*maker.updates.lock().unwrap(), vec![GapCause::Away], "told once, when the attempt failed");
}

#[tokio::test(start_paused = true)]
async fn a_source_this_build_cannot_read_has_its_slate_at_once() {
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    let stream = hub.upsert("cam", &["dead:unsupported"]).unwrap();
    hub.set_gap("cam", Some(config(5000, 5000))).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let events = watch(&mut sub, start, ms(300)).await;
    near(first(&events, |ev| *ev == Ev::Tracks), 0, 30);
    assert_eq!(maker.causes(), vec![GapCause::Failed]);
}

#[tokio::test(start_paused = true)]
async fn a_source_known_to_fail_gives_a_new_viewer_its_slate_after_after_not_connect() {
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    hub.set_gap("cam", Some(config(1500, 200))).unwrap();
    let first_viewer = stream.subscribe(&Want::all(), tag()).await.unwrap();
    drop(first_viewer);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(hub.gaps_running(), 0, "no viewer, no slate");
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let events = watch(&mut sub, start, ms(600)).await;
    near(first(&events, |ev| *ev == Ev::Tracks), 200, 40);
    assert_eq!(maker.opened(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_slate_ends_at_once_when_the_last_viewer_goes() {
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    hub.set_gap("cam", Some(config(0, 0))).unwrap();
    let sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!((hub.gaps_running(), maker.alive()), (1, 1));
    drop(sub);
    tokio::time::sleep(ms(10)).await;
    assert_eq!((hub.gaps_running(), maker.alive()), (0, 0), "no grace: the idle grace is 1 s");
}

#[tokio::test(start_paused = true)]
async fn the_slate_that_lost_its_configuration_stops_and_a_new_one_starts_again() {
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    hub.set_gap("cam", Some(config(0, 0))).unwrap();
    let _sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(maker.alive(), 1);
    hub.set_gap("cam", Some(config(0, 0))).unwrap();
    tokio::time::sleep(ms(100)).await;
    assert_eq!((maker.opened(), maker.alive()), (1, 1), "the same configuration changes nothing");
    hub.set_gap("cam", None).unwrap();
    tokio::time::sleep(ms(100)).await;
    assert_eq!((maker.alive(), hub.gaps_running()), (0, 0));
    hub.set_gap("cam", Some(config(0, 0))).unwrap();
    tokio::time::sleep(ms(100)).await;
    assert_eq!((maker.opened(), maker.alive()), (2, 1));
}

#[tokio::test(start_paused = true)]
async fn as_many_slates_run_as_max_active_allows_and_the_next_says_so_once() {
    let (logs, _guard) = Logs::capture();
    let mut slow = limits();
    slow.probe_timeout = Duration::from_secs(10);
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), slow);
    let a = hub.upsert("a", &["dead:unreach"]).unwrap();
    let b = hub.upsert("b", &["dead:unreach"]).unwrap();
    let mut cfg = config(0, 0);
    cfg.max_active = 1;
    hub.set_gap("a", Some(cfg.clone())).unwrap();
    hub.set_gap("b", Some(cfg)).unwrap();
    let sub_a = a.subscribe(&Want::all(), tag()).await.unwrap();
    let waiting = tokio::spawn(async move { b.subscribe(&Want::all(), tag()).await });
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!((maker.opened(), hub.gaps_running()), (1, 1), "b has none: today's behaviour");
    assert_eq!(logs.lines("max_active").len(), 1, "said once, not at each retry");
    drop(sub_a);
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(maker.opened(), 2, "b takes the place a gave back");
    assert!(waiting.await.unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_maker_that_refuses_leaves_todays_behaviour_and_says_so_once() {
    let (logs, _guard) = Logs::capture();
    let (hub, maker) = gap_hub(Arc::new(FakeFactory::default()), limits());
    maker.refuse.store(true, std::sync::atomic::Ordering::SeqCst);
    let stream = hub.upsert("cam", &["dead:unreach"]).unwrap();
    hub.set_gap("cam", Some(config(0, 0))).unwrap();
    assert!(stream.subscribe(&Want::all(), tag()).await.is_err());
    assert_eq!(maker.opened(), 1, "asked once for this outage");
    assert_eq!(logs.lines("slate not made").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_slate_does_not_hide_a_dead_source_from_the_watchdog() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(3));
    script.stall_timeout = Some(Duration::from_secs(3));
    let fake = factory.add("cam", script);
    let (hub, maker) = gap_hub(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut cfg = config(2000, 500);
    cfg.quiet = Some(ms(1000));
    hub.set_gap("cam", Some(cfg)).unwrap();
    let start = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let events = watch(&mut sub, start, ms(4000)).await;
    assert!(fake.runs() >= 2, "the watchdog restarted the source behind its slate: {} runs", fake.runs());
    let slate = first(&events, is_slate).expect("the slate ran meanwhile");
    assert!(slate < ms(1500), "{slate:?}");
    let live_again = events.iter().filter(|(at, ev)| is_live(ev) && *at > ms(3000)).count();
    assert!(live_again > 0, "the restarted source took over: {events:?}");
    assert_eq!(maker.opened(), 1, "one slate through the restart");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_returns_during_the_minimum_waits_with_its_keyframe_and_takes_over_when_it_passes() {
    // With no minimum the source takes over when its retry (jittered) delivers.
    for (min_ms, cutover, slack) in [(0u64, 50u64, 400u64), (1000, 1000, 60)] {
        let factory = Arc::new(FakeFactory::default());
        let mut script = Script::video(Codec::H264, [Script::gop(10), Script::gop(10)].concat());
        script.fail_first = 1;
        factory.add("cam", script);
        let (hub, _) = gap_hub(factory, limits());
        let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
        let mut cfg = config(0, 0);
        cfg.min_slate = ms(min_ms);
        hub.set_gap("cam", Some(cfg)).unwrap();
        let start = Instant::now();
        let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
        let events = watch(&mut sub, start, ms(1500)).await;
        let live = first(&events, is_live).expect("the source took over");
        assert!(live >= ms(cutover) && live <= ms(cutover + slack), "min {min_ms}: live at {live:?}");
        assert_eq!(events.iter().find(|(_, ev)| is_live(ev)).map(|(_, ev)| ev.clone()), Some(Ev::Live(true)));
        let lives: Vec<_> = events.iter().filter(|(_, ev)| is_live(ev)).collect();
        assert_eq!(lives.len(), 20, "min {min_ms}: no frame of the source is lost to the wait");
        assert!(last(&events, is_slate).unwrap() <= live, "min {min_ms}: nothing of the slate after the cutover");
    }
}

#[tokio::test(start_paused = true)]
async fn a_healthy_source_with_a_slate_configured_is_frame_for_frame_the_same_as_without() {
    async fn run(configured: bool) -> Vec<(Duration, Ev)> {
        let factory = Arc::new(FakeFactory::default());
        factory.add("cam", Script::video(Codec::H264, [Script::gop(25), Script::gop(25)].concat()));
        let (hub, maker) = gap_hub(factory, limits());
        let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
        if configured {
            hub.set_gap("cam", Some(config(2000, 500))).unwrap();
        }
        let start = Instant::now();
        let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
        let events = watch(&mut sub, start, ms(2200)).await;
        assert_eq!(maker.opened(), 0);
        events
    }
    let (with, without) = (run(true).await, run(false).await);
    assert!(with.len() > 40);
    assert_eq!(with, without);
}

#[tokio::test(start_paused = true)]
async fn an_unusable_configuration_is_refused_and_changes_nothing() {
    let (hub, _) = gap_hub(Arc::new(FakeFactory::default()), Limits::default());
    let mut bad = config(0, 0);
    bad.width = 7;
    assert!(hub.set_gap("cam", Some(bad)).is_err());
    assert!(hub.gap_config("cam").is_none());
    hub.set_gap("cam", Some(config(1, 2))).unwrap();
    assert_eq!(hub.gap_config("cam").unwrap().after, ms(2));
}
