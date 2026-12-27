use std::time::Duration;

use oxrtc_core::Secret;
use oxrtc_net::Tls;

use super::*;
use crate::fake::{FakeCamera, FakeConfig, FakeHa};
use crate::settings::Settings;

async fn api(ha: &FakeHa) -> HassApi {
    let settings = Settings {
        connect_timeout: Duration::from_secs(3),
        command_timeout: Duration::from_secs(2),
        ..Settings::default()
    };
    let client = crate::ws::connect(&ha.ws_url(), &Secret::new(ha.token()), true, &settings, &Tls::new(Vec::new()))
        .await
        .unwrap();
    HassApi::new(client)
}

#[tokio::test]
async fn ping_and_capabilities() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let api = api(&ha).await;
    assert!(api.ping().await.unwrap() < Duration::from_secs(2));
    let caps = api.capabilities("camera.front_door").await.unwrap();
    assert!(caps.webrtc() && caps.hls());
    let caps = api.capabilities("camera.garage").await.unwrap();
    assert!(!caps.webrtc() && caps.hls());
}

#[tokio::test]
async fn an_unknown_camera_is_not_found() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let e = api(&ha).await.capabilities("camera.ghost").await.unwrap_err();
    assert!(matches!(e, HassError::NotFound(_)), "{e:?}");
}

#[tokio::test]
async fn the_listing_is_cameras_only_and_the_subscription_is_ended() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let api = api(&ha).await;
    let cameras = api.cameras().await.unwrap();
    let ids: Vec<&str> = cameras.iter().map(|c| c.entity_id.as_str()).collect();
    assert_eq!(ids, ["camera.front_door", "camera.garage"]);
    assert_eq!(cameras[0].name.as_deref(), Some("Front door"));
    assert_eq!(cameras[0].state, "idle");
    for _ in 0..50 {
        if ha.commands("unsubscribe_events") == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the listing subscription was left open");
}

#[tokio::test]
async fn a_hundred_cameras_list_through_one_subscription() {
    let cameras =
        (0..100).map(|i| FakeCamera::new(&format!("camera.c{i}"), &format!("Camera {i}"), &["hls"])).collect();
    let ha = FakeHa::start(FakeConfig { cameras, ..FakeConfig::default() }).await.unwrap();
    assert_eq!(api(&ha).await.cameras().await.unwrap().len(), 100);
    assert_eq!(ha.commands("subscribe_entities"), 1);
    assert_eq!(ha.commands("get_states"), 0);
}
