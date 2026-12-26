//! A source's own options (D67): `#media=` takes some of a camera's tracks,
//! `#fingerprint=` pins an `rtsps` camera's certificate.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use common::camera::{FakeCamera, Script, demand};
use common::tls::identity;
use oxrtc_core::{Codec, MediaKind, SpecError};
use rustls::crypto::hash::Hash;

const WAIT: Duration = Duration::from_secs(10);

async fn frames(stream: &std::sync::Arc<oxrtc_core::Stream>, at_least: u64) {
    common::wait_state(stream, WAIT, |_| stream.snapshot().sources[0].frames >= at_least).await;
}

fn sha256(der: &[u8]) -> String {
    let hash: &dyn Hash =
        rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256.tls13().unwrap().common.hash_provider;
    hash.hash(der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn setups(camera: &FakeCamera) -> Vec<String> {
    camera.requests().into_iter().filter(|r| r.starts_with("SETUP ")).collect()
}

#[tokio::test]
async fn media_audio_sets_up_the_sound_only_and_the_camera_is_never_asked_for_the_picture() {
    let camera = FakeCamera::start(Script::PlayThenAudioOnly).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#media=audio#timeout=30")]).unwrap();
    let viewer = demand(&stream);
    frames(&stream, 3).await;
    let tracks = stream.snapshot().sources[0].tracks.clone();
    viewer.abort();
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!((tracks[0].kind, tracks[0].codec), (MediaKind::Audio, Codec::Pcma));
    let setups = setups(&camera);
    assert_eq!(setups.len(), 1, "{setups:?}");
    assert!(setups[0].contains("/cam/trackID=0 "), "the sound's track alone: {setups:?}");
}

#[tokio::test]
async fn media_video_sets_up_the_picture_only() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#media=video#timeout=30")]).unwrap();
    let viewer = demand(&stream);
    frames(&stream, 2).await;
    let tracks = stream.snapshot().sources[0].tracks.clone();
    viewer.abort();
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!((tracks[0].kind, tracks[0].codec), (MediaKind::Video, Codec::H264));
    let setups = setups(&camera);
    assert_eq!(setups.len(), 1, "{setups:?}");
    assert!(setups[0].contains("/cam/trackID=1 "), "the picture's track alone: {setups:?}");
}

#[tokio::test]
async fn no_media_option_sets_up_both_as_before() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#media=video,audio#timeout=30")]).unwrap();
    let viewer = demand(&stream);
    frames(&stream, 2).await;
    viewer.abort();
    assert_eq!(setups(&camera).len(), 2);
}

#[tokio::test]
async fn a_bad_media_is_refused_when_the_source_is_set() {
    let hub = common::hub(vec![]);
    for bad in ["rtsp://cam/x#media=", "rtsp://cam/x#media=none", "rtsp://cam/x#media=video#media=audio"] {
        assert!(
            matches!(hub.upsert("cam", &[bad]), Err(oxrtc_core::HubError::Spec { error: SpecError::Invalid(_), .. })),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn a_certificate_pinned_by_its_digest_plays_by_whatever_name_it_holds() {
    let (cert, acceptor) = identity(&["camera.example"]);
    let camera = FakeCamera::start_tls(Script::PlayThenFrames, acceptor).await;
    let hub = common::hub(vec![]);
    let pin = sha256(cert.as_ref());
    let stream = hub.upsert("cam", &[camera.tls_url("", &format!("#fingerprint=sha256:{pin}#timeout=30"))]).unwrap();
    let viewer = demand(&stream);
    frames(&stream, 2).await;
    viewer.abort();
    assert!(camera.requests().iter().any(|r| r.starts_with("DESCRIBE ")));
}

#[tokio::test]
async fn another_certificate_is_refused_before_any_request_and_the_digest_it_sent_is_said() {
    let (cert, acceptor) = identity(&["127.0.0.1"]);
    let camera = FakeCamera::start_tls(Script::PlayThenFrames, acceptor).await;
    let hub = common::hub(vec![]);
    let wrong = "ab".repeat(32);
    let stream = hub
        .upsert("cam", &[camera.tls_url("admin:hunter2@", &format!("#fingerprint=sha256:{wrong}#timeout=30"))])
        .unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, WAIT).await;
    viewer.abort();
    assert!(error.contains("fingerprint"), "{error}");
    assert!(error.contains(&format!("sha256:{}", sha256(cert.as_ref()))), "{error}");
    assert!(!error.contains("hunter2"), "{error}");
    assert!(camera.requests().is_empty(), "nothing was asked of a camera whose certificate is not the pinned one");
}

#[tokio::test]
async fn a_pin_beside_verify_or_insecure_or_on_plain_rtsp_is_refused_when_the_source_is_set() {
    let hub = common::hub(vec![]);
    let digest = "00".repeat(32);
    for bad in [
        format!("rtsps://cam/x#fingerprint=sha256:{digest}#verify"),
        format!("rtsps://cam/x#fingerprint={digest}#insecure"),
        format!("rtsp://cam/x#fingerprint={digest}"),
        "rtsps://cam/x#fingerprint=sha256:1234".to_owned(),
    ] {
        assert!(hub.upsert("cam", &[bad.as_str()]).is_err(), "{bad}");
    }
}
