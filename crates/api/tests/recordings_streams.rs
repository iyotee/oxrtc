//! `GET /api/recordings` and `/api/recordings/segments` (F19 P2): MediaMTX
//! 1.21.3's control API v3 shapes over a catalog, with oxrtc's fields beside.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{StatusCode, header};
use common::*;
use oxrtc_api::PlaybackLimits;
use oxrtc_core::BoxFuture;
use oxrtc_playback::{Catalog, CatalogError, Cut, FileSegment, Media, Range, Span, StreamSummary, WallTime};
use serde_json::{Value, json};

/// A store in memory: stream names and their files.
struct Shelf(Vec<(&'static str, bool, Vec<FileSegment>)>);

fn at(text: &str) -> WallTime {
    WallTime::parse(text.as_bytes()).unwrap()
}

/// `count` files from 12:00:00Z, 4 s apart, the last without a duration.
fn files(count: usize) -> Vec<FileSegment> {
    (0..count)
        .map(|n| FileSegment {
            start: at(&format!("2026-12-01T12:00:{:02}Z", n * 4)),
            duration: (n + 1 < count).then_some(Duration::from_millis(4123)),
        })
        .collect()
}

impl Catalog for Shelf {
    fn knows<'a>(&'a self, stream: &'a str) -> BoxFuture<'a, bool> {
        let known = self.0.iter().any(|(name, ..)| *name == stream);
        Box::pin(async move { known })
    }

    fn streams(&self) -> BoxFuture<'_, Result<Vec<StreamSummary>, CatalogError>> {
        let all = self
            .0
            .iter()
            .map(|(name, recording, files)| StreamSummary {
                name: (*name).to_owned(),
                recording: *recording,
                bytes: 1000 * files.len() as u64,
                segments: files.len(),
                first: files.first().map(|f| f.start),
                last: files.last().map(|f| f.start),
            })
            .collect();
        Box::pin(async move { Ok(all) })
    }

    fn segments<'a>(&'a self, stream: &'a str) -> BoxFuture<'a, Result<Vec<FileSegment>, CatalogError>> {
        let found = self.0.iter().find(|(name, ..)| *name == stream).map(|(.., files)| files.clone());
        Box::pin(async move { Ok(found.unwrap_or_default()) })
    }

    fn list<'a>(&'a self, _stream: &'a str, _range: Range) -> BoxFuture<'a, Result<Vec<Span>, CatalogError>> {
        Box::pin(async { Err(CatalogError::NoSegments) })
    }

    fn get<'a>(&'a self, _stream: &'a str, _cut: &'a Cut) -> BoxFuture<'a, Result<Media, CatalogError>> {
        Box::pin(async { Err(CatalogError::NoSegments) })
    }
}

fn api(shelf: Shelf, max_entries: usize) -> Api {
    Api::build(|state| {
        state
            .with_recordings(Arc::new(shelf))
            .with_playback_limits(PlaybackLimits { max_entries, ..PlaybackLimits::default() })
    })
}

fn shelf() -> Shelf {
    Shelf(vec![("porch", true, files(3)), ("barn", false, files(1)), ("yard", false, Vec::new())])
}

#[tokio::test]
async fn a_server_that_keeps_nothing_lists_no_streams() {
    let api = Api::new();
    let reply = api.call(method("GET"), "/api/recordings").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json; charset=utf-8");
    assert_eq!(reply.json(), json!({"itemCount": 0, "pageCount": 0, "items": []}));
}

#[tokio::test]
async fn the_streams_are_listed_in_name_order_with_mediamtxs_keys_and_oxrtcs() {
    let api = api(shelf(), 10_000);
    let body = api.call(method("GET"), "/api/recordings").await.json();
    assert_eq!((body["itemCount"].clone(), body["pageCount"].clone()), (json!(3), json!(1)));
    let names: Vec<_> = body["items"].as_array().unwrap().iter().map(|i| i["name"].clone()).collect();
    assert_eq!(names, [json!("barn"), json!("porch"), json!("yard")]);
    let porch = &body["items"][1];
    assert_eq!(porch["recording"], true);
    assert_eq!(porch["bytes"], 3000);
    assert_eq!(porch["first"], "2026-12-01T12:00:00Z");
    assert_eq!(porch["segmentCount"], 3);
    assert_eq!(
        porch["segments"],
        json!([
            {"start": "2026-12-01T12:00:00Z", "duration": 4.123},
            {"start": "2026-12-01T12:00:04Z", "duration": 4.123},
            {"start": "2026-12-01T12:00:08Z", "duration": null}
        ])
    );
    assert_eq!(body["items"][2]["first"], Value::Null, "a stream with no file has no first instant");
}

#[tokio::test]
async fn a_page_is_cut_as_mediamtxs_and_a_bad_one_is_refused_in_its_words() {
    let api = api(shelf(), 10_000);
    let body = api.call(method("GET"), "/api/recordings?itemsPerPage=2&page=1").await.json();
    assert_eq!((body["itemCount"].clone(), body["pageCount"].clone()), (json!(3), json!(2)));
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["name"], "yard");
    let past = api.call(method("GET"), "/api/recordings?itemsPerPage=2&page=9").await.json();
    assert_eq!(past["items"], json!([]), "a page past the end is empty, not an error");
    let reply = api.call(method("GET"), "/api/recordings?itemsPerPage=0").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.json(), json!({"status": "error", "error": "invalid items per page"}));
    let reply = api.call(method("GET"), "/api/recordings?page=x").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.json()["error"], r#"strconv.ParseUint: parsing "x": invalid syntax"#);
}

#[tokio::test]
async fn the_files_shown_are_bounded_together_and_the_newest_are_kept() {
    let api = api(Shelf(vec![("a", false, files(3)), ("b", false, files(3))]), 4);
    let body = api.call(method("GET"), "/api/recordings").await.json();
    let shown = |i: usize| body["items"][i]["segments"].as_array().unwrap().len();
    // 3 for the first stream, the last 1 of the second.
    assert_eq!((shown(0), shown(1)), (3, 1));
    assert_eq!(body["items"][1]["segmentCount"], 3, "what the stream has, not what is shown");
    assert_eq!(body["items"][1]["segments"][0]["start"], "2026-12-01T12:00:08Z");
}

#[tokio::test]
async fn the_files_of_a_stream_and_the_pages_of_a_long_one() {
    let api = api(shelf(), 2);
    let reply = api.call(method("GET"), "/api/recordings/segments?src=porch").await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!((body["name"].clone(), body["segmentCount"].clone()), (json!("porch"), json!(3)));
    assert_eq!(body["segments"].as_array().unwrap().len(), 2, "max_entries bounds a page");
    let link = reply.headers.get(header::LINK).unwrap().to_str().unwrap().to_owned();
    assert!(
        link.contains("/api/recordings/segments?src=porch&offset=2&limit=2>") && link.ends_with(r#"rel="next""#),
        "{link}"
    );
    let rest = api.call(method("GET"), "/api/recordings/segments?path=porch&offset=2").await;
    assert_eq!(rest.json()["segments"], json!([{"start": "2026-12-01T12:00:08Z", "duration": null}]));
    assert!(rest.headers.get(header::LINK).is_none());
}

#[tokio::test]
async fn a_stream_with_no_file_answers_an_empty_list_and_an_unknown_one_is_not_configured() {
    let api = api(shelf(), 10_000);
    let reply = api.call(method("GET"), "/api/recordings/segments?src=yard").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"name": "yard", "segmentCount": 0, "segments": []}));
    let reply = api.call(method("GET"), "/api/recordings/segments?src=nobody").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.json(), json!({"status": "error", "error": "path 'nobody' is not configured"}));
    let reply = api.call(method("GET"), "/api/recordings/segments").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "no name");
    let unauthenticated = api.send(method("GET"), "/api/recordings", Vec::new(), None).await;
    assert_eq!(unauthenticated.status, StatusCode::UNAUTHORIZED);
}
