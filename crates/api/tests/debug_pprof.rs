//! `/debug/pprof` and `GET /api/v1/profile` on the real router (F21D2, D152):
//! the profiler's own credential, one capture at a time, the longest capture,
//! the heap profile read from a hub with a running camera, the program's name
//! and never its arguments, the cut by the shutdown, and a listener of its
//! own with its per-address limit.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::{ApiState, Auth, ProcessProbe, ServeLimits};
use oxrtc_core::{CancellationToken, Codec, ConsumerTag, Want};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing_subscriber::layer::SubscriberExt;

const PROFILER_TOKEN: &str = "prof-tok-1234";

/// The profiler's span layer is global and its capture one at a time: the
/// tests of this file take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static SUBSCRIBER: Once = Once::new();

fn install() {
    SUBSCRIBER.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(oxrtc_diag::layer())).unwrap();
    });
}

fn profiler_auth() -> Auth {
    Auth::Credentials { basic: None, bearer: Some(PROFILER_TOKEN.into()) }
}

fn bearer() -> String {
    format!("Bearer {PROFILER_TOKEN}")
}

#[derive(Debug)]
struct Process;

impl ProcessProbe for Process {
    fn resident_bytes(&self) -> Option<u64> {
        Some(500_000_000)
    }
    fn threads(&self) -> Option<Vec<(String, u64)>> {
        Some(vec![("tokio-runtime-worker".into(), 4), ("oxrtc-log".into(), 1)])
    }
}

fn api_with(max_seconds: usize, shutdown: CancellationToken) -> Api {
    Api::build(|s| s.with_profiling(profiler_auth(), max_seconds, false, Some(Arc::new(Process)), shutdown))
}

async fn get(api: &Api, uri: &str, authorization: &str) -> Reply {
    api.send(Method::GET, uri, Vec::new(), Some(authorization)).await
}

#[tokio::test]
async fn the_routes_do_not_exist_until_the_section_is_on() {
    let api = Api::new();
    assert_eq!(get(&api, "/debug/pprof/", &basic(USER, PASS)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&api, "/api/v1/profile?seconds=1", &basic(USER, PASS)).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_profiler_has_its_own_credential_and_the_apis_does_not_open_it() {
    let api = api_with(60, CancellationToken::new());
    for path in ["/debug/pprof/", "/debug/pprof/heap?debug=1", "/debug/pprof/cmdline"] {
        let denied = api.send(Method::GET, path, Vec::new(), None).await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(denied.headers.get(header::WWW_AUTHENTICATE).is_some(), "{path}");
        let by_api = get(&api, path, &basic(USER, PASS)).await;
        assert_eq!(by_api.status, StatusCode::UNAUTHORIZED, "the API's credential is not the profiler's: {path}");
        let wrong = get(&api, path, "Bearer wrong-token").await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(get(&api, path, &bearer()).await.status, StatusCode::OK, "{path}");
    }
    // The other way round: the profiler's token does not open the API.
    assert_eq!(get(&api, "/api/streams", &bearer()).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_capture_longer_than_the_longest_or_not_a_number_is_refused_before_it_starts() {
    let api = api_with(60, CancellationToken::new());
    for bad in ["seconds=61", "seconds=abc", "seconds=-3", "seconds=1.5"] {
        let reply = get(&api, &format!("/debug/pprof/profile?{bad}"), &bearer()).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{bad}: {}", reply.text());
        assert!(!reply.text().contains("abc"), "the value is not quoted back: {}", reply.text());
    }
    let short = api_with(5, CancellationToken::new());
    assert_eq!(get(&short, "/debug/pprof/profile?seconds=6", &bearer()).await.status, StatusCode::BAD_REQUEST);
    assert!(!oxrtc_diag::is_capturing(), "a refused request starts no capture");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capture_is_a_pprof_profile_that_names_the_hot_paths_and_a_second_one_waits() {
    let _turn = TURN.lock().await;
    install();
    let api = Arc::new(api_with(60, CancellationToken::new()));
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut reader = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("prof")).await.unwrap();
    assert!(eventually(Duration::from_secs(5), || api.hub.get("cam").unwrap().snapshot().sources[0].frames > 5).await);

    let first = {
        let api = api.clone();
        tokio::spawn(async move { get(&api, "/debug/pprof/profile?seconds=2", &bearer()).await })
    };
    assert!(eventually(Duration::from_secs(3), oxrtc_diag::is_capturing).await, "the capture started");
    let second = get(&api, "/debug/pprof/profile?seconds=1", &bearer()).await;
    assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS, "{}", second.text());
    let wait: u64 = second.headers.get(header::RETRY_AFTER).expect("Retry-After").to_str().unwrap().parse().unwrap();
    assert!((1..=3).contains(&wait), "Retry-After {wait}");
    let again = get(&api, "/api/v1/profile?seconds=1&format=top", &basic(USER, PASS)).await;
    assert_eq!(again.status, StatusCode::TOO_MANY_REQUESTS, "the extra route shares the one capture");

    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        let _ = tokio::time::timeout(Duration::from_millis(50), reader.recv()).await;
    }
    let profile = first.await.unwrap();
    assert_eq!(profile.status, StatusCode::OK, "{}", profile.text());
    assert_eq!(profile.content_type(), "application/octet-stream");
    assert_eq!(profile.headers.get(header::CONTENT_DISPOSITION).unwrap(), "attachment; filename=\"profile\"");
    let body = String::from_utf8_lossy(&profile.body).into_owned();
    for name in ["busy", "nanoseconds", "hub_publish", "api_request:/debug/pprof/profile"] {
        assert!(body.contains(name), "{name} is in the profile");
    }
    assert!(!oxrtc_diag::is_capturing(), "the capture is over");
    let free = get(&api, "/debug/pprof/profile?seconds=1", &bearer()).await;
    assert_eq!(free.status, StatusCode::OK, "a new capture starts once the first ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_extra_route_writes_folded_stacks_and_a_table_for_curl() {
    let _turn = TURN.lock().await;
    install();
    let api = api_with(60, CancellationToken::new());
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    // A reader keeps the camera running: a source nobody reads is stopped.
    let _reader = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("prof")).await.unwrap();
    let folded = get(&api, "/api/v1/profile?seconds=1&format=folded", &basic(USER, PASS)).await;
    assert_eq!(folded.status, StatusCode::OK, "{}", folded.text());
    assert!(folded.content_type().starts_with("text/plain"));
    assert!(folded.text().lines().any(|l| l.starts_with("hub_publish")), "{}", folded.text());
    let top = get(&api, "/api/v1/profile?seconds=1&format=top", &basic(USER, PASS)).await;
    assert!(top.text().contains("self_ns"), "{}", top.text());
    let bad = get(&api, "/api/v1/profile?seconds=1&format=svg", &basic(USER, PASS)).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(get(&api, "/api/v1/profile", &bearer()).await.status, StatusCode::UNAUTHORIZED, "the API's credential");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_heap_profile_says_which_owner_holds_the_memory() {
    let api = api_with(60, CancellationToken::new());
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    // A reader that never reads: its queue fills.
    let _idle = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("idle")).await.unwrap();
    assert!(eventually(Duration::from_secs(5), || api.hub.get("cam").unwrap().memory().queues.bytes > 0).await);

    let text = get(&api, "/debug/pprof/heap?debug=1", &bearer()).await;
    assert_eq!(text.status, StatusCode::OK);
    let body = text.text();
    assert!(body.contains("stream cam;gop cache"), "{body}");
    assert!(body.contains("stream cam;consumer queues"), "{body}");
    assert!(body.contains("process;unattributed"), "the resident memory beside the accounts: {body}");
    let total: u64 = body
        .lines()
        .find(|l| l.contains("total ("))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap();
    assert_eq!(total, 500_000_000, "the accounts and the remainder add up to the process's resident memory: {body}");

    let proto = get(&api, "/debug/pprof/heap", &bearer()).await;
    assert_eq!(proto.content_type(), "application/octet-stream");
    let bytes = String::from_utf8_lossy(&proto.body).into_owned();
    for name in ["inuse_space", "inuse_objects", "gop cache", "consumer queues"] {
        assert!(bytes.contains(name), "{name} in the pprof heap");
    }
}

#[tokio::test]
async fn cmdline_names_the_program_and_never_its_arguments_and_the_rest_answers_what_exists() {
    let api = api_with(60, CancellationToken::new());
    let cmdline = get(&api, "/debug/pprof/cmdline", &bearer()).await;
    assert_eq!(cmdline.status, StatusCode::OK);
    let program = std::env::args_os().next().map(std::path::PathBuf::from).unwrap();
    assert_eq!(cmdline.text(), program.file_name().unwrap().to_string_lossy());
    assert!(!cmdline.text().contains(' ') && !cmdline.text().contains('\0'), "one word: {}", cmdline.text());

    let threads = get(&api, "/debug/pprof/threadcreate", &bearer()).await;
    assert!(threads.text().starts_with("threadcreate profile: total 5\n"), "{}", threads.text());
    assert_eq!(get(&api, "/debug/pprof/symbol", &bearer()).await.text(), "num_symbols: 0\n");
    let slashless = get(&api, "/debug/pprof", &bearer()).await;
    assert_eq!(slashless.status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(slashless.headers.get(header::LOCATION).unwrap(), "pprof/", "relative, so a base_path in front stays");
    let index = get(&api, "/debug/pprof/", &bearer()).await;
    assert!(index.content_type().starts_with("text/html") && index.text().contains("heap"), "{}", index.text());
    for (path, says) in [
        ("allocs", "/debug/pprof/heap"),
        ("goroutine", "threadcreate"),
        ("block", "profile"),
        ("mutex", "profile"),
        ("trace", "profile?seconds"),
    ] {
        let reply = get(&api, &format!("/debug/pprof/{path}"), &bearer()).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert!(reply.text().contains(says), "{path} says what oxrtc has instead: {}", reply.text());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shutdown_ends_a_capture_cleanly() {
    let _turn = TURN.lock().await;
    install();
    let shutdown = CancellationToken::new();
    let api = Arc::new(api_with(60, shutdown.clone()));
    let started = Instant::now();
    let capture = {
        let api = api.clone();
        tokio::spawn(async move { get(&api, "/debug/pprof/profile?seconds=30", &bearer()).await })
    };
    assert!(eventually(Duration::from_secs(3), oxrtc_diag::is_capturing).await);
    shutdown.cancel();
    let reply = tokio::time::timeout(Duration::from_secs(5), capture).await.expect("cut by the shutdown").unwrap();
    assert_eq!(reply.status, StatusCode::OK);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert!(!oxrtc_diag::is_capturing());
}

#[tokio::test]
async fn a_listener_of_its_own_serves_the_profiler_alone_with_the_listeners_limits() {
    let dedicated = Api::build(|s| s.with_profiling(profiler_auth(), 60, true, None, CancellationToken::new()));
    assert_eq!(
        get(&dedicated, "/debug/pprof/", &basic(USER, PASS)).await.status,
        StatusCode::NOT_FOUND,
        "not on the API when it has a listener of its own"
    );

    let state = ApiState::new(dedicated.hub.clone(), "v", auth()).with_profiling(
        profiler_auth(),
        60,
        true,
        None,
        CancellationToken::new(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let limits = ServeLimits { max_connections: 8, max_connections_per_ip: 1, ..ServeLimits::default() };
    tokio::spawn(oxrtc_api::serve_with_limits(listener, oxrtc_api::profiler_router(state), cancel.clone(), limits));

    let mut first = TcpStream::connect(addr).await.unwrap();
    let request = |auth: &str, path: &str| {
        format!("GET {path} HTTP/1.1\r\nHost: x\r\nAuthorization: {auth}\r\nConnection: keep-alive\r\n\r\n")
    };
    first.write_all(request(&bearer(), "/debug/pprof/cmdline").as_bytes()).await.unwrap();
    let mut buf = [0u8; 1024];
    let n = tokio::time::timeout(Duration::from_secs(3), first.read(&mut buf)).await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"), "{}", String::from_utf8_lossy(&buf[..n]));
    first.write_all(request(&basic(USER, PASS), "/api").as_bytes()).await.unwrap();
    let n = tokio::time::timeout(Duration::from_secs(3), first.read(&mut buf)).await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 404"), "the API is not on this listener");

    let mut second = TcpStream::connect(addr).await.unwrap();
    let _ = second.write_all(request(&bearer(), "/debug/pprof/cmdline").as_bytes()).await;
    let closed = tokio::time::timeout(Duration::from_secs(3), second.read(&mut buf)).await;
    assert!(
        matches!(closed, Ok(Ok(0)) | Ok(Err(_))),
        "a second connection from the same address is let go: {closed:?}"
    );
    cancel.cancel();
}

#[derive(Debug)]
struct Fixed;

impl oxrtc_core::host_memory::HostMemory for Fixed {
    fn read(&self) -> Option<oxrtc_core::host_memory::HostReading> {
        Some(oxrtc_core::host_memory::HostReading {
            limit: 8 << 30,
            available: 6 << 30,
            source: oxrtc_core::host_memory::MemorySource::CgroupV2,
        })
    }
}

#[tokio::test]
async fn bytes_the_output_budget_holds_outside_any_queue_are_the_budgets_own_account() {
    let api = api_with(60, CancellationToken::new());
    let budget =
        oxrtc_core::memory::MemoryBudget::new(oxrtc_core::memory::BudgetSize::Bytes(64 << 20), Box::new(Fixed));
    assert!(api.hub.set_output_memory(budget.clone()));
    // An HLS window's holder: bytes counted in the budget, in no queue.
    let mut window = budget.hold();
    window.set(3_000_000);
    let body = get(&api, "/debug/pprof/heap?debug=1", &bearer()).await.text();
    let line = body.lines().find(|l| l.ends_with("api.output_memory;held outside queues")).expect(&body);
    assert_eq!(line.split_whitespace().next(), Some("3000000"), "{body}");
    drop(window);
    let after = get(&api, "/debug/pprof/heap?debug=1", &bearer()).await.text();
    assert!(!after.contains("held outside queues"), "an account that holds nothing is not listed: {after}");
}
