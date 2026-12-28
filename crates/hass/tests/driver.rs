//! The `hass` scheme through a real hub, against the stand-in Home Assistant.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_core::{ConsumerTag, Drivers, Hub, Limits, Secret, SourceState, Stream, Want};
use oxrtc_hass::driver::HassFactory;
use oxrtc_hass::fake::{FakeConfig, FakeHa};
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::{Instance, Settings};
use oxrtc_hass::token::TokenSource;

fn hub(url: &str, token: &str) -> Arc<Hub> {
    hub_with(url, token, Limits::default().auth_backoff_initial)
}

fn hub_with(url: &str, token: &str, auth_backoff: Duration) -> Arc<Hub> {
    let settings = Settings {
        instance: Some(Instance { url: url.to_owned(), token: TokenSource::from(Secret::new(token)) }),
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
            auth_backoff_initial: auth_backoff,
            auth_backoff_max: auth_backoff,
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
async fn a_source_logs_in_asks_the_capabilities_and_says_it_has_no_webrtc_client_when_the_build_has_none() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let hub = hub(&ha.url(), ha.token());
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let error = failure_of(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("no WebRTC client"), "{error}");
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
    let a = hub.upsert("a", &["hass:camera.front_door"]).unwrap(); // no WebRTC client in this build
    let b = hub.upsert("b", &["hass:camera.garage"]).unwrap();
    let (ea, eb) = tokio::join!(failure_of(&a, Duration::from_secs(10)), failure_of(&b, Duration::from_secs(10)));
    assert!(ea.contains("no WebRTC client") && eb.contains("no stream mode"), "{ea} | {eb}");
    assert_eq!(ha.connections(), 1);
}

#[tokio::test]
async fn a_refused_token_stops_after_three_wrong_logins_even_on_a_fast_backoff() {
    // Home Assistant's own ban: five wrong logins from one address.
    let ha = FakeHa::start(FakeConfig { ban_after: Some(5), ..FakeConfig::default() }).await.unwrap();
    let hub = hub_with(&ha.url(), "wrong-token", Duration::from_millis(50));
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    // A viewer stays: the source keeps asking on its backoff for as long as there is demand.
    let viewer = stream.clone();
    let demand = tokio::spawn(async move {
        let _sub = viewer.subscribe(&Want::all(), ConsumerTag::new("t")).await;
        std::future::pending::<()>().await;
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    let state = format!("{:?}", stream.snapshot().sources[0].state);
    assert!(state.contains("authentication refused"), "{state}");
    demand.abort();
    let (ok, bad) = ha.logins();
    assert_eq!((ok, bad), (0, 3), "forty attempts of the backoff, three logins");
    assert_eq!(ha.refused_banned(), 0, "the address is not banned");
}
