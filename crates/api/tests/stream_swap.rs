//! `PUT` and `PATCH /api/streams` on a stream that exists change its sources
//! in place (D67): its readers go on, from the new source, and nothing is left
//! behind by many changes in a row.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{Api, Script, eventually};
use oxrtc_core::{Codec, ConsumerTag, Event, Subscription, Want};

async fn frames(sub: &mut Subscription, n: usize) -> Vec<i64> {
    let mut out = Vec::new();
    while out.len() < n {
        match tokio::time::timeout(Duration::from_secs(10), sub.recv())
            .await
            .expect("no frame within 10 s")
            .expect("ended")
        {
            Event::Frame { frame, .. } => out.push(frame.pts),
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
    out
}

#[tokio::test]
async fn a_patch_keeps_the_stream_and_its_reader_and_the_reader_goes_on_with_the_new_source() {
    let api = Api::new();
    api.factory.add("a", Script::video(Codec::H264, 2000));
    api.factory.add("b", Script::video(Codec::H264, 2000));
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:a").await.status, StatusCode::OK);
    let stream = api.hub.get("cam").unwrap();
    let mut reader = stream.subscribe(&Want::all(), ConsumerTag::new("reader")).await.unwrap();
    let before = frames(&mut reader, 15).await;

    assert_eq!(api.call(Method::PATCH, "/api/streams?name=cam&src=fake:b").await.status, StatusCode::OK);
    assert!(Arc::ptr_eq(&stream, &api.hub.get("cam").unwrap()), "the stream is the same");
    assert!(!stream.is_closed());
    let after = frames(&mut reader, 40).await;
    let all: Vec<i64> = before.into_iter().chain(after).collect();
    assert!(all.windows(2).all(|w| w[1] >= w[0]), "dates went back: {all:?}");

    let shown = api.call(Method::GET, "/api/streams?src=cam").await.json();
    assert_eq!(shown["producers"].as_array().unwrap().len(), 1, "{shown}");
    assert_eq!(shown["producers"][0]["url"], "fake:b", "{shown}");
    assert_eq!(shown["consumers"].as_array().unwrap().len(), 1, "the reader is still the one reader: {shown}");

    // A PUT with other sources does the same, a source in both lists kept.
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:b&src=fake:a").await.status, StatusCode::OK);
    frames(&mut reader, 20).await;
    assert!(Arc::ptr_eq(&stream, &api.hub.get("cam").unwrap()));
    assert_eq!(api.hub.get("cam").unwrap().specs().count(), 2);
}

#[tokio::test]
async fn a_delete_still_ends_the_reader_a_patch_would_have_kept() {
    let api = Api::new();
    api.factory.add("a", Script::video(Codec::H264, 2000));
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:a").await.status, StatusCode::OK);
    let mut reader = api.hub.get("cam").unwrap().subscribe(&Want::all(), ConsumerTag::new("reader")).await.unwrap();
    frames(&mut reader, 5).await;
    assert_eq!(api.call(Method::DELETE, "/api/streams?src=cam").await.status, StatusCode::OK);
    let ended = loop {
        if let Err(end) = tokio::time::timeout(Duration::from_secs(10), reader.recv()).await.expect("never ended") {
            break end;
        }
    };
    assert_eq!(ended, oxrtc_core::SubEnd::Closed);
}

#[tokio::test]
async fn many_patches_in_a_row_leave_one_source_and_one_reader() {
    let api = Api::new();
    for key in ["a", "b", "c"] {
        api.factory.add(key, Script::video(Codec::H264, 5000));
    }
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:a").await.status, StatusCode::OK);
    let stream = api.hub.get("cam").unwrap();
    let mut reader = stream.subscribe(&Want::all(), ConsumerTag::new("reader")).await.unwrap();
    frames(&mut reader, 3).await;
    for round in 0..60 {
        let key = ["a", "b", "c"][round % 3];
        let reply = api.call(Method::PATCH, &format!("/api/streams?name=cam&src=fake:{key}")).await;
        assert_eq!(reply.status, StatusCode::OK);
        if round % 15 == 0 {
            frames(&mut reader, 2).await;
        }
    }
    frames(&mut reader, 10).await;
    assert_eq!(stream.snapshot().sources.len(), 1);
    assert_eq!(stream.snapshot().consumers.len(), 1);
    assert_eq!(api.hub.streams().len(), 1);
    drop(reader);
    assert!(eventually(Duration::from_secs(5), || stream.snapshot().consumers.is_empty()).await);
}
