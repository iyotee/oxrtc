//! The Rust fake camera against a client written for real cameras: go2rtc
//! 1.9.15 dials `tapo://` and `vigi://` sources on it, and FFmpeg reads what
//! go2rtc serves - so a fake go2rtc accepts is a fake that speaks the
//! wire. Then this crate's own session reads the same fake and must get the
//! canned MPEG-TS back, byte for byte. Skipped when go2rtc or FFmpeg is
//! absent (a failure where `OXRTC_NO_SKIP` is set, as in CI).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
#![cfg(feature = "fake")]

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{Go2rtc, Tools, decodes, probe_video, try_probe_video};
use oxrtc_core::SourceError;
use oxrtc_tplink::fake::{FakeCamera, FakeConfig};
use oxrtc_tplink::{Brand, SessionConfig, Subtype, open};

const CLOUD_PASSWORD: &str = "Tapo-secret1";
const VIGI_PASSWORD: &str = "Vigi,pass:w0rd";
const VIDEO: &str = "h264,320,240";

/// A fake camera that serves `media` quickly, and what go2rtc needs to play it forever.
fn quick(mut config: FakeConfig) -> FakeConfig {
    config.part_interval = Duration::from_millis(20);
    config.repeat = true;
    config
}

/// go2rtc plays the camera behind `source` (a URL with `{port}`), and the
/// camera saw what go2rtc is meant to have sent.
async fn go2rtc_plays(tools: &Tools, config: FakeConfig, source: &str) -> (FakeCamera, Go2rtc) {
    let camera = FakeCamera::start(quick(config)).await.unwrap();
    let go2rtc = Go2rtc::start(tools, &source.replace("{port}", &camera.port().to_string())).await;
    let url = go2rtc.rtsp_url();
    assert_eq!(probe_video(tools, &url).await, VIDEO, "go2rtc's log:\n{}", go2rtc.log());
    assert!(decodes(tools, &url, 30).await, "go2rtc's log:\n{}", go2rtc.log());
    let stats = camera.stats();
    assert!(stats.sessions.load(Ordering::SeqCst) >= 1);
    assert_eq!(stats.rejected.load(Ordering::SeqCst), 0);
    (camera, go2rtc)
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_plays_a_tapo_with_the_cloud_password() {
    let Some(tools) = Tools::find() else { return };
    let media = tools.canned_ts().await;
    let (camera, go2rtc) = go2rtc_plays(
        &tools,
        FakeConfig::tapo(CLOUD_PASSWORD, false, media),
        &format!("tapo://{CLOUD_PASSWORD}@127.0.0.1:{{port}}"),
    )
    .await;
    assert_eq!(camera.stats().targets.lock().unwrap().first().map(String::as_str), Some("/stream"));
    let request = camera.stats().requests.lock().unwrap().first().cloned().unwrap();
    assert!(request.contains("\"channels\":[0]") && request.contains("\"resolutions\":[\"HD\"]"), "{request}");
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_plays_a_tapo_whose_password_is_a_sha256() {
    let Some(tools) = Tools::find() else { return };
    let media = tools.canned_ts().await;
    let source = format!("tapo://{CLOUD_PASSWORD}@127.0.0.1:{{port}}");
    let (_camera, go2rtc) = go2rtc_plays(&tools, FakeConfig::tapo(CLOUD_PASSWORD, true, media), &source).await;
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_plays_a_tapo_with_a_prehashed_password() {
    let Some(tools) = Tools::find() else { return };
    let config = FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await);
    let source = format!("tapo://admin:{}@127.0.0.1:{{port}}", config.digest_password);
    let (_camera, go2rtc) = go2rtc_plays(&tools, config, &source).await;
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_plays_a_vigi_and_its_encoded_password() {
    let Some(tools) = Tools::find() else { return };
    let config = FakeConfig::vigi(VIGI_PASSWORD, tools.canned_ts().await);
    let source = format!("vigi://admin:{}@127.0.0.1:{{port}}", VIGI_PASSWORD.replace(',', "%2C").replace(':', "%3A"));
    let (_camera, go2rtc) = go2rtc_plays(&tools, config, &source).await;
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_sends_the_channel_the_subtype_and_the_hub_child() {
    let Some(tools) = Tools::find() else { return };
    let config = FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await);
    let source = format!("tapo://{CLOUD_PASSWORD}@127.0.0.1:{{port}}?channel=1&subtype=1&deviceId=hub7");
    let (camera, go2rtc) = go2rtc_plays(&tools, config, &source).await;
    assert_eq!(camera.stats().targets.lock().unwrap().first().map(String::as_str), Some("/stream?deviceId=hub7"));
    let request = camera.stats().requests.lock().unwrap().first().cloned().unwrap();
    assert!(request.contains("\"channels\":[1]") && request.contains("\"resolutions\":[\"VGA\"]"), "{request}");
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_follows_a_camera_that_was_never_provisioned() {
    let Some(tools) = Tools::find() else { return };
    let mut config = FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await);
    config.unprovisioned = true;
    let source = format!("tapo://{CLOUD_PASSWORD}@127.0.0.1:{{port}}");
    let (_camera, go2rtc) = go2rtc_plays(&tools, config, &source).await;
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fake_refuses_a_wrong_password_go2rtc_sends() {
    let Some(tools) = Tools::find() else { return };
    let camera =
        FakeCamera::start(quick(FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await))).await.unwrap();
    let go2rtc = Go2rtc::start(&tools, &format!("tapo://not-the-password@127.0.0.1:{}", camera.port())).await;
    assert_ne!(probe_video(&tools, &go2rtc.rtsp_url()).await, VIDEO);
    assert!(camera.stats().rejected.load(Ordering::SeqCst) >= 1);
    assert_eq!(camera.stats().parts.load(Ordering::SeqCst), 0, "a refused client was served media");
    go2rtc.stop().await;
}

/// A session of this crate on `camera`, as `config` says.
fn session_config(camera: &FakeCamera, brand: Brand, username: &str, password: &str) -> SessionConfig {
    let mut config = SessionConfig::new("127.0.0.1", brand, username, password);
    config.port = camera.port();
    config.timeout = Duration::from_secs(10);
    config
}

/// Reads every part of `media` through this crate's session and returns the
/// plain bytes, after checking the session id and the request the camera saw.
async fn read_all(camera: &FakeCamera, config: &SessionConfig, parts: usize) -> Vec<u8> {
    let mut session = open(config).await.expect("open");
    let id = session.start_preview().await.expect("preview");
    assert!(id.starts_with("fake-"), "{id}");
    let mut plain = Vec::new();
    for _ in 0..parts {
        plain.extend(session.read_part().await.expect("a part"));
    }
    assert_eq!(camera.stats().rejected.load(Ordering::SeqCst), 0);
    plain
}

async fn the_session_gets_the_canned_bytes(fake: FakeConfig, config: impl FnOnce(&FakeCamera) -> SessionConfig) {
    let media = fake.media.clone();
    let parts = media.len().div_ceil(fake.part_size);
    let mut fake = fake;
    fake.part_interval = Duration::from_millis(1);
    let camera = FakeCamera::start(fake).await.unwrap();
    let config = config(&camera);
    assert_eq!(
        read_all(&camera, &config, parts).await,
        media,
        "the decrypted parts differ from what the camera encrypted"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_reads_what_go2rtc_reads_whatever_the_form_of_the_password() {
    let Some(tools) = Tools::find() else { return };
    let media = tools.canned_ts().await;
    for sha256 in [false, true] {
        let fake = FakeConfig::tapo(CLOUD_PASSWORD, sha256, media.clone());
        the_session_gets_the_canned_bytes(fake, |camera| session_config(camera, Brand::Tapo, CLOUD_PASSWORD, "")).await;
    }
    let fake = FakeConfig::tapo(CLOUD_PASSWORD, false, media.clone());
    let hash = fake.digest_password.clone();
    the_session_gets_the_canned_bytes(fake, |camera| session_config(camera, Brand::Tapo, "admin", &hash)).await;
    let fake = FakeConfig::vigi(VIGI_PASSWORD, media.clone());
    the_session_gets_the_canned_bytes(fake, |camera| session_config(camera, Brand::Vigi, "admin", VIGI_PASSWORD)).await;
    let mut fake = FakeConfig::tapo(CLOUD_PASSWORD, false, media);
    fake.unprovisioned = true;
    the_session_gets_the_canned_bytes(fake, |camera| session_config(camera, Brand::Tapo, CLOUD_PASSWORD, "")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_sends_the_channel_the_subtype_and_the_hub_child() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await)).await.unwrap();
    let mut config = session_config(&camera, Brand::Tapo, CLOUD_PASSWORD, "");
    config.channel = 1;
    config.subtype = Subtype::Vga;
    config.device_id = Some("hub7".into());
    let mut session = open(&config).await.unwrap();
    session.start_preview().await.unwrap();
    assert_eq!(camera.stats().targets.lock().unwrap().first().map(String::as_str), Some("/stream?deviceId=hub7"));
    let request = camera.stats().requests.lock().unwrap().first().cloned().unwrap();
    assert!(request.contains("\"channels\":[1]") && request.contains("\"resolutions\":[\"VGA\"]"), "{request}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_with_a_wrong_password_is_an_auth_error_and_gets_no_media() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await)).await.unwrap();
    let config = session_config(&camera, Brand::Tapo, "not-the-password", "");
    let error = open(&config).await.err().expect("a wrong password");
    assert!(matches!(error, SourceError::Auth), "{error:?}");
    assert_eq!(camera.stats().rejected.load(Ordering::SeqCst), 1);
    assert_eq!(camera.stats().parts.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_pad_is_a_protocol_error_here_and_what_it_is_to_go2rtc_is_logged() {
    let Some(tools) = Tools::find() else { return };
    // A part shorter than its claimed pad: go2rtc's unchecked `b[:n-padSize]`.
    let mut fake = quick(FakeConfig::tapo(CLOUD_PASSWORD, false, tools.canned_ts().await));
    fake.part_size = 100;
    fake.bad_pad = Some((0, 255));
    let camera = FakeCamera::start(fake).await.unwrap();
    let config = session_config(&camera, Brand::Tapo, CLOUD_PASSWORD, "");
    let mut session = open(&config).await.unwrap();
    session.start_preview().await.unwrap();
    let error = session.read_part().await.expect_err("a pad of 255 on 112 bytes");
    assert!(matches!(error, SourceError::Protocol(_)), "{error:?}");

    let go2rtc = Go2rtc::start(&tools, &format!("tapo://{CLOUD_PASSWORD}@127.0.0.1:{}", camera.port())).await;
    // Whatever go2rtc makes of it is logged, a stream that never starts included.
    let seen = try_probe_video(&tools, &go2rtc.rtsp_url()).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut go2rtc = go2rtc;
    let exited = go2rtc.child.try_wait().unwrap();
    eprintln!("go2rtc after a pad of 255 on a 112-byte part: exited = {exited:?}, ffprobe saw {seen:?}");
    eprintln!("go2rtc log tail:\n{}", go2rtc.log().lines().rev().take(12).collect::<Vec<_>>().join("\n"));
    go2rtc.stop().await;
}
