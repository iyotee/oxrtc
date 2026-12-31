//! What a publisher's media is worth, on real UDP and without a browser (F11 WHIPE3): the listing
//! of its session, a keyframe of many packets, loss and a blackout on the network between the
//! camera and the server, and what the answer tells the camera about the rate it may send.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::publisher::{PublisherClient, Unit, connect_publisher};
use common::whipkit::{camera, camera_units, ingest_of, publish, whip_server};
use common::*;
use oxrtc_core::{ConsumerTag, Event, MediaKind, Want};
use oxrtc_webrtc::{PublishConfig, PublisherState, WebRtcServer};
use str0m::format::Codec as RtcCodec;
use str0m::media::MediaKind as RtcKind;

/// Frames and keyframes a reader of `name` has seen, until `stop` says enough.
struct Reader {
    frames: u64,
    keyframes: u64,
    largest_keyframe: usize,
}

async fn read(hub: &std::sync::Arc<oxrtc_core::Hub>, name: &str, mut stop: impl FnMut(&Reader) -> bool) -> Reader {
    let stream = hub.get(name).expect("the stream");
    let mut sub =
        tokio::time::timeout(WAIT, stream.subscribe(&Want::all(), ConsumerTag::new("test"))).await.unwrap().unwrap();
    let mut seen = Reader { frames: 0, keyframes: 0, largest_keyframe: 0 };
    let mut kinds: Vec<MediaKind> = Vec::new();
    while !stop(&seen) {
        let Ok(Some(event)) = tokio::time::timeout(WAIT, sub.recv()).await.map(Result::ok) else { break };
        match event {
            Event::Tracks(list) => kinds = list.iter().map(|t| t.kind).collect(),
            Event::Frame { track, frame } if kinds.get(track) == Some(&MediaKind::Video) => {
                seen.frames += 1;
                if frame.keyframe {
                    seen.keyframes += 1;
                    seen.largest_keyframe = seen.largest_keyframe.max(frame.data.len());
                }
            }
            _ => {}
        }
    }
    seen
}

fn listed(server: &WebRtcServer) -> oxrtc_webrtc::PublisherStats {
    let mut all = server.publishers();
    assert_eq!(all.len(), 1, "one publisher: {all:?}");
    all.remove(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_listing_shows_the_publisher_its_picture_its_rate_and_its_lines() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    assert!(server.publishers().is_empty());
    let client = publish(&server, &ingest, "cam").await.unwrap();
    // Connecting or already connected, by how fast the two found each other; no picture was sent yet.
    assert_ne!(listed(&server).state, PublisherState::Publishing);
    client.send(camera_units(5).await).await;
    // The listing is refreshed once a second, by str0m's statistics event.
    assert!(
        eventually(WAIT, || {
            let all = server.publishers();
            all.first().is_some_and(|p| p.state == PublisherState::Publishing && p.fps > 0 && p.tracks.len() == 2)
        })
        .await,
        "{:?}",
        server.publishers()
    );
    let stats = listed(&server);
    assert_eq!((stats.stream.as_str(), stats.user_agent.as_deref()), ("cam", Some("test-publisher")));
    assert_eq!(stats.remote, Some(client.local));
    assert!(stats.packets > 0 && stats.bytes > 0 && stats.keyframes >= 1, "{stats:?}");
    assert!(stats.width > 0 && stats.height > 0, "the picture's size is the SPS's: {stats:?}");
    assert!((10..=30).contains(&stats.fps), "40 ms apart is 25 pictures a second, got {}", stats.fps);
    assert!(stats.codecs.contains(&oxrtc_core::Codec::H264) && stats.codecs.contains(&oxrtc_core::Codec::Opus));
    let mut kinds: Vec<_> = stats.tracks.iter().map(|t| (t.kind == MediaKind::Video, t.packets > 0)).collect();
    kinds.sort();
    assert_eq!(kinds, vec![(false, true), (true, true)], "sound and picture, each with packets: {:?}", stats.tracks);
    assert!(
        eventually(WAIT, || server.publishers().first().is_some_and(|p| p.reports_taken > 0)).await,
        "the camera's sender reports were taken: {:?}",
        server.publishers()
    );
    assert_eq!(listed(&server).reports_refused, 0, "a camera on this machine's clock is believed");
    client.hang_up().await;
    assert!(eventually(WAIT, || server.publishers().is_empty()).await, "an ended session leaves the listing");
}

/// A keyframe of `size` payload bytes (parameter sets first) at 0 s, a small picture every 40 ms
/// after it, and the keyframe again every `gop` pictures, for `seconds` seconds.
fn gop_units(size: usize, gop: u64, seconds: u64) -> Vec<Unit> {
    let (params, _) = synthetic_h264();
    let oxrtc_core::CodecParams::H264 { sps, pps } = &params else { panic!("H.264") };
    let mut units = Vec::new();
    for n in 0..seconds * 25 {
        let key = n % gop == 0;
        let mut nal = vec![if key { 0x65 } else { 0x41 }, 0x88];
        nal.extend(std::iter::repeat_n((n % 251) as u8, if key { size } else { 300 }));
        let mut data = Vec::new();
        if key {
            for set in [sps.as_ref(), pps.as_ref()] {
                data.extend_from_slice(&[0, 0, 0, 1]);
                data.extend_from_slice(set);
            }
        }
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(&nal);
        units.push(Unit {
            line: 0,
            codec: RtcCodec::H264,
            data,
            time: 90_000 + n * 3600,
            at: Duration::from_millis(n * 40),
        });
    }
    units
}

async fn video_camera(server: &WebRtcServer, ingest: &std::sync::Arc<oxrtc_core::Ingest>) -> PublisherClient {
    connect_publisher(server, ingest, "cam", camera(), &[RtcKind::Video]).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keyframe_of_two_hundred_packets_reaches_the_readers_whole() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = video_camera(&server, &ingest).await;
    // 240 kB: about 200 packets of a 1200-byte payload, the size of a 1080p keyframe at a high rate.
    let size = 240_000;
    client.send(gop_units(size, 25, 3)).await;
    let seen = read(&hub, "cam", |r| r.keyframes >= 2).await;
    assert!(seen.keyframes >= 2, "{} keyframes of {} frames", seen.keyframes, seen.frames);
    assert!(seen.largest_keyframe >= size, "the keyframe arrived whole: {} bytes", seen.largest_keyframe);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn five_percent_of_the_datagrams_lost_are_asked_for_again_and_the_picture_goes_on() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    client.seen.loss_percent.store(5, Ordering::Relaxed);
    client.send(camera_units(6).await).await;
    let seen = read(&hub, "cam", |r| r.frames >= 120).await;
    assert!(seen.frames >= 120, "{} pictures of the 150 sent reached the reader", seen.frames);
    let lost = client.seen.lost.load(Ordering::Relaxed);
    assert!(lost > 0, "the network lost datagrams");
    assert!(
        eventually(WAIT, || server.publishers().first().is_some_and(|p| p.nack > 0)).await,
        "the server asked for them again: {:?}",
        server.publishers()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blackout_is_a_gap_that_asks_for_a_keyframe_and_the_picture_resumes_on_one() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    // A camera that keeps four packets for retransmission, so that what the blackout loses stays lost,
    // and that sends a keyframe every three seconds: the gap is noticed well before the next one.
    let shallow = camera().set_send_buffer_video(4);
    let client = connect_publisher(&server, &ingest, "cam", shallow, &[RtcKind::Video]).await.unwrap();
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    client.send(gop_units(3000, 75, 8)).await;
    let reader_hub = hub.clone();
    let reader = tokio::spawn(async move { read(&reader_hub, "cam", |r| r.keyframes >= 2).await });
    tokio::time::sleep(Duration::from_millis(800)).await;
    let before = client.seen.keyframe_requests.load(Ordering::SeqCst);
    client.seen.blackout.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await;
    client.seen.blackout.store(false, Ordering::Relaxed);
    assert!(
        eventually(WAIT, || client.seen.keyframe_requests.load(Ordering::SeqCst) > before).await,
        "the gap made the server ask the camera for a keyframe (had {before}): {:?}",
        server.publishers()
    );
    let seen = reader.await.unwrap();
    assert!(seen.keyframes >= 2, "the picture resumed on a keyframe: {} frames", seen.frames);
    assert!(eventually(WAIT, || server.publishers().first().is_some_and(|p| p.lost > 0 && p.pli >= 2)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_tells_the_camera_the_ceiling_and_negotiates_transport_wide_feedback() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    let sdp = &client.answered.sdp;
    let section = |kind: &str| {
        let from = sdp.find(&format!("m={kind} ")).unwrap();
        let rest = &sdp[from + 2..];
        rest.split("\r\nm=").next().unwrap().to_owned()
    };
    let (video, audio) = (section("video"), section("audio"));
    assert!(video.contains("\r\nb=AS:60000\r\n"), "{video}");
    assert!(!audio.contains("b=AS"), "sound has no ceiling: {audio}");
    assert!(video.contains("transport-cc") && video.contains("transport-wide-cc"), "{video}");
    assert!(!video.contains("goog-remb"), "no estimate is sent, so none is asked: {video}");
    assert!(video.contains("nack") && video.contains("nack pli"), "{video}");
    let uncapped = PublishConfig { max_mbps: 0, ..PublishConfig::default() };
    let server = whip_server(uncapped, 4).await;
    let hub = common::hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let client = publish(&server, &ingest, "cam2").await.unwrap();
    assert!(!client.answered.sdp.contains("b=AS"), "no cap, no line");
}

/// Sound captured 300 ms before the picture it goes with, sent as late as the picture: the arrival dates say
/// they are together, the sender reports say sound is 300 ms ahead, and the stream's dates follow the reports.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sender_reports_put_sound_and_picture_where_they_were_captured() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    client.seen.lag_ms[1].store(300, Ordering::Relaxed);
    // 10 s: the dates move toward the reports a tenth of the time at a time, 3 s for 300 ms, and the reports come each second or so.
    client.send(camera_units(10).await).await;
    let stream = hub.get("cam").unwrap();
    let mut sub =
        tokio::time::timeout(WAIT, stream.subscribe(&Want::all(), ConsumerTag::new("test"))).await.unwrap().unwrap();
    let mut clocks: Vec<(MediaKind, i64)> = Vec::new();
    // Per line: a date minus its index times the unit's step is the line's offset on the timeline; what
    // matters is how it moves between the start and the end, which does not depend on the unit each began at.
    // The index follows the dates, so that a unit a loaded machine lost is a hole and not a move.
    let (mut video, mut audio): (Vec<i64>, Vec<i64>) = (Vec::new(), Vec::new());
    let mut at: [Option<(i64, i64)>; 2] = [None, None];
    let mut offset = |line: usize, date: i64, step: i64| {
        let index = at[line].map_or(0, |(index, last)| index + ((date - last + step / 2) / step).max(1));
        at[line] = Some((index, date));
        date - index * step
    };
    while video.len() < 240 || audio.len() < 480 {
        let Ok(Some(event)) = tokio::time::timeout(WAIT, sub.recv()).await.map(Result::ok) else { break };
        match event {
            Event::Tracks(list) => clocks = list.iter().map(|t| (t.kind, i64::from(t.clock_rate))).collect(),
            Event::Frame { track, frame } => match clocks.get(track) {
                Some((MediaKind::Video, rate)) => video.push(offset(0, frame.pts * 1000 / rate, 40)),
                Some((MediaKind::Audio, rate)) => audio.push(offset(1, frame.pts * 1000 / rate, 20)),
                _ => {}
            },
            _ => {}
        }
    }
    assert!(video.len() >= 200 && audio.len() >= 400, "{} pictures, {} sounds", video.len(), audio.len());
    let mean = |v: &[i64]| v.iter().sum::<i64>() / i64::try_from(v.len()).unwrap();
    let moved = |v: &[i64]| mean(&v[v.len() - 10..]) - mean(&v[..5]);
    let gap = moved(&video) - moved(&audio);
    // The lower bound leaves room for a loaded machine, where the camera sends in bursts and the reports
    // (one per second of wall time) come late in its media time: 153 ms was seen with thirty compilers running;
    // arrival alone gives 0, so 100 still tells the two apart.
    assert!((100..=400).contains(&gap), "sound moved {gap} ms ahead of the picture (300 sent; 0 by arrival)");
}
