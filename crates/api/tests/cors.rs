//! `api.origin: "*"` lets pages of other origins read the API (D54), as
//! go2rtc 1.9.15 does: the Advanced Camera Card's `go2rtc` provider fetches
//! `/api/streams?src=&video=all&audio=all` from a Home Assistant dashboard on
//! another port. Every answer carries go2rtc's three headers, a `401` too; a
//! preflight is answered `204` without a credential and runs nothing; any
//! other `api.origin` adds no header and answers a preflight as before.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::ws::OriginPolicy;

const PAGE: &[u8] = b"http://127.0.0.1:8123";

fn cors(reply: &Reply) -> Option<(&str, &str, &str)> {
    let get = |name: header::HeaderName| reply.headers.get(name).and_then(|v| v.to_str().ok());
    Some((
        get(header::ACCESS_CONTROL_ALLOW_ORIGIN)?,
        get(header::ACCESS_CONTROL_ALLOW_METHODS)?,
        get(header::ACCESS_CONTROL_ALLOW_HEADERS)?,
    ))
}

fn any() -> Api {
    let api = Api::build(|s| s.with_ws_origin(OriginPolicy::Any));
    api.factory.add("cam", Script::video(oxrtc_core::Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    api
}

#[tokio::test]
async fn with_any_origin_every_answer_carries_go2rtc_s_headers() {
    let api = any();
    for uri in ["/api", "/api/streams", "/api/streams?src=cam", "/api/schemes", "/api/nothing"] {
        let reply =
            api.send_with(Method::GET, uri, Vec::new(), Some(&basic(USER, PASS)), &[(header::ORIGIN, PAGE)]).await;
        let (origin, methods, headers) = cors(&reply).unwrap_or_else(|| panic!("{uri}: {:?}", reply.headers));
        assert_eq!(origin, "*", "{uri}");
        assert!(methods.contains("GET") && methods.contains("PUT") && methods.contains("OPTIONS"), "{methods}");
        assert!(headers.contains("Authorization") && headers.contains("Content-Type"), "{headers}");
    }
    // A refused credential too: the page can tell it from a network failure.
    let refused = api.send_with(Method::GET, "/api/streams", Vec::new(), None, &[(header::ORIGIN, PAGE)]).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(cors(&refused).map(|c| c.0), Some("*"));
}

#[tokio::test]
async fn with_any_origin_a_preflight_is_answered_without_a_credential_and_runs_nothing() {
    let api = any();
    let preflight = api
        .send_with(
            Method::OPTIONS,
            "/api/streams?src=new&name=x",
            Vec::new(),
            None,
            &[
                (header::ORIGIN, PAGE),
                (header::ACCESS_CONTROL_REQUEST_METHOD, b"PUT"),
                (header::ACCESS_CONTROL_REQUEST_HEADERS, b"authorization"),
            ],
        )
        .await;
    assert_eq!(preflight.status, StatusCode::NO_CONTENT);
    assert!(preflight.body.is_empty());
    assert_eq!(cors(&preflight).map(|c| c.0), Some("*"));
    assert!(preflight.headers.contains_key(header::ACCESS_CONTROL_MAX_AGE));
    assert!(api.hub.get("new").is_none(), "nothing behind the preflight ran");
    // An OPTIONS that is no preflight still meets authentication.
    let plain = api.send_with(Method::OPTIONS, "/api/streams", Vec::new(), None, &[]).await;
    assert_eq!(plain.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn without_any_origin_nothing_is_added_and_a_preflight_meets_authentication() {
    for policy in [OriginPolicy::SameHost, OriginPolicy::SameHostAndPort] {
        let api = Api::build(|s| s.with_ws_origin(policy.clone()));
        let reply = api
            .send_with(Method::GET, "/api/streams", Vec::new(), Some(&basic(USER, PASS)), &[(header::ORIGIN, PAGE)])
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN), "{policy:?}");
        let preflight = api
            .send_with(
                Method::OPTIONS,
                "/api/streams",
                Vec::new(),
                None,
                &[(header::ORIGIN, PAGE), (header::ACCESS_CONTROL_REQUEST_METHOD, b"PUT")],
            )
            .await;
        assert_eq!(preflight.status, StatusCode::UNAUTHORIZED, "{policy:?}");
    }
}

#[tokio::test]
async fn with_any_origin_a_page_reads_a_whep_answer_s_location_and_may_trickle_with_if_match() {
    // MediaMTX 1.21.3 exposes Location (and its other WHEP headers) to a page
    // of another origin and allows If-Match, which its own reader sends with
    // a trickle PATCH; without them such a page reads a null Location and can
    // neither trickle nor end its session (D55).
    let answerer = FakeAnswerer::new(Ok("v=0\r\nanswer".into()));
    let api = Api::build(|s| s.with_ws_origin(OriginPolicy::Any).with_webrtc(answerer.clone()));
    api.factory.add("cam1", Script::video(oxrtc_core::Codec::H264, 0));
    api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam1").await;
    let answer = api
        .send_with(
            Method::POST,
            "/api/webrtc?src=cam",
            b"v=0\r\n".to_vec(),
            Some(&basic(USER, PASS)),
            &[(header::ORIGIN, PAGE), (header::CONTENT_TYPE, b"application/sdp")],
        )
        .await;
    assert_eq!(answer.status, StatusCode::CREATED);
    assert!(answer.headers.contains_key(header::LOCATION));
    let exposed: Vec<String> = answer
        .headers
        .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(',')
        .map(|name| name.trim().to_ascii_lowercase())
        .collect();
    for name in ["location", "accept-patch", "etag"] {
        assert!(exposed.iter().any(|e| e == name), "{name} exposed: {exposed:?}");
    }
    let preflight = api
        .send_with(
            Method::OPTIONS,
            "/api/webrtc/0123456789abcdef0123456789abcdef",
            Vec::new(),
            None,
            &[
                (header::ORIGIN, PAGE),
                (header::ACCESS_CONTROL_REQUEST_METHOD, b"PATCH"),
                (header::ACCESS_CONTROL_REQUEST_HEADERS, b"content-type,if-match"),
            ],
        )
        .await;
    assert_eq!(preflight.status, StatusCode::NO_CONTENT);
    let allowed = preflight.headers[header::ACCESS_CONTROL_ALLOW_HEADERS].to_str().unwrap().to_ascii_lowercase();
    for name in ["authorization", "content-type", "if-match"] {
        assert!(allowed.split(',').any(|a| a.trim() == name), "{name} allowed: {allowed}");
    }
}

#[tokio::test]
async fn without_any_origin_nothing_is_exposed() {
    let api = Api::build(|s| s.with_ws_origin(OriginPolicy::SameHost));
    let reply =
        api.send_with(Method::GET, "/api", Vec::new(), Some(&basic(USER, PASS)), &[(header::ORIGIN, PAGE)]).await;
    assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_EXPOSE_HEADERS));
}

#[tokio::test]
async fn with_any_origin_the_configuration_file_is_never_shared_with_another_origin() {
    // go2rtc 1.9.15 under api.origin "*" hands its whole file, credentials
    // included, to any page (Access-Control-Allow-Origin: * on /api/config,
    // measured); with no credential set, any site the operator visits read
    // a camera's password from oxrtc the same way (D56).
    let dir = std::env::temp_dir().join(format!("oxrtc-api-cors-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, "streams:\n  cam: rtsp://viewer:s3cret@192.0.2.1/live\n").unwrap();
    let all = oxrtc_api::config::Permissions {
        stream_changes: true,
        config_read: true,
        config_write: true,
        restart: true,
        exit: true,
        allow_kick: true,
        reload: false,
        hooks_test: false,
        path_changes: false,
        talk: false,
        ingest: false,
    };
    let api = Api::build(|s| s.with_ws_origin(OriginPolicy::Any).with_config_path(path.clone()).with_permissions(all));
    let read = api
        .send_with(Method::GET, "/api/config", Vec::new(), Some(&basic(USER, PASS)), &[(header::ORIGIN, PAGE)])
        .await;
    assert_eq!(read.status, StatusCode::OK, "a program still reads it");
    assert!(read.text().contains("s3cret"));
    assert!(!read.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN), "{:?}", read.headers);
    for method in [&b"PATCH"[..], b"POST", b"GET"] {
        let preflight = api
            .send_with(
                Method::OPTIONS,
                "/api/config",
                Vec::new(),
                None,
                &[(header::ORIGIN, PAGE), (header::ACCESS_CONTROL_REQUEST_METHOD, method)],
            )
            .await;
        assert_ne!(preflight.status, StatusCode::NO_CONTENT);
        assert!(!preflight.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    }
    // Every other answer still carries the headers.
    let streams = api
        .send_with(Method::GET, "/api/streams", Vec::new(), Some(&basic(USER, PASS)), &[(header::ORIGIN, PAGE)])
        .await;
    assert_eq!(cors(&streams).map(|c| c.0), Some("*"));
    let _ = std::fs::remove_dir_all(&dir);
}
