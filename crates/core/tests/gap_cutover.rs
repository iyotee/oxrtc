//! The switch between the slate and the source across a whole slot (F24A3): the
//! change of shape is told once however many outages repeat it, a slate that
//! comes and goes with the demand and the source leaves nothing running, and
//! the cutover shows no slate frame after it. The fake maker of numbered
//! frames; the real path is F24P2's.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::gap::{Ev, config, first, gap_hub, is_live, is_slate, last, watch};
use common::{After, FakeFactory, Logs, Script, limits};
use oxrtc_core::{Codec, ConsumerTag, Want};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use tokio::time::Instant;

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

const SEC: Duration = Duration::from_secs(1);

/// A source that runs for 12 s and ends, the next attempt failing while `down` is set.
fn running_script(codec: Codec) -> Script {
    let mut script = Script::video(codec, Script::gop(5).repeat(60));
    script.after = After::End;
    script
}

#[tokio::test(start_paused = true)]
async fn a_source_of_another_shape_than_the_slate_is_told_once_across_three_outages() {
    let (logs, _guard) = Logs::capture();
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", running_script(Codec::H265));
    let (hub, maker) = gap_hub(factory, limits());
    maker.unsupported.lock().unwrap().push(Codec::H265);
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut cfg = config(2000, 300);
    cfg.quiet = Some(Duration::from_secs(30));
    hub.set_gap("cam", Some(cfg)).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let mut lists = 0;
    for cycle in 0..3 {
        fake.down.store(true, Ordering::SeqCst);
        let events = watch(&mut sub, Instant::now(), 25 * SEC).await;
        assert!(first(&events, is_slate).is_some(), "cycle {cycle}: a slate came");
        lists += events.iter().filter(|(_, ev)| *ev == Ev::Tracks).count();
        fake.down.store(false, Ordering::SeqCst);
        let events = watch(&mut sub, Instant::now(), 8 * SEC).await;
        let live = first(&events, is_live).expect("the source came back");
        assert!(last(&events, is_slate).is_none_or(|slate| slate < live), "no slate frame after the cutover");
        lists += events.iter().filter(|(_, ev)| *ev == Ev::Tracks).count();
    }
    // One list at the slate's start and one at the cutover, each outage.
    assert!(lists >= 6, "{lists}");
    assert_eq!(maker.opened(), 3);
    let told = logs.lines("tracks changed from the slate");
    assert_eq!(told.len(), 1, "told once for three outages: {told:?}");
    assert!(told[0].contains("h264 -> h265"), "{told:?}");
    assert_eq!((maker.alive(), hub.gaps_running()), (0, 0));
}

#[derive(Debug, Clone)]
enum Step {
    Down,
    Up,
    Sleep(u16),
    Subscribe,
    Drop,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => Just(Step::Down),
        2 => Just(Step::Up),
        4 => (10u16..4000).prop_map(Step::Sleep),
        3 => Just(Step::Subscribe),
        2 => Just(Step::Drop),
    ]
}

async fn cycles(steps: Vec<Step>) {
    let tasks = || tokio::runtime::Handle::current().metrics().num_alive_tasks();
    let before = tasks();
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", running_script(Codec::H264));
    let (hub, maker) = gap_hub(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut cfg = config(300, 300);
    cfg.min_slate = Duration::from_millis(400);
    hub.set_gap("cam", Some(cfg)).unwrap();
    let mut subs = Vec::new();
    for step in steps {
        match step {
            Step::Down => fake.down.store(true, Ordering::SeqCst),
            Step::Up => fake.down.store(false, Ordering::SeqCst),
            Step::Sleep(ms) => tokio::time::sleep(Duration::from_millis(u64::from(ms))).await,
            Step::Subscribe => {
                if let Ok(Ok(sub)) = tokio::time::timeout(3 * SEC, stream.subscribe(&Want::all(), tag())).await {
                    subs.push(sub);
                }
            }
            Step::Drop => {
                subs.pop();
            }
        }
        // One generator at a time for one stream, and never more than were opened.
        assert!(maker.alive() <= 1 && hub.gaps_running() <= 1);
    }
    drop(subs);
    fake.down.store(false, Ordering::SeqCst);
    tokio::time::sleep(120 * SEC).await;
    assert_eq!((maker.alive(), hub.gaps_running()), (0, 0), "a generator is left");
    drop(stream);
    hub.remove("cam");
    drop(hub);
    tokio::time::sleep(10 * SEC).await;
    assert!(tasks() <= before, "tasks left over: {} after {before}", tasks());
}

#[test]
fn any_order_of_outages_and_demand_leaves_no_generator_and_no_task_behind() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
    let mut runner = TestRunner::new(Config { cases: 48, ..Config::default() });
    runner
        .run(&proptest::collection::vec(step(), 1..30), |steps| {
            runtime.block_on(cycles(steps));
            Ok(())
        })
        .unwrap();
}
