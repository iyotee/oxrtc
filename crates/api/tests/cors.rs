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
