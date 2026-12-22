//! `profiling.sampler: native` on the real router (F21D3): a plain function
//! with no span in it is in the profile when the build has the native
//! sampler, and the answer is a plain `501` naming the way out when it has
//! not. Run on Linux with `--features oxrtc-diag/sampler` for the first.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::{Auth, ProcessProbe};
use oxrtc_core::{CancellationToken, Codec, ConsumerTag, Want};

/// The capture slot is process-wide: the tests of this file take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TOKEN: &str = "native-tok-1234";

#[derive(Debug)]
struct Process;

impl ProcessProbe for Process {
    fn resident_bytes(&self) -> Option<u64> {
        Some(1)
    }
    fn threads(&self) -> Option<Vec<(String, u64)>> {
        None
    }
}

fn native_api(hz: u32) -> Api {
    Api::build(|s| {
        s.with_profiling(
            Auth::Credentials { basic: None, bearer: Some(TOKEN.into()) },
            60,
            false,
            Some(Arc::new(Process)),
            CancellationToken::new(),
        )
        .with_native_sampler(hz)
    })
}

/// A plain function with no span in it: only a sampler can see it.
#[inline(never)]
fn busy_loop_with_no_span(until: Instant) -> u64 {
    let mut acc = 0_u64;
    while Instant::now() < until {
        for i in 0..10_000_u64 {
            acc = black_box(acc.wrapping_add(i.wrapping_mul(2_654_435_761)));
        }
    }
    acc
}

/// One capture of a second while a thread with no span runs for longer.
async fn capture_with_a_busy_thread(api: &Api, uri: &str) -> Reply {
    // `/api/v1/profile` takes the API's credential, `/debug/pprof` the profiler's own.
    let bearer = if uri.starts_with("/debug/pprof") { format!("Bearer {TOKEN}") } else { basic(USER, PASS) };
    let busy = std::thread::Builder::new()
        .name("native-busy".into())
        .spawn(|| busy_loop_with_no_span(Instant::now() + Duration::from_millis(1700)))
        .unwrap();
    let reply = api.send(Method::GET, uri, Vec::new(), Some(&bearer)).await;
    black_box(busy.join().unwrap());
    reply
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_native_profile_shows_code_with_no_span_or_the_build_says_why_not() {
    let _turn = TURN.lock().await;
    let api = native_api(499);
    let reply = capture_with_a_busy_thread(&api, "/api/v1/profile?seconds=1&format=folded").await;
    if oxrtc_diag::native_available() {
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
        let folded = reply.text();
        assert!(
            folded.lines().any(|l| l.starts_with("thread:native-busy;") && l.contains("busy_loop_with_no_span")),
            "the busy function is in the profile:\n{folded}"
        );
        // The same capture as pprof's own format: the function's name is in its string table.
        let pprof = capture_with_a_busy_thread(&api, "/debug/pprof/profile?seconds=1").await;
        assert_eq!(pprof.status, StatusCode::OK);
        let needle = b"busy_loop_with_no_span";
        assert!(pprof.body.windows(needle.len()).any(|w| w == needle), "named in profile.proto");
    } else {
        assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED, "{}", reply.text());
        assert!(reply.text().contains("profiling.sampler: spans"), "{}", reply.text());
        assert!(!oxrtc_diag::is_capturing());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_hub_is_in_the_native_profile_by_its_functions_and_a_second_capture_waits() {
    let _turn = TURN.lock().await;
    let api = Arc::new(native_api(499));
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut reader = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("prof")).await.unwrap();
    assert!(eventually(Duration::from_secs(5), || api.hub.get("cam").unwrap().snapshot().sources[0].frames > 5).await);
    let drain = tokio::spawn(async move { while reader.recv().await.is_ok() {} });

    let first = {
        let api = api.clone();
        tokio::spawn(async move {
            api.send(Method::GET, "/debug/pprof/profile?seconds=2", Vec::new(), Some(&format!("Bearer {TOKEN}"))).await
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let second = api.send(Method::GET, "/api/v1/profile?seconds=1", Vec::new(), Some(&basic(USER, PASS))).await;
    let first = first.await.unwrap();
    drain.abort();
    if oxrtc_diag::native_available() {
        assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS, "{}", second.text());
        assert!(second.headers.get("retry-after").is_some());
        assert_eq!(first.status, StatusCode::OK, "{}", first.text());
        let named = |needle: &[u8]| first.body.windows(needle.len()).any(|w| w == needle);
        let threads: Vec<String> = String::from_utf8_lossy(&first.body)
            .split(|c: char| c.is_control())
            .filter(|t| t.contains("thread:"))
            .map(str::to_owned)
            .collect();
        assert!(named(b"thread:tokio-rt-worker"), "the runtime workers are rooted by their name; seen: {threads:?}");
        assert!(named(b"oxrtc_core"), "the hub's own functions are in the profile of a running hub");
        let again = api
            .send(Method::GET, "/api/v1/profile?seconds=1&format=folded", Vec::new(), Some(&basic(USER, PASS)))
            .await;
        assert_eq!(again.status, StatusCode::OK, "the slot is free after the first capture");
    } else {
        assert_eq!(first.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(second.status, StatusCode::NOT_IMPLEMENTED);
    }
}
