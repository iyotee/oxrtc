//! The hooks engine's routes over a stand-in engine (F23 HKB1): the answers,
//! their bounds, the permissions, the pace of a test, and the secrets that
//! never leave. The real engine's answers are read back in the binary's own
//! process test once it is wired.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{
    CatalogEntry, DeliveryView, EndpointState, EndpointStatus, FlushOutcome, HooksBackend, HooksError, HooksStatus,
    HooksTotals, TestOutcome, TestRequest,
};
use oxrtc_core::BoxFuture;
use serde_json::json;

/// Planted where no answer may show it: a webhook's path token, a header's
/// value and a signing secret, which the stand-in holds as the engine does.
const URL_TOKEN: &str = "xoxb-PLANTED-URL-TOKEN";
const HEADER_VALUE: &str = "Bearer planted-header-value";
const SECRET: &str = "whsec_planted_signing_secret";

#[derive(Default)]
struct Fake {
    asked: Mutex<Vec<String>>,
    /// What the stand-in would send to an endpoint: held, never answered.
    _held: Vec<String>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self { asked: Mutex::default(), _held: vec![HEADER_VALUE.to_owned(), SECRET.to_owned()] })
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
    fn note(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }
}

fn counts(pairs: &[(&str, u64)]) -> BTreeMap<String, u64> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

fn delivery(n: u64, endpoint: &str) -> DeliveryView {
    DeliveryView {
        id: format!("{n:032x}"),
        endpoint: endpoint.to_owned(),
        event: "reader.started".to_owned(),
        stream: Some("cam".to_owned()),
        seq: n,
        time_ms: 1_700_000_000_000 + n,
        attempts: 1,
        outcome: "delivered".to_owned(),
        status: Some(200),
        error_class: None,
        latency_ms: Some(12),
        excerpt: Some("ok".to_owned()),
    }
}

impl HooksBackend for Fake {
    fn status(&self) -> HooksStatus {
        HooksStatus {
            endpoints: vec![EndpointStatus {
                name: "slack".to_owned(),
                // A backend that forgot to redact: the API cuts it again.
                url: format!("https://admin:pw@hooks.slack.com/services/T0/B0/{URL_TOKEN}?auth=1"),
                events: vec!["stream.*".to_owned()],
                streams: vec![],
                state: EndpointState::Suspect,
                queue_depth: 3,
                outcomes: counts(&[("delivered", 5), ("failed", 2)]),
                drops: counts(&[("full", 1)]),
                last_success_ms: Some(1_700_000_000_000),
                last_failure_ms: Some(1_700_000_001_000),
                last_status: Some(503),
                last_error_class: Some("status".to_owned()),
                latency_p50_ms: Some(20),
                latency_p99_ms: Some(180),
            }],
            totals: HooksTotals {
                events: 9,
                queued: 3,
                in_flight: 1,
                outcomes: counts(&[("delivered", 5)]),
                drops: counts(&[("full", 1)]),
            },
        }
    }

    fn deliveries(&self, endpoint: Option<&str>, limit: usize) -> Result<Vec<DeliveryView>, HooksError> {
        self.note(format!("deliveries {endpoint:?} {limit}"));
        if endpoint == Some("nope") {
            return Err(HooksError::UnknownEndpoint);
        }
        // More than asked: the API holds the bound itself.
        Ok((0..limit as u64 + 5).map(|n| delivery(n, endpoint.unwrap_or("slack"))).collect())
    }

    fn catalog(&self) -> Vec<CatalogEntry> {
        vec![
            CatalogEntry {
                name: "stream.available".to_owned(),
                mediamtx: Some("runOnAvailable".to_owned()),
                variables: vec!["MTX_PATH".to_owned()],
                fired_by: "core".to_owned(),
                fired: true,
            },
            CatalogEntry {
                name: "record.hole".to_owned(),
                mediamtx: None,
                variables: vec![],
                fired_by: "recording".to_owned(),
                fired: false,
            },
        ]
    }

    fn test(&self, request: TestRequest) -> BoxFuture<'static, Result<TestOutcome, HooksError>> {
        self.note(format!("test {request:?}"));
        let result = match (request.endpoint.as_str(), request.event.as_deref()) {
            ("nope", _) => Err(HooksError::UnknownEndpoint),
            (_, Some("bogus")) => Err(HooksError::UnknownEvent("bogus".to_owned())),
            _ => Ok(TestOutcome {
                id: "0".repeat(32),
                outcome: "delivered".to_owned(),
                status: Some(204),
                error_class: None,
                latency_ms: Some(7),
            }),
        };
        Box::pin(async move { result })
    }

    fn flush(&self, endpoint: Option<&str>) -> Result<FlushOutcome, HooksError> {
        self.note(format!("flush {endpoint:?}"));
        if endpoint == Some("nope") {
            return Err(HooksError::UnknownEndpoint);
        }
        Ok(FlushOutcome { dropped: 3 })
    }
}

fn api_with(fake: &Arc<Fake>, permissions: Permissions) -> Api {
    let fake = fake.clone();
    Api::build(move |s| s.with_permissions(permissions).with_hooks(fake))
}

fn testing() -> Permissions {
    Permissions { hooks_test: true, ..Permissions::default() }
}

#[tokio::test]
async fn without_an_engine_the_status_says_so_and_the_rest_is_not_implemented() {
    let api = Api::build(|s| s.with_permissions(testing()));
    let reply = api.call(Method::GET, "/api/hooks").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.json(),
        json!({"enabled": false, "endpoints": [], "totals": {
            "events": 0, "queued": 0, "in_flight": 0, "outcomes": {}, "drops": {}}})
    );
    for (method, uri) in [
        (Method::GET, "/api/hooks/deliveries"),
        (Method::GET, "/api/hooks/catalog"),
        (Method::POST, "/api/hooks/test?endpoint=slack"),
        (Method::POST, "/api/hooks/flush"),
    ] {
        let reply = api.call(method, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED, "{uri}: {}", reply.text());
    }
}

#[tokio::test]
async fn the_status_lists_every_endpoint_with_its_counters_and_never_its_path() {
    let fake = Fake::new();
    let api = api_with(&fake, Permissions::default());
    let reply = api.call(Method::GET, "/api/hooks").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let doc = reply.json();
    assert_eq!(doc["enabled"], true);
    let endpoint = &doc["endpoints"][0];
    assert_eq!(endpoint["name"], "slack");
    assert_eq!(endpoint["url"], "https://hooks.slack.com/...", "{doc}");
    assert_eq!(endpoint["state"], "suspect");
    assert_eq!(endpoint["queue_depth"], 3);
    assert_eq!(endpoint["outcomes"], json!({"delivered": 5, "failed": 2}));
    assert_eq!(endpoint["drops"], json!({"full": 1}));
    assert_eq!(endpoint["last_status"], 503);
    assert_eq!(endpoint["last_error_class"], "status");
    assert_eq!(endpoint["latency_p50_ms"], 20);
    assert_eq!(endpoint["latency_p99_ms"], 180);
    assert_eq!(doc["totals"]["events"], 9);
    assert_eq!(doc["totals"]["in_flight"], 1);
}

#[tokio::test]
async fn deliveries_come_with_a_bound_and_an_endpoint() {
    let fake = Fake::new();
    let api = api_with(&fake, Permissions::default());
    let reply = api.call(Method::GET, "/api/hooks/deliveries").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json().as_array().unwrap().len(), 50, "50 unless asked otherwise");
    let reply = api.call(Method::GET, "/api/hooks/deliveries?endpoint=slack&limit=3").await;
    let items = reply.json();
    assert_eq!(items.as_array().unwrap().len(), 3, "the API holds the bound itself");
    assert_eq!(items[0]["endpoint"], "slack");
    assert_eq!(items[0]["event"], "reader.started");
    assert_eq!(items[0]["attempts"], 1);
    assert_eq!(items[0]["status"], 200);
    let reply = api.call(Method::GET, "/api/hooks/deliveries?limit=200").await;
    assert_eq!(reply.json().as_array().unwrap().len(), 200);
    assert_eq!(fake.asked(), ["deliveries None 50", "deliveries Some(\"slack\") 3", "deliveries None 200"]);
}

#[tokio::test]
async fn a_limit_outside_one_to_two_hundred_and_a_bad_endpoint_are_refused() {
    let fake = Fake::new();
    let api = api_with(&fake, Permissions::default());
    for limit in ["0", "201", "-1", "abc", "1.5", "99999999999999999999"] {
        let reply = api.call(Method::GET, &format!("/api/hooks/deliveries?limit={limit}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "limit={limit}");
    }
    let long = "e".repeat(300);
    for endpoint in [long.as_str(), "a%00b", "a%0Ab"] {
        let reply = api.call(Method::GET, &format!("/api/hooks/deliveries?endpoint={endpoint}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "endpoint={endpoint}");
    }
    let reply = api.call(Method::GET, "/api/hooks/deliveries?endpoint=nope").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.text(), "endpoint not found", "the name asked for is not echoed");
    assert_eq!(fake.asked(), ["deliveries Some(\"nope\") 50"], "a refused query never reached the engine");
}

#[tokio::test]
async fn the_catalogue_says_which_events_nothing_fires_yet() {
    let api = api_with(&Fake::new(), Permissions::default());
    let doc = api.call(Method::GET, "/api/hooks/catalog").await.json();
    assert_eq!(doc[0]["name"], "stream.available");
    assert_eq!(doc[0]["mediamtx"], "runOnAvailable");
    assert_eq!(doc[0]["variables"], json!(["MTX_PATH"]));
    assert_eq!(doc[0]["fired"], true);
    assert_eq!(doc[1]["name"], "record.hole");
    assert_eq!(doc[1]["mediamtx"], serde_json::Value::Null);
    assert_eq!(doc[1]["fired"], false);
}

#[tokio::test]
async fn a_test_is_forbidden_unless_the_file_allows_it() {
    let fake = Fake::new();
    let api = api_with(&fake, Permissions::default());
    let reply = api.call(Method::POST, "/api/hooks/test?endpoint=slack").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(reply.text(), "disabled by configuration: set api.allow_hooks_test: true in the file to allow it");
    assert!(fake.asked().is_empty(), "nothing was sent");
    // The configuration's own key reads it, and `GET /api` says whether it answers.
    let info = api.call(Method::GET, "/api").await.json();
    assert_eq!(info["allow"]["hooks_test"], false);
    let on = api_with(&fake, testing()).call(Method::GET, "/api").await.json();
    assert_eq!(on["allow"]["hooks_test"], true);
}

#[tokio::test]
async fn a_test_sends_one_synthetic_event_and_says_how_it_ended() {
    let fake = Fake::new();
    let api = api_with(&fake, testing());
    let reply = api.call(Method::POST, "/api/hooks/test?endpoint=slack&event=stream.available&stream=cam").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let doc = reply.json();
    assert_eq!(doc["outcome"], "delivered");
    assert_eq!(doc["status"], 204);
    assert_eq!(doc["latency_ms"], 7);
    assert_eq!(
        fake.asked(),
        ["test TestRequest { endpoint: \"slack\", event: Some(\"stream.available\"), stream: Some(\"cam\") }"]
    );
}

#[tokio::test]
async fn a_test_names_a_configured_endpoint_and_a_known_event() {
    let fake = Fake::new();
    let api = api_with(&fake, testing());
    assert_eq!(api.call(Method::POST, "/api/hooks/test").await.status, StatusCode::BAD_REQUEST);
    let reply = api.call(Method::POST, "/api/hooks/test?endpoint=nope").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.text(), "endpoint not found");
    // Its own state, for its own second: the pace counts what reached the engine.
    let api = api_with(&fake, testing());
    let reply = api.call(Method::POST, "/api/hooks/test?endpoint=slack&event=bogus").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.text(), "unknown event: bogus");
}

#[tokio::test]
async fn tests_come_at_most_one_a_second() {
    let api = api_with(&Fake::new(), testing());
    let first = api.call(Method::POST, "/api/hooks/test?endpoint=slack").await;
    assert_eq!(first.status, StatusCode::OK);
    let second = api.call(Method::POST, "/api/hooks/test?endpoint=slack").await;
    assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(second.text().contains("at most one a second"), "{}", second.text());
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(api.call(Method::POST, "/api/hooks/test?endpoint=slack").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_flush_drops_one_endpoints_queue_or_every_one() {
    let fake = Fake::new();
    let api = api_with(&fake, Permissions::default());
    let reply = api.call(Method::POST, "/api/hooks/flush?endpoint=slack").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"dropped": 3}));
    assert_eq!(api.call(Method::POST, "/api/hooks/flush").await.status, StatusCode::OK);
    assert_eq!(api.call(Method::POST, "/api/hooks/flush?endpoint=nope").await.status, StatusCode::NOT_FOUND);
    assert_eq!(fake.asked(), ["flush Some(\"slack\")", "flush None", "flush Some(\"nope\")"]);
    let off = api_with(&fake, Permissions { allow_kick: false, ..Permissions::default() });
    let reply = off.call(Method::POST, "/api/hooks/flush").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(reply.text().contains("api.allow_kick"), "{}", reply.text());
    assert_eq!(fake.asked().len(), 3, "a refused flush dropped nothing");
}

#[tokio::test]
async fn each_route_answers_its_own_methods_only() {
    let api = api_with(&Fake::new(), testing());
    for (method, uri) in [
        (Method::POST, "/api/hooks"),
        (Method::DELETE, "/api/hooks"),
        (Method::POST, "/api/hooks/deliveries"),
        (Method::PUT, "/api/hooks/catalog"),
        (Method::GET, "/api/hooks/test"),
        (Method::GET, "/api/hooks/flush"),
        (Method::DELETE, "/api/hooks/flush"),
    ] {
        let reply = api.call(method.clone(), uri).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {uri}");
    }
    assert_eq!(api.call(Method::GET, "/api/hooks/other").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_secret_of_an_endpoint_is_in_no_answer() {
    let fake = Fake::new();
    let api = api_with(&fake, testing());
    let mut seen = String::new();
    for (method, uri) in [
        (Method::GET, "/api/hooks"),
        (Method::GET, "/api/hooks/deliveries?endpoint=slack"),
        (Method::GET, "/api/hooks/catalog"),
        (Method::POST, "/api/hooks/test?endpoint=slack"),
        (Method::POST, "/api/hooks/test?endpoint=slack"),
        (Method::POST, "/api/hooks/flush?endpoint=slack"),
        (Method::POST, "/api/hooks/flush?endpoint=nope"),
        (Method::GET, "/api"),
    ] {
        let reply = api.call(method, uri).await;
        seen.push_str(&reply.text());
        seen.push_str(&format!("{:?}", reply.headers));
    }
    for secret in [URL_TOKEN, HEADER_VALUE, SECRET, "admin:pw", "auth=1", "T0/B0"] {
        assert!(!seen.contains(secret), "{secret} is in an answer: {seen}");
    }
}
