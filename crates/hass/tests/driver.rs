//! The `hass` scheme through a real hub, against the stand-in Home Assistant.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_core::{ConsumerTag, Drivers, Hub, Limits, Secret, SourceState, Stream, Want};
use oxrtc_hass::driver::HassFactory;
use oxrtc_hass::fake::{FakeConfig, FakeHa};
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::{Instance, Settings};

fn hub(url: &str, token: &str) -> Arc<Hub> {
    let settings = Settings {
        instance: Some(Instance { url: url.to_owned(), token: Secret::new(token) }),
        connect_timeout: Duration::from_secs(3),
        command_timeout: Duration::from_secs(3),
        ..Settings::default()
    };
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(HassFactory::new(Pool::new(settings))));
    Hub::new(
        drivers,
        Limits {
            probe_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(10),
            stall_timeout: Duration::from_secs(10),
            idle_grace: Duration::from_millis(100),
            backoff_initial: Duration::from_millis(200),
            backoff_max: Duration::from_secs(1),
            ..Limits::default()
        },
    )
}

/// What the source's state says once it has failed or is retrying.
async fn failure_of(stream: &Arc<Stream>, within: Duration) -> String {
    let demanded = stream.clone();
    let demand = tokio::spawn(async move {
        let _sub = demanded.subscribe(&Want::all(), ConsumerTag::new("t")).await;
        std::future::pending::<()>().await;
    });
    let deadline = Instant::now() + within;
    let error = loop {
        match stream.snapshot().sources[0].state.clone() {
            SourceState::Retrying { error, .. } | SourceState::Failed { error } => break error,
            other => assert!(Instant::now() < deadline, "still {other:?} after {within:?}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    demand.abort();
    error
}

#[tokio::test]
async fn a_source_logs_in_asks_the_capabilities_and_says_it_has_no_mode_yet() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let hub = hub(&ha.url(), ha.token());
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("no stream mode yet"), "{error}");
    assert_eq!(ha.logins(), (1, 0));
    assert_eq!(ha.commands("camera/capabilities"), 1);
}

#[tokio::test]
async fn a_camera_is_found_by_its_name_through_the_listing() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let hub = hub(&ha.url(), ha.token());
    let stream = hub.upsert("g", &["hass:garage"]).unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("no stream mode yet"), "{error}");
    assert_eq!(ha.commands("subscribe_entities"), 1);
    assert_eq!(ha.commands("camera/capabilities"), 1);
}

#[tokio::test]
async fn an_unknown_camera_is_declined_and_a_wrong_token_is_one_attempt_not_a_storm() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let ok = hub(&ha.url(), ha.token());
    let stream = ok.upsert("ghost", &["hass:camera.ghost"]).unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("declined") || error.contains("not found"), "{error}");

    let bad = hub(&ha.url(), "wrong-token");
    let stream = bad.upsert("door", &["hass:camera.front_door"]).unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("authentication refused"), "{error}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(ha.logins().1, 1, "the slow authentication backoff: one wrong login in three seconds");
}

#[tokio::test]
async fn the_sources_of_one_instance_share_its_connection() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let hub = hub(&ha.url(), ha.token());
    let a = hub.upsert("a", &["hass:camera.front_door"]).unwrap();
    let b = hub.upsert("b", &["hass:camera.garage"]).unwrap();
    let (ea, eb) = tokio::join!(failure_of(&a, Duration::from_secs(10)), failure_of(&b, Duration::from_secs(10)));
    assert!(ea.contains("no stream mode") && eb.contains("no stream mode"));
    assert_eq!(ha.connections(), 1);
}
