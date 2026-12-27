//! `GET /metrics` on the real router (F21O3, D166): off until the section is
//! on, its own credential and what that credential opens, the limit on a
//! wrong one, the formats, gzip, the filters, the cap, the shared render,
//! the cross-origin list and the listener of its own.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::*;
use oxrtc_api::config::MetricsSection;
use oxrtc_api::{ApiState, Auth, MetricsSource};
use oxrtc_metrics::{Builder, compat};
use tower::ServiceExt;

fn bearer() -> String {
    format!("Bearer {METRICS_TOKEN}")
}

fn api() -> Api {
    Api::build(with_metrics_page)
}

async fn get(api: &Api, uri: &str, authorization: Option<&str>) -> Reply {
    api.send(Method::GET, uri, Vec::new(), authorization).await
}

/// A source that counts how many times a page was built, and says what it is
/// told to.
struct Counting {
    builds: Arc<AtomicUsize>,
    gauges: usize,
}

impl MetricsSource for Counting {
    fn collect(&self, out: &mut Builder) {
        self.builds.fetch_add(1, Ordering::SeqCst);
        for n in 0..self.gauges {
            out.gauge("test_series", "A series.", &[("n", &n.to_string())], 1);
        }
    }
    fn compat(&self, _sessions: bool) -> compat::Input {
        compat::Input::default()
    }
}

fn with_source(section: MetricsSection, source: Arc<dyn MetricsSource>) -> Api {
    Api::build(|s| {
        s.with_metrics(&section, Auth::Credentials { basic: None, bearer: Some(METRICS_TOKEN.into()) }, false, source)
    })
}

#[tokio::test]
async fn there_is_no_page_until_the_section_is_on() {
    let api = Api::new();
    assert_eq!(get(&api, "/metrics", Some(&basic(USER, PASS))).await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&api, "/metrics", None).await.status, StatusCode::UNAUTHORIZED, "behind the API's own check");
}

#[tokio::test]
async fn the_page_has_its_own_credential_and_that_credential_opens_nothing_else() {
    let api = api();
    let none = get(&api, "/metrics", None).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    assert_eq!(none.headers[header::WWW_AUTHENTICATE], "Bearer realm=\"oxrtc metrics\"");
    assert_eq!(get(&api, "/metrics", Some("Bearer wrong")).await.status, StatusCode::UNAUTHORIZED);
    let page = get(&api, "/metrics", Some(&bearer())).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.content_type().starts_with("text/plain; version=0.0.4"), "{}", page.content_type());
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
    assert!(page.text().contains("oxrtc_api_requests_in_flight"), "{}", page.text());
    // The API's own credential reads it, on the API's listener: it can do more.
    assert_eq!(get(&api, "/metrics", Some(&basic(USER, PASS))).await.status, StatusCode::OK);
    // The page's credential reads the page and nothing else.
    for path in ["/api", "/api/streams", "/api/v1/streams", "/api/config", "/debug/pprof/"] {
        let reply = get(&api, path, Some(&bearer())).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    // The API's counters show the requests that were made, by template.
    let page = get(&api, "/metrics", Some(&bearer())).await.text();
    assert!(page.contains("oxrtc_api_requests_total{route=\"/api\",code=\"4xx\"}"), "{page}");
}

#[tokio::test]
async fn a_page_with_no_credential_of_its_own_still_reads_the_apis_and_never_an_open_api() {
    // The API is open (no credential): the page must not become open with it.
    let api = Api::build(|_| {
        let section = MetricsSection { enabled: true, ..Default::default() };
        ApiState::new(common::hub(Arc::new(FakeFactory::default())), "t", Auth::Unauthenticated).with_metrics(
            &section,
            Auth::Credentials { basic: None, bearer: Some(METRICS_TOKEN.into()) },
            false,
            Arc::new(NoSource),
        )
    });
    assert_eq!(get(&api, "/metrics", None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(get(&api, "/metrics", Some(&bearer())).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_wrong_credential_is_refused_five_times_a_minute_and_the_right_one_still_reads() {
    let api = api();
    for attempt in 0..5 {
        let reply = get(&api, "/metrics", Some("Bearer guess")).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }
    let refused = get(&api, "/metrics", Some("Bearer guess")).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.headers.contains_key(header::RETRY_AFTER));
    // The scraper that holds the right credential is not the one that guessed.
    assert_eq!(get(&api, "/metrics", Some(&bearer())).await.status, StatusCode::OK);
}

#[tokio::test]
async fn openmetrics_and_gzip_are_asked_for_by_header_and_a_bad_query_is_a_400() {
    let api = api();
    for _ in 0..3 {
        get(&api, "/api", Some(&basic(USER, PASS))).await;
    }
    let open = api
        .send_with(
            Method::GET,
            "/metrics",
            Vec::new(),
            Some(&bearer()),
            &[(header::ACCEPT, b"application/openmetrics-text; version=1.0.0")],
        )
        .await;
    assert!(open.content_type().starts_with("application/openmetrics-text"), "{}", open.content_type());
    assert!(open.text().ends_with("# EOF\n"), "{}", open.text());
    let zipped = api
        .send_with(Method::GET, "/metrics", Vec::new(), Some(&bearer()), &[(header::ACCEPT_ENCODING, b"gzip")])
        .await;
    assert_eq!(zipped.headers[header::CONTENT_ENCODING], "gzip");
    assert_eq!(&zipped.body[..2], &[0x1f, 0x8b]);
    assert!(zipped.headers[header::VARY].to_str().unwrap().contains("Accept-Encoding"));
    let long = format!("/metrics?path={}", "a".repeat(5000));
    assert_eq!(get(&api, &long, Some(&bearer())).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn gzip_and_the_compat_families_follow_their_keys() {
    let section = MetricsSection { enabled: true, gzip: false, compat: false, ..Default::default() };
    let api = with_source(section, Arc::new(NoSource));
    let reply = api
        .send_with(Method::GET, "/metrics", Vec::new(), Some(&bearer()), &[(header::ACCEPT_ENCODING, b"gzip")])
        .await;
    assert!(!reply.headers.contains_key(header::CONTENT_ENCODING));
    assert!(!reply.text().contains("\npaths "), "{}", reply.text());
    let with = api_default_compat();
    let page = get(&with, "/metrics", Some(&bearer())).await.text();
    assert!(page.contains("\npaths 0\n") || page.contains("paths 0"), "{page}");
}

fn api_default_compat() -> Api {
    with_source(MetricsSection { enabled: true, ..Default::default() }, Arc::new(NoSource))
}

#[tokio::test]
async fn a_filter_leaves_oxrtcs_own_families_out_as_mediamtx_has_none() {
    let api = api_default_compat();
    let whole = get(&api, "/metrics", Some(&bearer())).await.text();
    assert!(whole.contains("oxrtc_api_requests_in_flight"), "{whole}");
    let only = get(&api, "/metrics?type=paths", Some(&bearer())).await.text();
    assert!(!only.contains("oxrtc_"), "{only}");
}

#[tokio::test]
async fn concurrent_scrapes_share_one_render() {
    let builds = Arc::new(AtomicUsize::new(0));
    let api = Arc::new(with_source(
        MetricsSection { enabled: true, cache_ms: 5_000, ..Default::default() },
        Arc::new(Counting { builds: builds.clone(), gauges: 3 }),
    ));
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let api = api.clone();
        tasks.push(tokio::spawn(async move { get(&api, "/metrics", Some(&bearer())).await.status }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap(), StatusCode::OK);
    }
    assert_eq!(builds.load(Ordering::SeqCst), 1, "sixteen scrapes, one page built");
}

#[tokio::test]
async fn the_series_cap_cuts_what_a_client_can_create_and_says_so() {
    let builds = Arc::new(AtomicUsize::new(0));
    let section = MetricsSection { enabled: true, max_series: 20, cache_ms: 0, ..Default::default() };
    let api = with_source(section, Arc::new(Counting { builds, gauges: 500 }));
    let page = get(&api, "/metrics", Some(&bearer())).await.text();
    let kept = page.lines().filter(|l| l.starts_with("test_series{")).count();
    assert!(kept <= 20 && kept > 0, "{kept} kept under a cap of 20");
    let dropped = page.lines().find_map(|l| l.strip_prefix("oxrtc_metrics_series_dropped ")).expect("the loss is said");
    assert!(dropped.parse::<u64>().unwrap() >= 480, "{dropped}");
}

#[tokio::test]
async fn pages_of_the_listed_origins_may_read_it_and_a_preflight_needs_no_credential() {
    let section = MetricsSection {
        enabled: true,
        origin: oxrtc_api::OriginPolicy::from_list(["http://nvr.lan:3000"]).unwrap(),
        ..Default::default()
    };
    let api = with_source(section, Arc::new(NoSource));
    let origin = |value: &'static [u8]| [(header::ORIGIN, value)];
    let listed =
        api.send_with(Method::GET, "/metrics", Vec::new(), Some(&bearer()), &origin(b"http://nvr.lan:3000")).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "http://nvr.lan:3000");
    let other =
        api.send_with(Method::GET, "/metrics", Vec::new(), Some(&bearer()), &origin(b"http://evil.example")).await;
    assert!(!other.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    let preflight = api
        .send_with(
            Method::OPTIONS,
            "/metrics",
            Vec::new(),
            None,
            &[(header::ORIGIN, b"http://nvr.lan:3000"), (header::ACCESS_CONTROL_REQUEST_METHOD, b"GET")],
        )
        .await;
    assert_eq!(preflight.status, StatusCode::NO_CONTENT);
    assert_eq!(preflight.headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "http://nvr.lan:3000");
    // `api.origin` is not what governs this page: the API's routes give that page nothing.
    let api_route =
        api.send_with(Method::GET, "/api", Vec::new(), Some(&basic(USER, PASS)), &origin(b"http://nvr.lan:3000")).await;
    assert!(!api_route.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[tokio::test]
async fn a_listener_of_its_own_serves_the_page_and_nothing_else_with_its_own_credential_only() {
    let hub = common::hub(Arc::new(FakeFactory::default()));
    let section = MetricsSection { enabled: true, listen: "127.0.0.1:0".into(), ..Default::default() };
    let state = ApiState::new(hub, "t", auth()).with_metrics(
        &section,
        Auth::Credentials { basic: None, bearer: Some(METRICS_TOKEN.into()) },
        true,
        Arc::new(NoSource),
    );
    // Not on the API's listener.
    let on_api = oxrtc_api::router(state.clone());
    let reply = on_api
        .oneshot(Request::get("/metrics").header(header::AUTHORIZATION, bearer()).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_ne!(reply.status(), StatusCode::OK, "a page on a listener of its own is not on the API's");
    let own = oxrtc_api::metrics_router(state);
    let call = |path: &'static str, credential: String| {
        let own = own.clone();
        async move {
            let request = Request::get(path).header(header::AUTHORIZATION, credential).body(Body::empty()).unwrap();
            own.oneshot(request).await.unwrap().status()
        }
    };
    assert_eq!(call("/metrics", bearer()).await, StatusCode::OK);
    // The API's credential is not the page's on a listener that is not the API's.
    assert_eq!(call("/metrics", basic(USER, PASS)).await, StatusCode::UNAUTHORIZED);
    assert_eq!(call("/api", bearer()).await, StatusCode::NOT_FOUND);
    assert_eq!(call("/api/streams", basic(USER, PASS)).await, StatusCode::NOT_FOUND);
}
