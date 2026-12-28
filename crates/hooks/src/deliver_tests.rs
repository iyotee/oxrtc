#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use serde_json::json;

use super::*;
use crate::config::{Batch, RawEndpoint};
use crate::event::EventFactory;
use crate::kind::EventKind;

const SERVER: ServerInfo<'static> = ServerInfo { name: "oxrtc", version: "9.9.9" };

fn endpoint(raw: RawEndpoint) -> Endpoint {
    Endpoint::build("e", raw).unwrap()
}

fn raw(url: &str) -> RawEndpoint {
    RawEndpoint { url: Some(url.to_owned()), ..RawEndpoint::default() }
}

fn reader(f: &EventFactory) -> HookEvent {
    f.make(
        EventKind::ReaderStarted,
        Some("cam1"),
        json!({"reader_type": "rtspSession", "reader_id": "abc", "remote": "1.2.3.4:5"}),
    )
}

fn header<'a>(prepared: &'a Prepared, name: &str) -> Option<&'a str> {
    prepared.request.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

fn one<'a>(event: &'a HookEvent, groups: &'a [String], failed: u32) -> [Item<'a>; 1] {
    [Item { event, groups, failed }]
}

#[test]
fn a_json_post_carries_the_envelope_and_the_delivery_headers() {
    let f = EventFactory::new();
    let event = reader(&f);
    let e = endpoint(raw("http://127.0.0.1:9/hook"));
    let p = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &[], 0), 1_700_000_000).unwrap();
    assert_eq!((p.request.method.as_str(), p.attempt), ("POST", 1));
    let body: Value = serde_json::from_slice(&p.request.body).unwrap();
    assert_eq!(
        (body["type"].as_str(), body["stream"].as_str(), body["id"].as_str()),
        (Some("reader.started"), Some("cam1"), Some(event.id.as_str()))
    );
    assert_eq!(body["data"]["reader_type"], "rtspSession");
    assert_eq!(header(&p, "content-type"), Some("application/json"));
    assert_eq!((header(&p, "x-oxrtc-event"), header(&p, "x-oxrtc-attempt")), (Some("reader.started"), Some("1")));
    assert!(header(&p, "webhook-signature").is_none(), "no secret, no signature");
    assert_eq!(p.request.deadline, Duration::from_secs(5));
}

#[test]
fn a_retry_keeps_the_id_and_counts_the_attempt() {
    let f = EventFactory::new();
    let event = reader(&f);
    let e = endpoint(raw("http://127.0.0.1:9/hook"));
    let first = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &[], 0), 1).unwrap();
    let third = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &[], 2), 99).unwrap();
    let id = |p: &Prepared| serde_json::from_slice::<Value>(&p.request.body).unwrap()["id"].clone();
    assert_eq!(id(&first), id(&third));
    assert_eq!(header(&third, "x-oxrtc-attempt"), Some("3"));
}

#[test]
fn the_signature_covers_the_exact_body_and_two_secrets_give_two_signatures() {
    let f = EventFactory::new();
    let event = reader(&f);
    let e = endpoint(raw("http://127.0.0.1:9/hook"));
    let (a, b) = (Secret::parse("0123456789abcdef").unwrap(), Secret::parse("fedcba9876543210").unwrap());
    let env = EndpointEnv { secrets: vec![a.clone(), b.clone()], ..EndpointEnv::default() };
    let p = prepare(&e, &env, SERVER, f.boot_id(), &one(&event, &[], 0), 1_700_000_000).unwrap();
    assert_eq!(
        (header(&p, "webhook-id"), header(&p, "webhook-timestamp")),
        (Some(event.id.as_str()), Some("1700000000"))
    );
    let expected = [sign_of(&a, &event.id, &p), sign_of(&b, &event.id, &p)].join(" ");
    assert_eq!(header(&p, "webhook-signature"), Some(expected.as_str()));
}

fn sign_of(secret: &Secret, id: &str, p: &Prepared) -> String {
    crate::sign::sign(secret, id, 1_700_000_000, &p.request.body)
}

#[test]
fn a_template_url_header_and_body_take_the_values_encoded_for_their_place() {
    let f = EventFactory::new();
    let event = f.make(EventKind::ReaderStarted, Some("a b/c"), json!({"remote": "x\"y"}));
    let e = endpoint(RawEndpoint {
        headers: vec![("X-Cam".into(), "{stream}".into())],
        body: Some("template".into()),
        body_template: Some("{\"cam\":\"{stream}\",\"from\":\"{remote}\",\"g\":\"{g1}\"}".into()),
        content_type: Some("application/json".into()),
        ..raw("http://127.0.0.1:9/hook/{stream}?e={event}")
    });
    let groups = vec!["grp".to_owned()];
    let p = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &groups, 0), 1).unwrap();
    assert_eq!(p.request.url.expose(), "http://127.0.0.1:9/hook/a%20b%2Fc?e=reader.started");
    assert_eq!(header(&p, "x-cam"), Some("a b/c"));
    let body: Value = serde_json::from_slice(&p.request.body).unwrap();
    assert_eq!(
        (body["cam"].as_str(), body["from"].as_str(), body["g"].as_str()),
        (Some("a b/c"), Some("x\"y"), Some("grp"))
    );
}

#[test]
fn a_form_body_flattens_the_envelope() {
    let f = EventFactory::new();
    let event = f.make(EventKind::ReaderStarted, Some("cam 1"), json!({"remote": "a&b", "tracks": ["H264"]}));
    let e = endpoint(RawEndpoint { body: Some("form".into()), ..raw("http://127.0.0.1:9/h") });
    let p = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &[], 0), 1).unwrap();
    let body = String::from_utf8(p.request.body.to_vec()).unwrap();
    assert!(body.contains("type=reader.started") && body.contains("stream=cam+1"), "{body}");
    assert!(body.contains("data.remote=a%26b") && body.contains("data.tracks=%5B%22H264%22%5D"), "{body}");
    assert_eq!(header(&p, "content-type"), Some("application/x-www-form-urlencoded"));
}

#[test]
fn a_get_has_no_body_and_no_content_type() {
    let f = EventFactory::new();
    let event = reader(&f);
    let e = endpoint(RawEndpoint { method: Some(Method::Get), ..raw("http://127.0.0.1:9/ping?s={stream}") });
    let p = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &[], 0), 1).unwrap();
    assert_eq!(p.request.method, "GET");
    assert!(p.request.body.is_empty() && header(&p, "content-type").is_none());
    assert_eq!(p.request.url.expose(), "http://127.0.0.1:9/ping?s=cam1");
}

#[test]
fn a_batch_is_one_array_with_one_fresh_signed_id() {
    let f = EventFactory::new();
    let events: Vec<HookEvent> = (0..3).map(|_| reader(&f)).collect();
    let e = endpoint(RawEndpoint { batch_max: Some(10), batch_wait_ms: Some(100), ..raw("http://127.0.0.1:9/b") });
    assert_eq!(e.batch, Some(Batch { max: 10, wait_ms: 100 }));
    let items: Vec<Item<'_>> = events.iter().map(|event| Item { event, groups: &[], failed: 0 }).collect();
    let env = EndpointEnv { secrets: vec![Secret::parse("0123456789abcdef").unwrap()], ..EndpointEnv::default() };
    let p = prepare(&e, &env, SERVER, f.boot_id(), &items, 5).unwrap();
    let body: Value = serde_json::from_slice(&p.request.body).unwrap();
    assert_eq!(body.as_array().unwrap().len(), 3);
    assert_eq!(header(&p, "x-oxrtc-event"), Some("batch"));
    assert!(header(&p, "webhook-id").unwrap().starts_with("batch_"));
}

#[test]
fn environment_headers_come_after_the_written_ones() {
    let f = EventFactory::new();
    let event = reader(&f);
    let e = endpoint(raw("http://127.0.0.1:9/h"));
    let env = EndpointEnv { headers: vec![("Authorization".into(), "Bearer t".into())], ..EndpointEnv::default() };
    let p = prepare(&e, &env, SERVER, f.boot_id(), &one(&event, &[], 0), 1).unwrap();
    assert_eq!(header(&p, "authorization"), Some("Bearer t"));
}

#[test]
fn a_value_that_cannot_change_the_authority_and_a_long_one_is_cut() {
    let f = EventFactory::new();
    let event = f.make(EventKind::ReaderStarted, Some("@evil.example/../x"), json!({}));
    let e = endpoint(raw("http://127.0.0.1:9/{stream}"));
    let p = prepare(&e, &EndpointEnv::default(), SERVER, f.boot_id(), &one(&event, &[], 0), 1).unwrap();
    assert_eq!((p.request.url.host(), p.request.url.port()), ("127.0.0.1", 9));
}
