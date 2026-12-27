use std::time::Duration;

use oxrtc_core::Secret;
use oxrtc_net::Tls;
use serde_json::json;

use super::*;
use crate::fake::{FakeConfig, FakeHa};
use crate::settings::Settings;

fn fast() -> Settings {
    Settings {
        connect_timeout: Duration::from_secs(3),
        command_timeout: Duration::from_secs(2),
        ping_every: Duration::from_secs(30),
        pong_within: Duration::from_secs(10),
        ..Settings::default()
    }
}

async fn login(fake: &FakeHa, settings: &Settings) -> Result<Client, HassError> {
    crate::ws::connect(&fake.ws_url(), &Secret::new(fake.token()), true, settings, &Tls::new(Vec::new())).await
}

async fn fake() -> FakeHa {
    FakeHa::start(FakeConfig::default()).await.unwrap()
}

async fn wait_dead(client: &Client) {
    for _ in 0..100 {
        if !client.is_alive() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the connection is still alive");
}

#[tokio::test]
async fn login_then_a_command() {
    let ha = fake().await;
    let client = login(&ha, &fast()).await.unwrap();
    assert_eq!(client.version(), Some("2026.11.3"));
    let answer = client.call("camera/capabilities", json!({"entity_id":"camera.front_door"})).await.unwrap();
    assert_eq!(answer.id, 1);
    assert_eq!(answer.result, json!({"frontend_stream_types":["hls","web_rtc"]}));
    let second = client.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await.unwrap();
    assert_eq!(second.id, 2, "ids rise from 1");
    assert_eq!(ha.logins(), (1, 0));
}

#[tokio::test]
async fn a_wrong_token_is_auth_invalid_and_costs_exactly_one_attempt() {
    let ha = fake().await;
    let e = crate::ws::connect(&ha.ws_url(), &Secret::new("wrong"), true, &fast(), &Tls::new(Vec::new()))
        .await
        .unwrap_err();
    assert_eq!(e, HassError::AuthInvalid);
    assert_eq!(ha.logins(), (0, 1));
    assert_eq!(ha.connections(), 1);
}

#[tokio::test]
async fn home_assistants_ban_after_wrong_logins_is_a_403_and_is_auth() {
    let ha = FakeHa::start(FakeConfig { ban_after: Some(3), ..FakeConfig::default() }).await.unwrap();
    for _ in 0..3 {
        let e = crate::ws::connect(&ha.ws_url(), &Secret::new("x"), true, &fast(), &Tls::new(Vec::new()))
            .await
            .unwrap_err();
        assert_eq!(e, HassError::AuthInvalid);
    }
    // Even the right token is refused now, before any login: the address is banned.
    let e = login(&ha, &fast()).await.unwrap_err();
    assert_eq!(e, HassError::AuthInvalid);
    assert_eq!((ha.refused_banned(), ha.logins()), (1, (0, 3)));
    ha.lift_ban();
    assert!(login(&ha, &fast()).await.is_ok());
}

#[tokio::test]
async fn a_starting_home_assistant_is_busy_and_an_unknown_camera_is_an_error_of_its_own() {
    let ha = fake().await;
    ha.set_starting(true);
    assert!(matches!(login(&ha, &fast()).await.unwrap_err(), HassError::Busy(_)));
    ha.set_starting(false);
    let client = login(&ha, &fast()).await.unwrap();
    let e = client.call("camera/capabilities", json!({"entity_id":"camera.nope"})).await.unwrap_err();
    assert!(matches!(e, HassError::Command { ref code, .. } if code == "home_assistant_error"), "{e:?}");
    // The connection survives a failed command.
    assert!(client.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await.is_ok());
}

#[tokio::test]
async fn at_most_64_commands_are_in_flight_and_the_65th_is_refused_at_once() {
    let ha = fake().await;
    ha.hold_answers(true);
    let settings = Settings { command_timeout: Duration::from_secs(5), ..fast() };
    let client = login(&ha, &settings).await.unwrap();
    let mut held = Vec::new();
    for _ in 0..MAX_PENDING {
        let c = client.clone();
        held.push(tokio::spawn(
            async move { c.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await },
        ));
    }
    for _ in 0..100 {
        if ha.commands("camera/capabilities") == MAX_PENDING {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let started = std::time::Instant::now();
    let e = client.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await.unwrap_err();
    assert!(matches!(e, HassError::Limit(_)), "{e:?}");
    assert!(started.elapsed() < Duration::from_secs(2), "refused at once, not after the timeout");
    client.close();
    for h in held {
        assert!(h.await.unwrap().is_err());
    }
}

#[tokio::test]
async fn a_flood_of_commands_is_answered_or_refused_never_lost() {
    let ha = fake().await;
    let client = login(&ha, &fast()).await.unwrap();
    let mut all = Vec::new();
    for _ in 0..500 {
        let c = client.clone();
        all.push(tokio::spawn(
            async move { c.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await },
        ));
    }
    let (mut ok, mut refused) = (0, 0);
    for h in all {
        match h.await.unwrap() {
            Ok(_) => ok += 1,
            Err(HassError::Limit(_)) => refused += 1,
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!(ok + refused, 500);
    assert!(ok > 0);
    assert!(client.is_alive());
}

#[tokio::test]
async fn at_most_16_subscriptions_and_unsubscribing_frees_a_slot() {
    let ha = fake().await;
    let client = login(&ha, &fast()).await.unwrap();
    let mut subs = Vec::new();
    for _ in 0..MAX_SUBSCRIPTIONS {
        subs.push(client.subscribe("subscribe_entities", json!({"include":{"domains":["camera"]}})).await.unwrap());
    }
    let e = client.subscribe("subscribe_entities", json!({})).await.unwrap_err();
    assert!(matches!(e, HassError::Limit(_)), "{e:?}");
    client.unsubscribe(subs.remove(0));
    for _ in 0..50 {
        if ha.commands("unsubscribe_events") == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(client.subscribe("subscribe_entities", json!({})).await.is_ok());
}

#[tokio::test]
async fn a_subscription_reads_the_listing_and_a_batched_frame_too() {
    let ha = fake().await;
    ha.set_batch(true);
    let client = login(&ha, &fast()).await.unwrap();
    let mut sub = client.subscribe("subscribe_entities", json!({"include":{"domains":["camera"]}})).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), sub.events.recv()).await.unwrap().unwrap();
    let names: Vec<&String> = event["a"].as_object().unwrap().keys().collect();
    assert_eq!(names.len(), 2, "the light is filtered out: {names:?}");
}

#[tokio::test]
async fn a_slow_answer_is_a_timeout_and_the_slot_is_freed() {
    let ha = fake().await;
    ha.set_delay(Duration::from_millis(600));
    let settings = Settings { command_timeout: Duration::from_millis(150), ..fast() };
    let client = login(&ha, &settings).await.unwrap();
    let e = client.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await.unwrap_err();
    assert_eq!(e, HassError::Timeout(150));
    ha.set_delay(Duration::ZERO);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        client.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await.is_ok(),
        "the late answer is ignored"
    );
}

#[tokio::test]
async fn a_lost_pong_ends_the_connection_and_a_given_pong_keeps_it() {
    let ha = fake().await;
    let settings =
        Settings { ping_every: Duration::from_millis(150), pong_within: Duration::from_millis(300), ..fast() };
    let client = login(&ha, &settings).await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(client.is_alive(), "pongs arrive");
    assert!(ha.commands("ping") >= 2);
    ha.mute_pong(true);
    wait_dead(&client).await;
    assert!(matches!(client.reason(), Some(HassError::Closed(why)) if why.contains("no pong")));
    assert!(matches!(client.call("camera/capabilities", json!({})).await, Err(HassError::Closed(_))));
}

#[tokio::test]
async fn a_message_over_the_cap_ends_the_connection() {
    let ha = fake().await;
    let settings = Settings { max_message: 64 * 1024, ..fast() };
    let client = login(&ha, &settings).await.unwrap();
    ha.oversize_next_answer(200 * 1024);
    let e = client.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await.unwrap_err();
    assert!(matches!(e, HassError::Closed(_)), "{e:?}");
    wait_dead(&client).await;
    assert!(matches!(client.reason(), Some(HassError::TooLarge(65536))), "{:?}", client.reason());
}

#[tokio::test]
async fn a_cut_connection_fails_what_was_waiting() {
    let ha = fake().await;
    ha.hold_answers(true);
    let client = login(&ha, &fast()).await.unwrap();
    let c = client.clone();
    let waiting =
        tokio::spawn(async move { c.call("camera/capabilities", json!({"entity_id":"camera.garage"})).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    ha.cut_connections();
    let e = waiting.await.unwrap().unwrap_err();
    assert!(matches!(e, HassError::Closed(_)), "{e:?}");
    wait_dead(&client).await;
}

#[tokio::test]
async fn nothing_is_logged_or_printed_with_the_token() {
    let ha = fake().await;
    let client = login(&ha, &fast()).await.unwrap();
    assert!(!format!("{client:?}").contains(ha.token()));
}
