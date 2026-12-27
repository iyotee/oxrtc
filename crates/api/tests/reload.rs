//! `POST` and `GET /api/reload` (F22RL1): off unless the file allows them,
//! one at a time, throttled, answered with the engine's report.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{ReloadAsk, ReloadHandle, ReloadReport};

fn allowed() -> Permissions {
    Permissions { reload: true, ..Permissions::default() }
}

/// A stand-in for the binary's reload task: answers every ask with a report
/// that names the number of the run, after `work`, and records it as the
/// task does.
fn engine(handle: &ReloadHandle, mut asks: tokio::sync::mpsc::Receiver<ReloadAsk>, work: Duration) -> Arc<AtomicUsize> {
    let runs = Arc::new(AtomicUsize::new(0));
    let (counted, handle) = (runs.clone(), handle.clone());
    tokio::spawn(async move {
        while let Some(ask) = asks.recv().await {
            tokio::time::sleep(work).await;
            let n = counted.fetch_add(1, Ordering::SeqCst) + 1;
            let report = ReloadReport {
                at: n as u64,
                trigger: "api".into(),
                check: ask.check,
                ok: true,
                applied: vec![format!("streams.s{n}")],
                ..ReloadReport::default()
            };
            if !ask.check {
                handle.record(report.clone());
            }
            let _ = ask.reply.send(report);
        }
    });
    runs
}

fn api_with(interval: Duration, work: Duration, permissions: Permissions) -> (Api, ReloadHandle, Arc<AtomicUsize>) {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let handle = ReloadHandle::new(tx, interval);
    let runs = engine(&handle, rx, work);
    let state = handle.clone();
    (Api::build(move |s| s.with_permissions(permissions).with_reloader(state)), handle, runs)
}

#[tokio::test]
async fn both_routes_are_off_by_default_and_name_their_key() {
    let (api, _, runs) = api_with(Duration::ZERO, Duration::ZERO, Permissions::default());
    for method in [Method::POST, Method::GET] {
        let reply = api.call(method.clone(), "/api/reload").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method}");
        assert!(reply.text().contains("api.allow_reload"), "{}", reply.text());
    }
    assert_eq!(runs.load(Ordering::SeqCst), 0, "nothing was asked");
}

#[tokio::test]
async fn without_a_reload_task_the_routes_answer_501() {
    let api = Api::build(|s| s.with_permissions(allowed()));
    assert_eq!(api.call(Method::POST, "/api/reload").await.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(api.call(Method::GET, "/api/reload").await.status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn a_reload_is_answered_with_the_engines_report_and_kept() {
    let (api, _, runs) = api_with(Duration::ZERO, Duration::ZERO, allowed());
    assert_eq!(api.call(Method::GET, "/api/reload").await.json(), serde_json::Value::Null, "none yet");
    let reply = api.call(Method::POST, "/api/reload").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let report = reply.json();
    assert_eq!(report["applied"][0], "streams.s1");
    assert_eq!(report["check"], false);
    assert_eq!(api.call(Method::GET, "/api/reload").await.json()["applied"][0], "streams.s1");
    assert_eq!(api.call(Method::GET, "/api").await.json()["reload"]["applied"][0], "streams.s1");
    assert_eq!(runs.load(Ordering::SeqCst), 1, "a GET starts nothing");
    // A check is answered and not kept as the last reload.
    let reply = api.call(Method::POST, "/api/reload?check").await;
    assert_eq!(reply.json()["check"], true);
    assert_eq!(api.call(Method::GET, "/api/reload").await.json()["applied"][0], "streams.s1");
}

#[tokio::test]
async fn get_api_shows_the_reload_only_where_the_api_lets_one() {
    let (api, ..) = api_with(Duration::ZERO, Duration::ZERO, Permissions::default());
    let info = api.call(Method::GET, "/api").await.json();
    assert!(info.get("reload").is_none(), "{info}");
    assert_eq!(info["allow"]["reload"], false);
    let (api, ..) = api_with(Duration::ZERO, Duration::ZERO, allowed());
    let info = api.call(Method::GET, "/api").await.json();
    assert_eq!(info["allow"]["reload"], true);
    assert_eq!(info["reload"], serde_json::Value::Null);
}

#[tokio::test]
async fn a_second_reload_while_one_runs_is_409() {
    let (api, _, runs) = api_with(Duration::ZERO, Duration::from_millis(300), allowed());
    let (first, second) = tokio::join!(api.call(Method::POST, "/api/reload"), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        api.call(Method::POST, "/api/reload").await
    });
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::CONFLICT, "{}", second.text());
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_reload_asked_too_soon_is_429_with_retry_after() {
    let (api, _, runs) = api_with(Duration::from_millis(400), Duration::ZERO, allowed());
    assert_eq!(api.call(Method::POST, "/api/reload").await.status, StatusCode::OK);
    let soon = api.call(Method::POST, "/api/reload").await;
    assert_eq!(soon.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(soon.headers.get(header::RETRY_AFTER).and_then(|v| v.to_str().ok()), Some("1"));
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(api.call(Method::POST, "/api/reload").await.status, StatusCode::OK);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_storm_of_requests_runs_at_most_one_per_interval_and_the_ring_stays_bounded() {
    let (api, handle, runs) = api_with(Duration::from_secs(30), Duration::ZERO, allowed());
    let mut answered = 0;
    for _ in 0..500 {
        match api.call(Method::POST, "/api/reload").await.status {
            StatusCode::OK => answered += 1,
            StatusCode::TOO_MANY_REQUESTS => {}
            other => panic!("{other}"),
        }
    }
    assert_eq!((answered, runs.load(Ordering::SeqCst)), (1, 1));
    assert!(handle.history().len() <= oxrtc_api::REPORTS_KEPT);
}

#[tokio::test]
async fn the_ring_keeps_the_last_sixteen_and_history_lists_them_oldest_first() {
    let (api, handle, _) = api_with(Duration::ZERO, Duration::ZERO, allowed());
    for n in 0..40u64 {
        handle.record(ReloadReport { at: n, ..ReloadReport::default() });
    }
    let all = api.call(Method::GET, "/api/reload?history").await.json();
    let at: Vec<u64> = all.as_array().unwrap().iter().map(|r| r["at"].as_u64().unwrap()).collect();
    assert_eq!(at, (24..40).collect::<Vec<_>>());
    assert_eq!(api.call(Method::GET, "/api/reload").await.json()["at"], 39);
}
