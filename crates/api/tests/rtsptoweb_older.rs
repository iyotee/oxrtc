//! The older RTSPtoWebRTC server's routes and the rest of RTSPtoWeb's family
//! (HASSHM2): `POST /stream` with the camera's address in the form, the
//! streams it makes (ephemeral, in the shim's registry), `POST
//! /stream/receiver/<id>`, `GET /stream/codec/<id>`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use base64::Engine;
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{AnswerError, RtspToWebSettings};
use oxrtc_core::Codec;
use serde_json::json;

const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\n";

fn b64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish().into_bytes()
}

fn build(answer: Result<String, AnswerError>, settings: RtspToWebSettings, permissions: Permissions) -> Api {
    let answerer = FakeAnswerer::new(answer);
    let api = Api::build(move |s| s.with_webrtc(answerer).with_rtsp_to_web(settings).with_permissions(permissions));
    for name in ["cam1", "cam2", "cam3"] {
        api.factory.add(name, Script::video(Codec::H264, 0));
    }
    api
}

fn api() -> Api {
    build(Ok("v=0\r\nanswer".into()), RtspToWebSettings::default(), Permissions::default())
}

async fn post_stream(api: &Api, url: &str) -> Reply {
    let body = form(&[("url", url), ("sdp64", &b64(OFFER))]);
    api.send(Method::POST, "/stream", body, Some(&basic(USER, PASS))).await
}

fn error_of(reply: &Reply, status: StatusCode) -> String {
    assert_eq!(reply.status, status, "{}", reply.text());
    reply.json()["error"].as_str().unwrap_or_else(|| panic!("no error field: {}", reply.text())).to_owned()
}

#[tokio::test]
async fn a_form_with_an_address_and_an_offer_makes_a_stream_and_answers_in_json() {
    let api = api();
    let reply = post_stream(&api, "fake:cam1").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(reply.content_type().starts_with("application/json"), "{}", reply.content_type());
    let answer = reply.json()["sdp64"].as_str().unwrap().to_owned();
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(answer).unwrap(), b"v=0\r\nanswer");
    assert!(reply.headers[header::LOCATION].to_str().unwrap().starts_with("/api/webrtc/"));

    // One stream, named from the address, which the hub and the shim list.
    let streams = api.hub.streams();
    assert_eq!(streams.len(), 1);
    let name = streams[0].name().to_owned();
    assert!(name.starts_with("rtspw_") && name.len() == "rtspw_".len() + 16, "{name}");
    assert_eq!(streams[0].specs().next().unwrap().to_string(), "fake:cam1");
    assert!(api.call(Method::GET, "/streams").await.json()["payload"][&name].is_object());

    // The same address again, from another viewer, reads the same stream.
    assert_eq!(post_stream(&api, "fake:cam1").await.status, StatusCode::OK);
    assert_eq!(api.hub.streams().len(), 1);
    // Another address, another stream.
    assert_eq!(post_stream(&api, "fake:cam2").await.status, StatusCode::OK);
    assert_eq!(api.hub.streams().len(), 2);
}

#[tokio::test]
async fn a_stream_that_already_reads_the_address_is_used_and_nothing_is_made() {
    // Neither a second connection to a camera that rations them, nor the
    // permission to make a stream, is needed to watch what is already read.
    let api = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings::default(),
        Permissions { stream_changes: false, ..Permissions::default() },
    );
    assert_eq!(api.call(Method::PUT, "/api/streams?name=front&src=fake:cam1").await.status, StatusCode::FORBIDDEN);
    api.hub.upsert("front", &["fake:cam1"]).unwrap();
    let reply = post_stream(&api, "fake:cam1").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(api.hub.streams().len(), 1, "no stream made");
    assert_eq!(api.call(Method::GET, "/streams").await.json()["payload"], json!({}), "and none of the shim's");
}

#[tokio::test]
async fn making_a_stream_needs_the_permission_to_change_streams() {
    let api = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings::default(),
        Permissions { stream_changes: false, ..Permissions::default() },
    );
    let reason = error_of(&post_stream(&api, "fake:cam1").await, StatusCode::FORBIDDEN);
    assert!(reason.contains("allow_stream_changes"), "{reason}");
    assert!(api.hub.is_empty());
}

#[tokio::test]
async fn a_flood_of_distinct_addresses_cannot_pass_the_cap() {
    let api = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings { enabled: true, max_streams: 2, idle: Duration::from_secs(120) },
        Permissions::default(),
    );
    assert_eq!(post_stream(&api, "fake:cam1").await.status, StatusCode::OK);
    assert_eq!(post_stream(&api, "fake:cam2").await.status, StatusCode::OK);
    let reason = error_of(&post_stream(&api, "fake:cam3").await, StatusCode::SERVICE_UNAVAILABLE);
    assert!(reason.contains("too many shim streams"), "{reason}");
    assert_eq!(api.hub.streams().len(), 2);
    // An address already held still answers.
    assert_eq!(post_stream(&api, "fake:cam2").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_bad_form_is_refused_with_its_reason_in_an_error_field() {
    let api = api();
    let long = format!("rtsp://h/{}", "a".repeat(2048));
    for (body, reason) in [
        (form(&[("sdp64", &b64(OFFER))]), "no url"),
        (form(&[("url", "fake:cam1")]), "no sdp64"),
        (form(&[("url", "fake:cam1"), ("sdp64", "%%")]), "not base64"),
        (form(&[("url", &long), ("sdp64", &b64(OFFER))]), "at most 2048"),
        (form(&[("url", "fake:ca\nm1"), ("sdp64", &b64(OFFER))]), "control"),
        (form(&[("url", "nonsense"), ("sdp64", &b64(OFFER))]), ""),
        (form(&[("url", "exec:ffmpeg -i x"), ("sdp64", &b64(OFFER))]), ""),
        (Vec::new(), "no url"),
    ] {
        let reply = api.send(Method::POST, "/stream", body, Some(&basic(USER, PASS))).await;
        let text = error_of(&reply, StatusCode::BAD_REQUEST);
        assert!(text.contains(reason), "{reason}: {text}");
        assert!(api.hub.is_empty(), "nothing made by a refused form: {reason}");
    }
    assert!(api.hub.is_empty(), "nothing made by a refused form");
}

#[tokio::test]
async fn no_answer_carries_a_credential() {
    let api = api();
    let reply = post_stream(&api, "rtsp://admin:hunter2@127.0.0.1:1/x").await;
    assert!(!reply.text().contains("hunter2"), "{}", reply.text());
    let reply = api.call(Method::GET, "/streams").await;
    assert!(!reply.text().contains("hunter2"), "{}", reply.text());
    let body = form(&[("url", "rtsp://admin:hunter2@h/x\u{7}"), ("sdp64", &b64(OFFER))]);
    let reply = api.send(Method::POST, "/stream", body, Some(&basic(USER, PASS))).await;
    assert!(!reply.text().contains("hunter2"), "{}", reply.text());
}

#[tokio::test]
async fn the_answerers_refusals_keep_their_status_in_an_error_field() {
    for (error, status) in [
        (AnswerError::Busy, StatusCode::SERVICE_UNAVAILABLE),
        (AnswerError::BadOffer("no".into()), StatusCode::BAD_REQUEST),
        (AnswerError::Unavailable("camera down".into()), StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        let api = build(Err(error), RtspToWebSettings::default(), Permissions::default());
        error_of(&post_stream(&api, "fake:cam1").await, status);
    }
    // No WebRTC in this build.
    let api = Api::build(|s| s);
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    error_of(&post_stream(&api, "fake:cam1").await, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test(start_paused = true)]
async fn a_stream_a_form_made_goes_after_its_idle_time_and_an_offer_restarts_it() {
    let api = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings { enabled: true, max_streams: 16, idle: Duration::from_secs(40) },
        Permissions::default(),
    );
    assert_eq!(post_stream(&api, "fake:cam1").await.status, StatusCode::OK);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(post_stream(&api, "fake:cam1").await.status, StatusCode::OK);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(api.hub.streams().len(), 1, "30 s after the last offer is inside the idle time");
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(api.hub.is_empty(), "removed after it");
    assert_eq!(api.call(Method::GET, "/streams").await.json()["payload"], json!({}));
    // The address comes back as a stream again.
    assert_eq!(post_stream(&api, "fake:cam1").await.status, StatusCode::OK);
    assert_eq!(api.hub.streams().len(), 1);
}

#[tokio::test]
async fn the_receiver_route_answers_a_stream_that_exists_as_base64_text() {
    let api = api();
    api.hub.upsert("front", &["fake:cam1"]).unwrap();
    let body = form(&[("suuid", "front"), ("data", &b64(OFFER))]);
    let reply = api.send(Method::POST, "/stream/receiver/front", body.clone(), Some(&basic(USER, PASS))).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(reply.content_type().starts_with("text/plain"), "{}", reply.content_type());
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(reply.text()).unwrap(), b"v=0\r\nanswer");

    let reply = api.send(Method::POST, "/stream/receiver/none", body, Some(&basic(USER, PASS))).await;
    assert_eq!(error_of(&reply, StatusCode::NOT_FOUND), "stream not found");
    let reply = api.send(Method::POST, "/stream/receiver/front", form(&[("x", "1")]), Some(&basic(USER, PASS))).await;
    error_of(&reply, StatusCode::BAD_REQUEST);
    let reply =
        api.send(Method::POST, "/stream/receiver/a%20b", form(&[("data", "AAAA")]), Some(&basic(USER, PASS))).await;
    error_of(&reply, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_codec_route_lists_a_streams_codecs_as_a_bare_array() {
    let api = api();
    api.hub.upsert("front", &["fake:cam1"]).unwrap();
    let reply = api.call(Method::GET, "/stream/codec/front").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(reply.json().is_array(), "{}", reply.text());
    error_of(&api.call(Method::GET, "/stream/codec/none").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn receiver_and_codec_are_not_stream_ids_so_the_routes_cannot_be_shadowed() {
    let api = api();
    for id in ["receiver", "codec"] {
        let reply = api
            .send(
                Method::POST,
                &format!("/stream/{id}/add"),
                serde_json::to_vec(&json!({"channels": {"0": {"url": "fake:cam1"}}})).unwrap(),
                Some(&basic(USER, PASS)),
            )
            .await;
        // The path is the older server's own route (a stream named like it
        // would be unreachable), and nothing is made.
        assert!(!reply.status.is_success(), "{id}: {}", reply.text());
    }
    assert!(api.hub.is_empty());
}

#[tokio::test]
async fn every_older_route_needs_the_credential_and_goes_when_the_key_says_so() {
    let api = api();
    for (method, path) in
        [(Method::POST, "/stream"), (Method::POST, "/stream/receiver/a"), (Method::GET, "/stream/codec/a")]
    {
        let reply = api.send(method.clone(), path, form(&[("url", "fake:cam1")]), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    let off = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings { enabled: false, ..RtspToWebSettings::default() },
        Permissions::default(),
    );
    for (method, path) in
        [(Method::POST, "/stream"), (Method::POST, "/stream/receiver/a"), (Method::GET, "/stream/codec/a")]
    {
        let reply = off.send(method.clone(), path, Vec::new(), Some(&basic(USER, PASS))).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {path}");
    }
}

async fn json_post(api: &Api, path: &str, body: serde_json::Value) -> Reply {
    api.send(Method::POST, path, serde_json::to_vec(&body).unwrap(), Some(&basic(USER, PASS))).await
}

fn stream_body(url: &str) -> serde_json::Value {
    json!({"name": "n", "channels": {"0": {"name": "ch1", "url": url}}})
}

#[tokio::test]
async fn a_batch_makes_each_stream_as_its_own_route_does_and_says_what_became_of_each() {
    let api = api();
    api.hub.upsert("operator", &["fake:cam3"]).unwrap();
    let reply = json_post(
        &api,
        "/streams/multi/control/add",
        json!({"streams": {
            "a": stream_body("fake:cam1"),
            "b": stream_body("fake:cam2"),
            "operator": stream_body("fake:cam1"),
            "bad id": stream_body("fake:cam1"),
            "empty": {"channels": {}},
            "nonsense": "text",
        }}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["status"], json!(0), "overall 0 when any failed: {body}");
    let each = &body["payload"];
    assert_eq!(each["a"], json!({"status": 1, "payload": "success"}));
    assert_eq!(each["b"], json!({"status": 1, "payload": "success"}));
    assert!(each["operator"]["payload"].as_str().unwrap().contains("not made through this interface"), "{each}");
    for id in ["bad id", "empty", "nonsense"] {
        assert_eq!(each[id]["status"], json!(0), "{id}: {each}");
    }
    assert!(api.hub.get("a").is_some() && api.hub.get("b").is_some());
    assert_eq!(api.hub.get("operator").unwrap().specs().next().unwrap().to_string(), "fake:cam3", "untouched");

    // All good: status 1 overall.
    let reply =
        json_post(&api, "/streams/multi/control/add", json!({"streams": {"c": stream_body("fake:cam1")}})).await;
    assert_eq!(reply.json()["status"], json!(1), "{}", reply.text());
}

#[tokio::test]
async fn a_batch_obeys_the_cap_the_permission_and_its_own_bounds() {
    let api = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings { enabled: true, max_streams: 2, idle: Duration::from_secs(120) },
        Permissions::default(),
    );
    let body = json!({"streams": {"a": stream_body("fake:cam1"), "b": stream_body("fake:cam2"), "c": stream_body("fake:cam3")}});
    let reply = json_post(&api, "/streams/multi/control/add", body).await;
    let each = reply.json()["payload"].clone();
    let made = ["a", "b", "c"].iter().filter(|id| each[**id]["status"] == json!(1)).count();
    assert_eq!(made, 2, "the cap holds inside a batch: {each}");
    assert_eq!(api.hub.streams().len(), 2);

    for body in [json!({}), json!({"streams": {}}), json!({"streams": []}), json!([])] {
        let reply = json_post(&api, "/streams/multi/control/add", body.clone()).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}: {}", reply.text());
        assert_eq!(reply.json()["status"], json!(0));
    }
    let many: serde_json::Map<String, serde_json::Value> =
        (0..300).map(|n| (format!("s{n}"), stream_body("fake:cam1"))).collect();
    let reply = json_post(&api, "/streams/multi/control/add", json!({"streams": many})).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(api.hub.streams().len(), 2);

    let denied = build(
        Ok("v=0\r\nanswer".into()),
        RtspToWebSettings::default(),
        Permissions { stream_changes: false, ..Permissions::default() },
    );
    for path in ["/streams/multi/control/add", "/streams/multi/control/delete"] {
        let reply = json_post(&denied, path, json!({"streams": {"a": stream_body("fake:cam1")}})).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
    }
}

#[tokio::test]
async fn a_batch_delete_removes_the_shims_streams_and_refuses_the_operators() {
    let api = api();
    api.hub.upsert("operator", &["fake:cam3"]).unwrap();
    json_post(
        &api,
        "/streams/multi/control/add",
        json!({"streams": {"a": stream_body("fake:cam1"), "b": stream_body("fake:cam2")}}),
    )
    .await;
    let reply = json_post(&api, "/streams/multi/control/delete", json!(["a", "operator", "gone", "x y"])).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["status"], json!(0));
    assert_eq!(body["payload"]["a"]["status"], json!(1));
    for id in ["operator", "gone", "x y"] {
        assert_eq!(body["payload"][id]["status"], json!(0), "{id}: {body}");
    }
    assert!(api.hub.get("a").is_none() && api.hub.get("b").is_some() && api.hub.get("operator").is_some());
    // The object form, the one config.json has.
    let reply = json_post(&api, "/streams/multi/control/delete", json!({"streams": ["b"]})).await;
    assert_eq!(reply.json()["status"], json!(1), "{}", reply.text());
    assert!(api.hub.get("b").is_none());
    for bad in [json!([]), json!(["a", 3]), json!("a"), json!({"x": 1})] {
        assert_eq!(json_post(&api, "/streams/multi/control/delete", bad).await.status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn delete_answers_to_get_post_and_delete() {
    let api = api();
    for method in [Method::GET, Method::POST, Method::DELETE] {
        let reply = api
            .send(
                Method::POST,
                "/stream/k/add",
                serde_json::to_vec(&stream_body("fake:cam1")).unwrap(),
                Some(&basic(USER, PASS)),
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
        let reply = api.send(method.clone(), "/stream/k/delete", Vec::new(), Some(&basic(USER, PASS))).await;
        assert_eq!(reply.status, StatusCode::OK, "{method}: {}", reply.text());
        assert!(api.hub.get("k").is_none(), "{method}");
        let reply = api
            .send(
                Method::POST,
                "/stream/k/add",
                serde_json::to_vec(&stream_body("fake:cam1")).unwrap(),
                Some(&basic(USER, PASS)),
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        let reply = api.send(method.clone(), "/stream/k/channel/0/delete", Vec::new(), Some(&basic(USER, PASS))).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{method}: a stream's one channel is not deleted alone");
        api.send(Method::GET, "/stream/k/delete", Vec::new(), Some(&basic(USER, PASS))).await;
    }
}

#[tokio::test]
async fn the_hls_addresses_of_rtsptoweb_redirect_to_this_servers_own_playlist() {
    let api = api();
    let h264 = oxrtc_core::TrackInfo::video(Codec::H264).with_params(oxrtc_core::CodecParams::H264 {
        sps: oxrtc_mp4::fuzzing::hex(oxrtc_mp4::fuzzing::H264_SPS),
        pps: oxrtc_mp4::fuzzing::hex(oxrtc_mp4::fuzzing::H264_PPS),
    });
    api.factory.add(
        "live",
        Script { interval: Duration::from_millis(40), keyframe_every: 25, ..Script::tracks(vec![h264], 100_000) },
    );
    api.hub.upsert("front", &["fake:live"]).unwrap();
    for kind in ["hls", "hlsll"] {
        let reply = api.call(Method::GET, &format!("/stream/front/channel/0/{kind}/live/index.m3u8")).await;
        assert_eq!(reply.status, StatusCode::TEMPORARY_REDIRECT, "{kind}: {}", reply.text());
        let to = reply.headers[header::LOCATION].to_str().unwrap().to_owned();
        assert_eq!(to, "/api/stream.m3u8?src=front");
        // A player follows it, and gets this server's playlist.
        let playlist = api.call(Method::GET, &to).await;
        assert_eq!(playlist.status, StatusCode::OK, "{}", playlist.text());
        assert!(playlist.text().starts_with("#EXTM3U"), "{}", playlist.text());
    }
    for path in [
        "/stream/none/channel/0/hls/live/index.m3u8",
        "/stream/front/channel/3/hls/live/index.m3u8",
        "/stream/bad%20id/channel/0/hlsll/live/index.m3u8",
    ] {
        let reply = api.call(Method::GET, path).await;
        assert!(
            reply.status == StatusCode::NOT_FOUND || reply.status == StatusCode::BAD_REQUEST,
            "{path}: {}",
            reply.status
        );
        assert_eq!(reply.json()["status"], json!(0));
    }
    let reply = api.send(Method::GET, "/stream/front/channel/0/hls/live/index.m3u8", Vec::new(), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}
