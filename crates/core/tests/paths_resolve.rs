//! `Hub::resolve`: streams made from the path table, bounded and removed once
//! nothing uses them (N-PATHS-REGEX PC3), on scripted sources and virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::paths::{
    Action, Origin, PathDefaults, PathPartial, PathTable, Resolve, ResolveError, Secret, expand_sources,
};
use oxrtc_core::{Codec, ConsumerTag, GapForce, Hub, HubError, Limits, Want};
use proptest::prelude::*;

/// An entry whose source is `source`, pulled on demand.
fn pulled(source: &str) -> PathPartial {
    PathPartial { source: Some(Secret::new(source)), on_demand: Some(true), ..PathPartial::default() }
}

fn table(entries: Vec<(&str, PathPartial)>) -> Arc<PathTable> {
    let entries: Vec<(String, PathPartial)> = entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    Arc::new(PathTable::build(&PathDefaults::default(), &entries).unwrap())
}

/// Cameras `cam1` to `cam9`, and a hub that makes `camN` from `fake:/camN`
/// (the `/` ends the source's authority: a capture there needs no leave).
fn cameras(limits: Limits) -> (Arc<Hub>, Arc<FakeFactory>) {
    let factory = Arc::new(FakeFactory::default());
    for n in 1..10 {
        factory.add(&format!("/cam{n}"), Script::video(Codec::H264, Script::gop(5)));
    }
    let hub = hub_with(factory.clone(), limits);
    hub.set_paths(table(vec![("~^cam(\\d+)$", pulled("fake:/cam$G1"))]));
    (hub, factory)
}

fn read(peer: u32) -> Resolve<'static> {
    Resolve { action: Action::Read, peer: Some(IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + peer))), query: "" }
}

async fn pass(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

#[tokio::test(start_paused = true)]
async fn a_name_a_pattern_matches_makes_one_stream_and_get_stays_exact() {
    let (hub, _) = cameras(limits());
    assert!(hub.get("cam1").is_none(), "get never makes a stream");
    let stream = hub.resolve("cam1", &read(1)).unwrap();
    assert!(Arc::ptr_eq(&stream, &hub.resolve("cam1", &read(2)).unwrap()));
    assert!(Arc::ptr_eq(&stream, &hub.get("cam1").unwrap()));
    assert_eq!(stream.specs().map(|s| s.expose().to_owned()).collect::<Vec<_>>(), ["fake:/cam1"]);
    assert_eq!(
        hub.origin("cam1"),
        Some(Origin::Dynamic { conf_name: "~^cam(\\d+)$".into(), captures: vec!["1".into()] })
    );
    assert!(matches!(hub.resolve("garage", &read(1)), Err(ResolveError::NotConfigured)));
    let probe = Resolve { action: Action::Probe, ..read(1) };
    assert!(matches!(hub.resolve("cam2", &probe), Err(ResolveError::NotConfigured)));
    let publish = Resolve { action: Action::Publish, ..read(1) };
    assert!(matches!(hub.resolve("cam2", &publish), Err(ResolveError::NotPublisher)));
    assert!(hub.resolve("cam1", &publish).is_ok(), "an existing stream is returned whatever is asked");
    assert_eq!((hub.len(), hub.dynamic_len()), (1, 1), "nothing else was made");
}

#[tokio::test(start_paused = true)]
async fn an_entry_without_a_source_of_its_own_makes_nothing() {
    let hub = hub_with(Arc::new(FakeFactory::default()), limits());
    assert!(matches!(hub.resolve("cam1", &read(1)), Err(ResolveError::NotConfigured)), "no table");
    let redirect = PathPartial {
        source: Some(Secret::new("redirect")),
        source_redirect: Some(Secret::new("/elsewhere")),
        ..PathPartial::default()
    };
    hub.set_paths(table(vec![("moved", redirect), ("all_others", PathPartial::default())]));
    assert!(matches!(hub.resolve("moved", &read(1)), Err(ResolveError::Redirect(t)) if t.expose() == "/elsewhere"));
    assert!(matches!(hub.resolve("live/abc", &read(1)), Err(ResolveError::AwaitsPublisher)));
    // A name a client may not choose never reaches the patterns.
    assert!(matches!(hub.resolve("a b", &read(1)), Err(ResolveError::NotConfigured)));
    assert!(matches!(hub.resolve("_publish/x", &read(1)), Err(ResolveError::NotConfigured)));
    assert!(hub.is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_unused_stream_is_removed_after_the_entry_s_delay_and_not_before() {
    let (hub, factory) = cameras(limits());
    let fake = factory.add("/cam1", Script::video(Codec::H264, Script::gop(5)));
    let stream = hub.resolve("cam1", &read(1)).unwrap();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    sub.recv().await.unwrap();
    pass(60).await;
    assert!(hub.get("cam1").is_some(), "a reader holds it");
    drop(sub);
    // `sourceOnDemandCloseAfter` is MediaMTX's 10 s.
    pass(9).await;
    assert!(hub.get("cam1").is_some());
    pass(4).await;
    assert!(hub.get("cam1").is_none(), "gone after the delay and a tick");
    assert!(stream.is_closed());
    assert_eq!(hub.dynamic_len(), 0);
    assert_eq!(fake.active(), 0, "its source stopped");
    // And made again for the next reader.
    assert!(hub.resolve("cam1", &read(1)).is_ok());
}

#[tokio::test(start_paused = true)]
async fn the_delay_is_at_least_five_seconds_and_asking_again_restarts_it() {
    let hub = hub_with(Arc::new(FakeFactory::default()), limits());
    hub.set_paths(table(vec![(
        "all_others",
        PathPartial { close_after: Some(Duration::from_millis(100)), ..pulled("stream:elsewhere") },
    )]));
    hub.resolve("a", &read(1)).unwrap();
    pass(4).await;
    hub.resolve("a", &read(1)).unwrap();
    pass(4).await;
    assert!(hub.get("a").is_some(), "asked again 4 s ago");
    pass(4).await;
    assert!(hub.get("a").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_stream_read_through_an_alias_of_another_is_kept() {
    let (hub, _) = cameras(limits());
    hub.resolve("cam1", &read(1)).unwrap();
    let alias = hub.upsert("front", &["stream:cam1"]).unwrap();
    let sub = alias.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    pass(60).await;
    assert!(hub.get("cam1").is_some(), "its source is read through `front`");
    drop(sub);
    pass(15).await;
    assert!(hub.get("cam1").is_none() && hub.get("front").is_some());
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_operator_writes_or_removes_is_the_table_s_no_more() {
    let (hub, _) = cameras(limits());
    hub.resolve("cam1", &read(1)).unwrap();
    hub.resolve("cam2", &read(1)).unwrap();
    hub.upsert("cam1", &["fake:/cam1"]).unwrap();
    assert_eq!(hub.origin("cam1"), Some(Origin::Written));
    assert!(hub.remove("cam2"));
    assert_eq!(hub.dynamic_len(), 0);
    pass(60).await;
    assert!(hub.get("cam1").is_some(), "never swept");
}

#[tokio::test(start_paused = true)]
async fn the_hub_s_cap_and_the_entry_s_cap_refuse_the_next_one() {
    let (hub, _) = cameras(Limits { max_dynamic_streams: 2, ..limits() });
    hub.resolve("cam1", &read(1)).unwrap();
    hub.resolve("cam2", &read(1)).unwrap();
    assert!(matches!(hub.resolve("cam3", &read(1)), Err(ResolveError::TooManyDynamic)));
    assert!(hub.resolve("cam2", &read(1)).is_ok(), "one already there is served");
    pass(15).await;
    assert!(hub.resolve("cam3", &read(1)).is_ok(), "room again once the others went");

    let (hub, _) = cameras(limits());
    let one = PathPartial { max_dynamic: Some(1), ..pulled("fake:/cam$G1") };
    hub.set_paths(table(vec![("~^cam(\\d)$", one), ("~^spare(\\d)$", pulled("fake:/cam$G1"))]));
    hub.resolve("cam1", &read(1)).unwrap();
    assert!(matches!(hub.resolve("cam2", &read(1)), Err(ResolveError::TooManyDynamic)));
    assert!(hub.resolve("spare2", &read(1)).is_ok(), "another entry has its own count");

    let (hub, _) = cameras(Limits { max_streams: 1, ..limits() });
    hub.resolve("cam1", &read(1)).unwrap();
    assert!(matches!(hub.resolve("cam2", &read(1)), Err(ResolveError::Hub(HubError::TooManyStreams))));
}

#[tokio::test(start_paused = true)]
async fn a_flood_of_names_is_capped_and_rate_limited_per_address() {
    let hub = hub_with(Arc::new(FakeFactory::default()), limits());
    hub.set_paths(table(vec![("all_others", pulled("stream:elsewhere"))]));
    let results: Vec<_> = (0..100).map(|n| hub.resolve(&format!("a{n}"), &read(1))).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 40, "the burst of one address");
    assert!(matches!(results[99], Err(ResolveError::RateLimited)));
    // 5 000 names from many addresses: never more than the cap.
    for n in 0..5000_u32 {
        let _ = hub.resolve(&format!("b{n}"), &read(2 + n / 10));
    }
    assert_eq!((hub.len(), hub.dynamic_len()), (256, 256));
    assert!(matches!(hub.resolve("one-more", &read(9999)), Err(ResolveError::TooManyDynamic)));
    pass(15).await;
    assert_eq!((hub.len(), hub.dynamic_len()), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_new_table_closes_what_it_no_longer_gives_and_keeps_the_rest() {
    let (hub, _) = cameras(limits());
    let kept = hub.resolve("cam1", &read(1)).unwrap();
    let spare = PathPartial { max_readers: Some(3), ..pulled("fake:/cam$G1") };
    hub.set_paths(table(vec![("~^cam(\\d+)$", spare)]));
    assert!(!kept.is_closed() && hub.dynamic_len() == 1, "same source: left running");
    hub.set_paths(table(vec![("~^cam(\\d+)$", pulled("fake:/cam2"))]));
    assert!(kept.is_closed() && hub.is_empty(), "another source: closed, made again on demand");
    let again = hub.resolve("cam1", &read(1)).unwrap();
    hub.set_paths(table(vec![]));
    assert!(again.is_closed() && hub.is_empty(), "no entry left");
}

#[test]
fn a_machine_the_client_names_must_be_one_the_entry_lists() {
    let partial = PathPartial {
        allow_capture_in_host: Some(true),
        capture_hosts: Some(vec!["cam-1.lan".into(), "10.0.0.0/8".into()]),
        ..pulled("rtsp://user:pa55@$G1:554/live")
    };
    let table = table(vec![("~^ip/(.+)$", partial)]);
    let sources = |name: &str| {
        let found = table.find(name).unwrap();
        expand_sources(found.conf(), name, found.captures(), "")
    };
    assert_eq!(sources("ip/10.1.2.3").unwrap(), ["rtsp://user:pa55@10.1.2.3:554/live"]);
    assert!(sources("ip/cam-1.lan").is_ok());
    for refused in ["ip/127.0.0.1", "ip/192.168.1.5", "ip/169.254.169.254", "ip/localhost", "ip/2130706433"] {
        let error = sources(refused).unwrap_err().to_string();
        assert!(matches!(sources(refused), Err(ResolveError::Source(_))), "{refused}");
        assert!(!error.contains("pa55"), "{error}");
    }
}

#[test]
fn a_reader_s_query_never_reaches_an_ffmpeg_input() {
    let entry = ("all_others".to_owned(), pulled("ffmpeg:rtsp://cam/live?$MTX_QUERY"));
    let error = PathTable::build(&PathDefaults::default(), &[entry]).unwrap_err().to_string();
    assert!(error.contains("$MTX_QUERY is not accepted in an ffmpeg: source"), "{error}");
}

/// One thing that happens to the hub.
#[derive(Debug, Clone)]
enum Step {
    Ask { name: u8, peer: u8 },
    Join { name: u8 },
    Leave,
    Write { name: u8 },
    Remove { name: u8 },
    Pass { seconds: u8 },
    Swap { keep: bool },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => (0..12_u8, 0..3_u8).prop_map(|(name, peer)| Step::Ask { name, peer }),
        2 => (0..12_u8).prop_map(|name| Step::Join { name }),
        2 => Just(Step::Leave),
        1 => (0..12_u8).prop_map(|name| Step::Write { name }),
        1 => (0..12_u8).prop_map(|name| Step::Remove { name }),
        3 => (0..20_u8).prop_map(|seconds| Step::Pass { seconds }),
        1 => any::<bool>().prop_map(|keep| Step::Swap { keep }),
    ]
}

async fn run(steps: Vec<Step>) {
    let factory = Arc::new(FakeFactory::default());
    factory.add("/cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, Limits { max_dynamic_streams: 5, ..limits() });
    let full = || table(vec![("~^n\\d+$", pulled("fake:/cam"))]);
    let half = || table(vec![("~^n\\d$", pulled("fake:/cam"))]);
    hub.set_paths(full());
    let mut readers = Vec::new();
    for step in steps {
        match step {
            Step::Ask { name, peer } => {
                let _ = hub.resolve(&format!("n{name}"), &read(u32::from(peer)));
            }
            Step::Join { name } => {
                if let Some(stream) = hub.get(&format!("n{name}")) {
                    readers.push(stream.preload(&Want::all()).await);
                }
            }
            Step::Leave => drop(readers.pop()),
            Step::Write { name } => {
                let _ = hub.upsert(&format!("n{name}"), &["fake:/cam"]);
            }
            Step::Remove { name } => {
                hub.remove(&format!("n{name}"));
            }
            Step::Pass { seconds } => pass(u64::from(seconds)).await,
            Step::Swap { keep } => hub.set_paths(if keep { full() } else { half() }),
        }
        let table = hub.paths().unwrap();
        let dynamic: Vec<String> = hub
            .streams()
            .iter()
            .map(|s| s.name().to_owned())
            .filter(|n| matches!(hub.origin(n), Some(Origin::Dynamic { .. })))
            .collect();
        assert!(dynamic.len() <= 5, "{dynamic:?}");
        assert_eq!(dynamic.len(), hub.dynamic_len(), "no mark without its stream");
        assert!(dynamic.iter().all(|n| table.find(n).is_ok()), "no stream without its entry: {dynamic:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn any_order_of_events_keeps_every_bound(steps in prop::collection::vec(step(), 0..60)) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
        runtime.block_on(run(steps));
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_under_a_maintenance_slate_is_not_swept_until_the_slate_is_lifted() {
    let (hub, _) = cameras(limits());
    assert!(hub.set_gap_maker(Arc::new(common::gap::Maker::default())));
    hub.resolve("cam1", &read(1)).unwrap();
    hub.force_gap("cam1", Some(GapForce::default())).unwrap();
    pass(120).await;
    hub.sweep_dynamic();
    assert!(hub.get("cam1").is_some(), "the operator's stream was removed under them");
    assert!(hub.forced_gap("cam1").is_some(), "and the camera would be shown to the next reader");
    hub.force_gap("cam1", None).unwrap();
    pass(120).await;
    hub.sweep_dynamic();
    assert!(hub.get("cam1").is_none(), "lifted, it is unused like any other");
}
