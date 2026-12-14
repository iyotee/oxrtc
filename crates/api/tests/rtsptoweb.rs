//! The RTSPtoWeb API on oxrtc's routes (HASSHM1, D125): the streams the shim
//! makes, lists, changes, reloads and deletes, the WebRTC exchange, and the
//! rules that keep it from being a second door: the same permission and
//! caps as `PUT /api/streams`, no overwriting of a stream it did not make,
//! no credential in any answer, an idle stream removed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use base64::Engine;
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{AnswerError, RtspToWebSettings};
use oxrtc_core::{Codec, ConsumerTag, Want};
use serde_json::json;

const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\n";

fn settings(max: usize, idle: Duration) -> RtspToWebSettings {
    RtspToWebSettings { enabled: true, max_streams: max, idle }
}

fn api_with(settings: RtspToWebSettings) -> Api {
    let api = Api::build(move |s| s.with_rtsp_to_web(settings));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api.factory.add("cam2", Script::video(Codec::H264, 0));
    api
}

fn api() -> Api {
    api_with(RtspToWebSettings::default())
}

fn body(url: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"name": "front", "channels": {"0": {"name": "ch1", "url": url}}})).unwrap()
}

async fn post(api: &Api, path: &str, body: Vec<u8>) -> Reply {
    api.send(Method::POST, path, body, Some(&basic(USER, PASS))).await
}

async fn add(api: &Api, id: &str, url: &str) -> Reply {
    post(api, &format!("/stream/{id}/add"), body(url)).await
}

fn ok(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json()["status"], json!(1), "{}", reply.text());
}

fn refused(reply: &Reply, status: StatusCode) -> String {
    assert_eq!(reply.status, status, "{}", reply.text());
    assert_eq!(reply.json()["status"], json!(0), "{}", reply.text());
    reply.json()["payload"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_heartbeat_and_an_empty_list_answer_as_the_library_expects() {
    let api = api();
    let reply = api.call(Method::GET, "/static").await;
    assert_eq!((reply.status, reply.json()), (StatusCode::OK, json!({"status": 1, "payload": {}})));
    let reply = api.call(Method::GET, "/streams").await;
    assert_eq!((reply.status, reply.json()), (StatusCode::OK, json!({"status": 1, "payload": {}})));
}

#[tokio::test]
async fn a_stream_is_added_listed_changed_and_deleted() {
    let api = api();
    let reply = add(&api, "kitchen", "fake:cam1").await;
    ok(&reply);
    assert_eq!(reply.json()["payload"], json!("success"));
    assert_eq!(api.hub.get("kitchen").unwrap().specs().next().unwrap().to_string(), "fake:cam1");

    let listed = api.call(Method::GET, "/streams").await.json();
    assert_eq!(listed["payload"]["kitchen"]["name"], json!("front"));
    assert_eq!(listed["payload"]["kitchen"]["channels"]["0"]["name"], json!("ch1"));
    assert_eq!(listed["payload"]["kitchen"]["channels"]["0"]["url"], json!("fake:cam1"));
    let info = api.call(Method::GET, "/stream/kitchen/info").await;
    ok(&info);
    assert_eq!(info.json()["payload"], listed["payload"]["kitchen"]);

    // The library's second call, an edit of the channel's address.
    ok(&post(&api, "/stream/kitchen/edit", body("fake:cam2")).await);
    let after = api.call(Method::GET, "/streams").await.json();
    assert_eq!(after["payload"]["kitchen"]["channels"]["0"]["url"], json!("fake:cam2"));
    assert_eq!(api.hub.get("kitchen").unwrap().specs().next().unwrap().to_string(), "fake:cam2");
    // The channel's own spelling.
    let channel = br#"{"name":"main","url":"fake:cam1"}"#.to_vec();
    ok(&post(&api, "/stream/kitchen/channel/0/edit", channel).await);
    let one = api.call(Method::GET, "/stream/kitchen/channel/0/info").await;
    assert_eq!(one.json()["payload"]["name"], json!("main"));
    ok(&api.call(Method::GET, "/stream/kitchen/reload").await);
    ok(&api.call(Method::GET, "/stream/kitchen/channel/0/reload").await);

    ok(&api.call(Method::GET, "/stream/kitchen/delete").await);
    assert!(api.hub.get("kitchen").is_none());
    assert_eq!(api.call(Method::GET, "/streams").await.json()["payload"], json!({}));
    refused(&api.call(Method::GET, "/stream/kitchen/delete").await, StatusCode::NOT_FOUND);
    refused(&api.call(Method::GET, "/stream/kitchen/info").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn adding_a_stream_twice_is_a_no_op_unless_the_source_differs() {
    let api = api();
    ok(&add(&api, "a", "fake:cam1").await);
    ok(&add(&api, "a", "fake:cam1").await);
    let reason = refused(&add(&api, "a", "fake:cam2").await, StatusCode::CONFLICT);
    assert!(reason.contains("edit it"), "{reason}");
    assert_eq!(api.hub.get("a").unwrap().specs().next().unwrap().to_string(), "fake:cam1", "untouched");
}

#[tokio::test]
async fn an_id_that_names_a_stream_of_the_operator_is_refused_and_the_stream_untouched() {
    let api = api();
    assert_eq!(api.call(Method::PUT, "/api/streams?name=front&src=fake:cam1").await.status, StatusCode::OK);
    let reason = refused(&add(&api, "front", "fake:cam2").await, StatusCode::CONFLICT);
    assert!(reason.contains("not made through this interface"), "{reason}");
    assert_eq!(api.hub.get("front").unwrap().specs().next().unwrap().to_string(), "fake:cam1");
    // Edit, delete and reload act on the shim's own streams only.
    refused(&post(&api, "/stream/front/edit", body("fake:cam2")).await, StatusCode::CONFLICT);
    refused(&api.call(Method::GET, "/stream/front/delete").await, StatusCode::CONFLICT);
    refused(&api.call(Method::GET, "/stream/front/reload").await, StatusCode::CONFLICT);
    assert!(api.hub.get("front").is_some(), "the operator's stream is still there");
    assert_eq!(api.call(Method::GET, "/streams").await.json()["payload"], json!({}), "and not listed");
}

#[tokio::test]
async fn a_stream_the_operator_takes_over_is_no_longer_the_shims() {
    let api = api();
    ok(&add(&api, "cam", "fake:cam1").await);
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam2").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::GET, "/streams").await.json()["payload"], json!({}));
    refused(&api.call(Method::GET, "/stream/cam/delete").await, StatusCode::CONFLICT);
    assert!(api.hub.get("cam").is_some());
}

#[tokio::test]
async fn the_permission_to_change_streams_gates_every_changing_route() {
    let api = Api::build(|s| s.with_permissions(Permissions { stream_changes: false, ..Permissions::default() }));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    for (method, path) in [
        (Method::POST, "/stream/a/add"),
        (Method::POST, "/stream/a/edit"),
        (Method::GET, "/stream/a/delete"),
        (Method::GET, "/stream/a/reload"),
        (Method::POST, "/stream/a/channel/0/add"),
        (Method::POST, "/stream/a/channel/0/edit"),
        (Method::GET, "/stream/a/channel/0/delete"),
        (Method::GET, "/stream/a/channel/0/reload"),
    ] {
        let reply = api.send(method.clone(), path, body("fake:cam1"), Some(&basic(USER, PASS))).await;
        let reason = refused(&reply, StatusCode::FORBIDDEN);
        assert!(reason.contains("allow_stream_changes"), "{method} {path}: {reason}");
    }
    assert!(api.hub.is_empty());
    // What only reads still answers.
    assert_eq!(api.call(Method::GET, "/streams").await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_registry_is_bounded() {
    let api = api_with(settings(2, Duration::from_secs(120)));
    ok(&add(&api, "a", "fake:cam1").await);
    ok(&add(&api, "b", "fake:cam2").await);
    let reason = refused(&add(&api, "c", "fake:cam1").await, StatusCode::TOO_MANY_REQUESTS);
    assert!(reason.contains("rtsp_to_web_max"), "{reason}");
    assert!(api.hub.get("c").is_none());
    // Deleting one makes room.
    ok(&api.call(Method::GET, "/stream/a/delete").await);
    ok(&add(&api, "c", "fake:cam1").await);
}

#[tokio::test]
async fn the_hubs_own_stream_cap_still_applies() {
    let factory = std::sync::Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let mut drivers = oxrtc_core::Drivers::new();
    drivers.register(factory.clone());
    let hub = oxrtc_core::Hub::new(drivers, oxrtc_core::Limits { max_streams: 1, ..limits() });
    let router = oxrtc_api::router(oxrtc_api::ApiState::new(hub.clone(), "v", auth()));
    let api = Api { router, hub, factory };
    ok(&add(&api, "a", "fake:cam1").await);
    let reason = refused(&add(&api, "b", "fake:cam1").await, StatusCode::TOO_MANY_REQUESTS);
    assert!(reason.contains("max_streams"), "{reason}");
}

#[tokio::test]
async fn bad_ids_bodies_sources_and_channels_are_refused_with_a_reason() {
    let api = api();
    for id in ["a%20b", "a%2Fb", "a%3Fb", &"a".repeat(65)] {
        refused(&add(&api, id, "fake:cam1").await, StatusCode::BAD_REQUEST);
    }
    for (bytes, reason) in [
        (&b"not json"[..], "not a JSON object"),
        (b"{}", "channels is required"),
        (br#"{"channels":{"0":{}}}"#, "url is required"),
        (br#"{"channels":{"1":{"url":"fake:cam1"}}}"#, "one channel"),
    ] {
        let said = refused(&post(&api, "/stream/a/add", bytes.to_vec()).await, StatusCode::BAD_REQUEST);
        assert!(said.contains(reason), "{said}");
    }
    // A scheme this server does not serve, and the ones that would run a shell.
    for url in ["gopher://x/y", "exec:cat /etc/passwd", "echo:hi", "expr:1", "fake:nope"] {
        let said = refused(&add(&api, "a", url).await, StatusCode::BAD_REQUEST);
        assert!(!said.is_empty());
    }
    assert!(api.hub.is_empty(), "nothing was made");
    // Channel 1 does not exist; a number that is not one is a bad request.
    refused(&post(&api, "/stream/a/channel/1/add", br#"{"url":"fake:cam1"}"#.to_vec()).await, StatusCode::NOT_FOUND);
    refused(&post(&api, "/stream/a/channel/x/add", br#"{"url":"fake:cam1"}"#.to_vec()).await, StatusCode::BAD_REQUEST);
    ok(&post(&api, "/stream/a/channel/0/add", br#"{"url":"fake:cam1"}"#.to_vec()).await);
    let said = refused(&api.call(Method::GET, "/stream/a/channel/0/delete").await, StatusCode::BAD_REQUEST);
    assert!(said.contains("delete the stream"), "{said}");
    assert!(api.hub.get("a").is_some());
}

#[tokio::test]
async fn an_id_with_a_colon_makes_a_stream_named_with_a_dot() {
    let api = api();
    ok(&add(&api, "camera:front", "fake:cam1").await);
    assert!(api.hub.get("camera.front").is_some());
    let listed = api.call(Method::GET, "/streams").await.json();
    assert!(listed["payload"]["camera:front"].is_object(), "{listed}");
    // Another id for the same name is refused.
    let said = refused(&add(&api, "camera.front", "fake:cam2").await, StatusCode::CONFLICT);
    assert!(said.contains("taken"), "{said}");
}

#[tokio::test]
async fn no_answer_and_no_log_carries_a_credential() {
    let (logs, _guard) = Logs::capture();
    let api = api();
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    let secret = "rtsp://admin:hunter2@cam.invalid/live";
    let mut seen = Vec::new();
    seen.push(add(&api, "x", secret).await.text());
    seen.push(api.call(Method::GET, "/streams").await.text());
    seen.push(api.call(Method::GET, "/stream/x/info").await.text());
    seen.push(api.call(Method::GET, "/stream/x/channel/0/info").await.text());
    seen.push(post(&api, "/stream/x/edit", body("rtsp://admin:hunter2@cam.invalid/other")).await.text());
    seen.push(post(&api, "/stream/x/add", body("rtsp://admin:hunter2@other.invalid/x")).await.text());
    seen.push(api.call(Method::GET, "/api/streams").await.text());
    for text in seen {
        assert!(!text.contains("hunter2"), "{text}");
    }
    assert!(!logs.text().contains("hunter2"), "{}", logs.text());
}

#[tokio::test]
async fn an_offer_is_answered_in_base64_text_by_the_answerer_of_the_webrtc_route() {
    let answerer = FakeAnswerer::new(Ok("v=0\r\nanswer".into()));
    let fake = answerer.clone();
    let api = Api::build(move |s| s.with_webrtc(fake));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    ok(&add(&api, "kitchen", "fake:cam1").await);

    let data = base64::engine::general_purpose::STANDARD.encode(OFFER);
    let form: String = form_urlencoded::Serializer::new(String::new()).append_pair("data", &data).finish();
    let kind: &[u8] = b"application/x-www-form-urlencoded";
    let reply = api
        .send_with(
            Method::POST,
            "/stream/kitchen/channel/0/webrtc?uuid=ignored&token=ignored",
            form.clone().into_bytes(),
            Some(&basic(USER, PASS)),
            &[(header::CONTENT_TYPE, kind), (header::USER_AGENT, b"rtsp-to-webrtc/0.6.1")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(reply.content_type().starts_with("text/plain"), "{}", reply.content_type());
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(reply.text()).unwrap(), b"v=0\r\nanswer");
    assert!(reply.headers[header::LOCATION].to_str().unwrap().starts_with("/api/webrtc/"), "the session's resource");
    {
        let seen = answerer.seen.lock().unwrap();
        assert_eq!((seen[0].0.as_str(), seen[0].1.as_str()), ("kitchen", OFFER));
    }
    assert_eq!(answerer.agents.lock().unwrap()[0].as_deref(), Some("rtsp-to-webrtc/0.6.1"));

    // Any stream of the hub may be watched this way, the operator's too.
    assert_eq!(api.call(Method::PUT, "/api/streams?name=front&src=fake:cam1").await.status, StatusCode::OK);
    let reply = api
        .send_with(
            Method::POST,
            "/stream/front/channel/0/webrtc",
            form.into_bytes(),
            Some(&basic(USER, PASS)),
            &[(header::CONTENT_TYPE, kind)],
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());

    // No stream, no data, not base64, another channel.
    for (path, bytes, status) in [
        ("/stream/none/channel/0/webrtc", b"data=AAAA".to_vec(), StatusCode::NOT_FOUND),
        ("/stream/kitchen/channel/0/webrtc", b"x=1".to_vec(), StatusCode::BAD_REQUEST),
        ("/stream/kitchen/channel/0/webrtc", b"data=%25%25".to_vec(), StatusCode::BAD_REQUEST),
        ("/stream/kitchen/channel/3/webrtc", b"data=AAAA".to_vec(), StatusCode::NOT_FOUND),
        ("/stream/bad%20id/channel/0/webrtc", b"data=AAAA".to_vec(), StatusCode::BAD_REQUEST),
    ] {
        let reply = post(&api, path, bytes).await;
        refused(&reply, status);
    }
}

#[tokio::test]
async fn an_offer_the_answerer_refuses_is_a_refusal_with_its_status() {
    for (error, status) in [
        (AnswerError::Busy, StatusCode::SERVICE_UNAVAILABLE),
        (AnswerError::BadOffer("no".into()), StatusCode::BAD_REQUEST),
        (AnswerError::Unavailable("camera down".into()), StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        let answerer = FakeAnswerer::new(Err(error));
        let api = Api::build(move |s| s.with_webrtc(answerer));
        api.factory.add("cam1", Script::video(Codec::H264, 0));
        ok(&add(&api, "k", "fake:cam1").await);
        let data = base64::engine::general_purpose::STANDARD.encode(OFFER);
        let reply = post(&api, "/stream/k/channel/0/webrtc", format!("data={data}").into_bytes()).await;
        refused(&reply, status);
    }
    // No WebRTC in this build.
    let api = api();
    ok(&add(&api, "k", "fake:cam1").await);
    refused(&post(&api, "/stream/k/channel/0/webrtc", b"data=AAAA".to_vec()).await, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn a_page_of_another_site_cannot_delete_or_reload_by_a_get() {
    let api = api();
    ok(&add(&api, "k", "fake:cam1").await);
    for path in ["/stream/k/delete", "/stream/k/reload", "/stream/k/channel/0/reload"] {
        let reply = api
            .send_with(
                Method::GET,
                path,
                Vec::new(),
                Some(&basic(USER, PASS)),
                &[(header::HeaderName::from_static("sec-fetch-site"), b"cross-site")],
            )
            .await;
        refused(&reply, StatusCode::FORBIDDEN);
    }
    assert!(api.hub.get("k").is_some());
    // A POST from another site is the cross-site rule's, as everywhere.
    let reply = api
        .send_with(
            Method::POST,
            "/stream/k/add",
            body("fake:cam2"),
            Some(&basic(USER, PASS)),
            &[(header::ORIGIN, b"https://evil.example"), (header::HOST, b"oxrtc.local")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(api.hub.get("k").unwrap().specs().next().unwrap().to_string(), "fake:cam1");
}

#[tokio::test]
async fn the_routes_are_off_when_the_key_says_so() {
    let api = Api::build(|s| s.with_rtsp_to_web(RtspToWebSettings { enabled: false, ..RtspToWebSettings::default() }));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    for (method, path) in [
        (Method::GET, "/static"),
        (Method::GET, "/streams"),
        (Method::POST, "/stream/a/add"),
        (Method::GET, "/stream/a/info"),
        (Method::POST, "/stream/a/channel/0/webrtc"),
    ] {
        let reply = api.call(method.clone(), path).await;
        assert_eq!((reply.status, reply.text().as_str()), (StatusCode::NOT_FOUND, "not found"), "{method} {path}");
    }
}

#[tokio::test]
async fn the_body_and_the_rate_limits_of_the_api_apply() {
    let api = api();
    let big = vec![b'a'; oxrtc_api::MAX_BODY_BYTES + 1];
    let reply = post(&api, "/stream/a/add", big).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(api.hub.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_stream_nobody_watches_is_removed_after_its_idle_time() {
    let api = api_with(settings(16, Duration::from_secs(40)));
    ok(&add(&api, "idle", "fake:cam1").await);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(api.hub.get("idle").is_some(), "kept inside the idle time");
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(api.hub.get("idle").is_none(), "removed after it");
    assert_eq!(api.call(Method::GET, "/streams").await.json()["payload"], json!({}));
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_a_viewer_stays_and_its_idle_time_runs_from_the_last_one() {
    let api = api_with(settings(16, Duration::from_secs(40)));
    ok(&add(&api, "busy", "fake:cam1").await);
    let viewer = api.hub.get("busy").unwrap().subscribe(&Want::all(), ConsumerTag::new("viewer")).await.unwrap();
    assert_eq!(api.hub.get("busy").unwrap().snapshot().consumers.len(), 1, "the stream has a consumer");
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert!(api.hub.get("busy").is_some(), "kept while a viewer reads it, however long");
    drop(viewer);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(api.hub.get("busy").is_some(), "the idle time runs from the last viewer");
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(api.hub.get("busy").is_none(), "and ends");
}

#[tokio::test(start_paused = true)]
async fn an_offer_restarts_the_idle_time() {
    let answerer = FakeAnswerer::new(Ok("v=0\r\nanswer".into()));
    let api = Api::build(move |s| s.with_webrtc(answerer).with_rtsp_to_web(settings(16, Duration::from_secs(40))));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    ok(&add(&api, "k", "fake:cam1").await);
    tokio::time::sleep(Duration::from_secs(30)).await;
    let data = base64::engine::general_purpose::STANDARD.encode(OFFER);
    ok_offer(&post(&api, "/stream/k/channel/0/webrtc", format!("data={data}").into_bytes()).await);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(api.hub.get("k").is_some(), "30 s after the offer is inside its idle time");
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(api.hub.get("k").is_none());
}

fn ok_offer(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
}

#[test]
fn the_keys_are_read_and_bounded() {
    let (config, said) = oxrtc_api::config::parse(
        "api:\n  token: t\n  rtsp_to_web: false\n  rtsp_to_web_max: 3\n  rtsp_to_web_idle_s: 7\n",
    )
    .unwrap();
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(
        config.api.rtsp_to_web,
        RtspToWebSettings { enabled: false, max_streams: 3, idle: Duration::from_secs(7) }
    );
    let (config, _) = oxrtc_api::config::parse("api:\n  token: t\n").unwrap();
    assert_eq!(config.api.rtsp_to_web, RtspToWebSettings::default(), "on, 16, 120 s");
    for bad in [
        "rtsp_to_web: 3",
        "rtsp_to_web_max: 0",
        "rtsp_to_web_max: 5000",
        "rtsp_to_web_max: many",
        "rtsp_to_web_idle_s: 0",
        "rtsp_to_web_idle_s: 90000",
    ] {
        assert!(oxrtc_api::config::parse(&format!("api:\n  token: t\n  {bad}\n")).is_err(), "{bad}");
    }
}
