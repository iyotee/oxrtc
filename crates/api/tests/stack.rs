//! `GET /api/stack` on the real router (F21D4): authenticated, the tasks by
//! kind and the oldest ones, the threads, the streams' sources with the age
//! of their last frame, the FFmpeg processes, the panic counter, and the
//! total line go2rtc ends with. No secret in it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::{ProcessProbe, ThreadRow};
use oxrtc_core::{Codec, ConsumerTag, Want};

#[derive(Debug)]
struct Process;

impl ProcessProbe for Process {
    fn resident_bytes(&self) -> Option<u64> {
        Some(100_000_000)
    }
    fn threads(&self) -> Option<Vec<(String, u64)>> {
        None
    }
    fn thread_table(&self) -> Option<Vec<ThreadRow>> {
        Some(vec![
            ThreadRow { id: 11, name: "tokio-rt-worker".into(), cpu_seconds: Some(1.25) },
            ThreadRow { id: 12, name: "oxrtc-log\nforged".into(), cpu_seconds: None },
        ])
    }
}

async fn stack(api: &Api) -> Reply {
    api.call(Method::GET, "/api/stack").await
}

#[tokio::test]
async fn the_stack_is_for_the_authenticated_and_is_not_cached() {
    let api = Api::new();
    let open = api.send(Method::GET, "/api/stack", Vec::new(), None).await;
    assert_eq!(open.status, StatusCode::UNAUTHORIZED);
    let wrong = api.send(Method::GET, "/api/stack", Vec::new(), Some(&basic(USER, "wrong"))).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let reply = stack(&api).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.content_type(), "text/plain; charset=utf-8");
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert_eq!(api.call(Method::POST, "/api/stack").await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn it_ends_with_the_total_of_tasks_and_threads_and_lists_the_named_tasks() {
    let api = Api::build(|s| s.with_process(Arc::new(Process)));
    let task = oxrtc_core::tasks::register("t_stack_kind", "cam1 run 1 rtsp");
    let text = stack(&api).await.text();
    let last = text.lines().last().unwrap();
    assert!(last.starts_with("Total: ") && last.ends_with(" threads"), "{last}");
    let tasks: u64 = last.trim_start_matches("Total: ").split(' ').next().unwrap().parse().unwrap();
    assert!(tasks >= 1, "{last}");
    assert!(last.contains(", 2 threads"), "the thread table's two rows: {last}");
    assert!(text.contains("t_stack_kind 1"), "{text}");
    assert!(text.contains("t_stack_kind cam1 run 1 rtsp"), "{text}");
    assert!(text.contains("tokio-rt-worker") && text.contains("1.25s"), "{text}");
    assert!(!text.contains("oxrtc-log\nforged"), "a thread name has no line break");
    drop(task);
    assert!(!stack(&api).await.text().contains("t_stack_kind"), "a task that ended is gone");
}

#[tokio::test]
async fn a_system_that_cannot_list_threads_says_so() {
    let api = Api::new();
    let text = stack(&api).await.text();
    assert!(text.contains("does not list the process's threads"), "{text}");
    assert!(text.lines().last().unwrap().starts_with("Total: "));
}

#[tokio::test]
async fn a_source_shows_its_state_and_the_age_of_its_last_frame() {
    let api = Api::new();
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    let before = stack(&api).await.text();
    assert!(before.contains("cam sources 1 readers 0"), "{before}");
    assert!(before.contains("state idle last frame never"), "{before}");
    let _reader = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("stack")).await.unwrap();
    assert!(
        eventually(Duration::from_secs(5), || {
            let source = &api.hub.get("cam").unwrap().snapshot().sources[0];
            source.frames > 3 && source.state.as_str() == "running"
        })
        .await,
        "the camera runs"
    );
    let running = stack(&api).await.text();
    assert!(running.contains("state running last frame "), "{running}");
    assert!(running.contains(" ago "), "{running}");
    assert!(running.contains("cam sources 1 readers 1"), "{running}");
    assert!(running.contains("fake") && !running.contains("fake:cam"), "the scheme, never the address: {running}");
    assert!(
        running.contains("\n  stack 1\n") || running.contains("  stack 1"),
        "the reader's kind is counted: {running}"
    );
    assert!(running.contains("source cam run 1 fake"), "the source's task is named: {running}");
}

#[tokio::test]
async fn processes_and_panics_are_listed() {
    let api = Api::new();
    let child = oxrtc_core::children::register(424_243, "t_stack_role");
    let text = stack(&api).await.text();
    assert!(text.contains("pid 424243 t_stack_role up "), "{text}");
    assert!(text.contains("\npanics: "), "{text}");
    assert!(text.contains("last panic at: "), "{text}");
    drop(child);
    assert!(!stack(&api).await.text().contains("424243"));
}

#[tokio::test]
async fn no_secret_reaches_the_stack() {
    let api = Api::build(|s| s.with_process(Arc::new(Process)));
    let _task =
        oxrtc_core::tasks::register("t_secret", "rtsp://admin:hunter2@10.0.0.9/live?password=hunter2 token=hunter2");
    api.factory.add("cam", Script::video(Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam#password=hunter2"]).unwrap();
    let text = stack(&api).await.text();
    assert!(text.contains("t_secret"), "the task is listed: {text}");
    assert!(!text.contains("hunter2"), "{text}");
}
