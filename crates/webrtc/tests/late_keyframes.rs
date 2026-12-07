//! A source whose keyframes come late is held for (W8, D70). A camera that
//! sends each keyframe 0.6 s after the picture before it, the pictures behind
//! it in one burst, as the owner's XM cameras do every 6.4 s, makes its
//! viewers' pictures carry the `playout-delay` header extension, up to the
//! half second the owner allows, in both lip-sync modes; a camera whose
//! keyframes come on time carries none (lip sync on) or 0 to 0 (off), as
//! before. On the wire, to a real client.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, Drivers, FactoryCtx, Frame, Hub, Limits, ProducerSink, SourceDriver,
    SourceError, SourceFactory, SourceSpec, SpecError, TrackInfo,
};
use oxrtc_webrtc::{Playout, WebRtcConfig, WebRtcServer};
use str0m::media::MediaKind as RtcKind;

const FRAME: Duration = Duration::from_millis(40);
const GROUP: u32 = 25;

/// 25 pictures a second, a keyframe every second; each keyframe held up by
/// `stall` (the pictures behind it delivered at once).
#[derive(Clone)]
struct Camera {
    stall: Duration,
}

impl SourceDriver for Camera {
    fn declared(&self) -> Option<oxrtc_core::Declared> {
        None
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        _cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let (params, video) = synthetic_h264();
            let refuse = |e: oxrtc_core::PublishError| SourceError::Refused(e.to_string());
            sink.set_tracks(vec![TrackInfo::video(Codec::H264).with_params(params)]).map_err(refuse)?;
            let key_data = video.iter().find(|f| f.keyframe).unwrap().data.clone();
            let delta_data = video.iter().find(|f| !f.keyframe).unwrap().data.clone();
            let start = tokio::time::Instant::now();
            let mut backlog = start;
            for n in 0u32.. {
                let key = n % GROUP == 0;
                if key && n > 0 {
                    backlog = start + FRAME * n + self.stall;
                }
                tokio::time::sleep_until((start + FRAME * n).max(backlog)).await;
                let data = if key { key_data.clone() } else { delta_data.clone() };
                sink.publish(Frame::new(0, i64::from(n) * 3600, key, data)).map_err(refuse)?;
            }
            Ok(())
        })
    }
}

/// The camera's pictures encoded again, as a transcode of it is: its own
/// keyframes are on time whatever the camera's are (a camera's late keyframe
/// is rarely a keyframe of the encode), and it says whose pictures it makes.
struct Encode;

impl SourceDriver for Encode {
    fn remakes(&self) -> Option<&str> {
        Some("cam")
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Arc::new(Camera { stall: Duration::ZERO }).run(sink, cancel)
    }
}

struct Cameras(Camera);

impl SourceFactory for Cameras {
    fn schemes(&self) -> &[&'static str] {
        &["cam", "encode"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        if spec.expose().starts_with("encode") {
            return Ok(Arc::new(Encode));
        }
        Ok(Arc::new(self.0.clone()))
    }
}

/// A browser's offer: Chromium offers `playout-delay` on its video line.
fn offering_playout_delay() -> str0m::RtcConfig {
    browser(false).set_extension(5, str0m::rtp::Extension::PlayoutDelay)
}

/// The playout delays the pictures of a session carry, from its fourth
/// second to its seventh: the camera's keyframes have been seen by then.
async fn delays(stall: Duration, playout: Playout) -> Vec<Option<(u64, u64)>> {
    delays_of("cam", stall, playout).await
}

/// [`delays`] of a session that watches `watched`: the camera, or the stream
/// made from it, the camera held open as a recorder holds it.
async fn delays_of(watched: &str, stall: Duration, playout: Playout) -> Vec<Option<(u64, u64)>> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(Cameras(Camera { stall })));
    let hub = Hub::new(drivers, Limits::default());
    let camera = hub.upsert("cam", &["cam:one"]).unwrap();
    let encoded = hub.upsert("encoded", &["encode:cam"]).unwrap();
    let _recorder = camera.preload(&oxrtc_core::want::Want::all()).await.unwrap();
    let stream = if watched == "cam" { camera } else { encoded };
    let config = WebRtcConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        answer_timeout: WAIT,
        playout,
        ..WebRtcConfig::default()
    };
    let server = WebRtcServer::bind(config, CancellationToken::new()).await.unwrap();
    let mut client = connect(&server, stream, offering_playout_delay()).await.unwrap();
    let begun = tokio::time::Instant::now();
    let mut seen = Vec::new();
    while begun.elapsed() < Duration::from_secs(7) {
        let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(2), client.events.recv()).await else { break };
        if let ClientEvent::Media { kind: RtcKind::Video, playout_delay, .. } = event
            && begun.elapsed() > Duration::from_secs(4)
        {
            seen.push(playout_delay);
        }
    }
    assert!(seen.len() >= 20, "{} pictures", seen.len());
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_with_late_keyframes_is_held_for_up_to_half_a_second_with_lip_sync_on() {
    let seen = delays(Duration::from_millis(600), Playout::default()).await;
    let every = seen.iter().all(|d| *d == Some((500, 10_000)));
    assert!(every, "every picture asks for 500 ms at least, the browser's own ceiling: {:?}", &seen[..5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_with_late_keyframes_is_held_for_up_to_half_a_second_in_live_mode() {
    let live = Playout { lip_sync: false, ..Playout::default() };
    let seen = delays(Duration::from_millis(600), live).await;
    assert!(seen.iter().all(|d| *d == Some((500, 500))), "the hold is the whole delay: {:?}", &seen[..5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transcode_is_held_for_the_late_keyframes_of_the_camera_it_encodes() {
    let seen = delays_of("encoded", Duration::from_millis(600), Playout::default()).await;
    assert!(seen.iter().all(|d| *d == Some((500, 10_000))), "the camera's stall, not the encode's: {:?}", &seen[..5]);
    let seen = delays_of("encoded", Duration::ZERO, Playout::default()).await;
    assert!(seen.iter().all(Option::is_none), "an encode of a camera on time carries nothing: {:?}", &seen[..5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_follows_the_stall_below_the_cap() {
    let seen = delays(Duration::from_millis(420), Playout::default()).await;
    assert!(seen.iter().all(|d| *d == Some((400, 10_000))), "a whole 50 ms below the 420: {:?}", &seen[..5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_whose_keyframes_come_on_time_keeps_its_delay_exactly() {
    let seen = delays(Duration::ZERO, Playout::default()).await;
    assert!(seen.iter().all(Option::is_none), "lip sync on: no extension on any picture: {:?}", &seen[..5]);
    let live = Playout { lip_sync: false, ..Playout::default() };
    let seen = delays(Duration::ZERO, live).await;
    assert!(seen.iter().all(|d| *d == Some((0, 0))), "live: 0 to 0 as before: {:?}", &seen[..5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stall_under_the_threshold_is_left_to_the_browser() {
    let seen = delays(Duration::from_millis(250), Playout::default()).await;
    assert!(seen.iter().all(Option::is_none), "250 ms is the browser's own buffer's: {:?}", &seen[..5]);
}
