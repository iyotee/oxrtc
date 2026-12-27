//! What a stream holds, by owner (F21D2): the group of pictures its source
//! keeps and the frames waiting in a reader's queue, read from a real hub.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::{Codec, ConsumerTag, TrackInfo, Want};

fn camera() -> Script {
    Script {
        tracks: vec![TrackInfo::video(Codec::H264)],
        frames: (0..400).map(|i| (0, i % 100 == 0)).collect(),
        interval: Duration::from_millis(10),
        ..Script::video(Codec::H264, vec![])
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_reports_its_group_of_pictures_and_what_waits_in_a_readers_queue() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", camera());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let before = stream.memory();
    assert_eq!((before.name.as_str(), before.gop.bytes, before.queues.bytes, before.readers), ("cam", 0, 0, 0));

    // A reader that never reads: its queue fills while the source publishes.
    let _idle = stream.subscribe(&Want::all(), ConsumerTag::new("rtsp")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let held = stream.memory();
    assert_eq!(held.readers, 1, "{held:?}");
    assert!(held.gop.bytes > 0 && held.gop.items > 0, "a group of pictures is cached: {held:?}");
    assert!(held.queues.bytes > 0 && held.queues.items > 0, "the idle reader has frames waiting: {held:?}");
    assert_eq!(hub.memory(), vec![held], "the hub reports each of its streams");
}
