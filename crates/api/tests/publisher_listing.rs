//! A stream a client publishes into, as the API lists it (F13P1, D80): the
//! `publisher:` source, its state, who holds it, and the entry that names none.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::config;
use oxrtc_core::{Codec, Ingest, IngestConfig, PublishPolicy, PublishRequest, StaticAuthorizer, TrackInfo};

fn ingest(api: &Api) -> Arc<Ingest> {
    Ingest::builder(api.hub.clone())
        .config(IngestConfig::default().with_policy("rtsp", PublishPolicy::Streams))
        .authorizer(Arc::new(StaticAuthorizer::new().loopback_free(true)))
        .build()
}

fn request(path: &str) -> PublishRequest<'_> {
    PublishRequest { protocol: "rtsp", path, peer: "127.0.0.1:50000".parse().unwrap(), credentials: None }
}

#[tokio::test]
async fn a_publisher_source_is_idle_until_a_client_holds_it_then_publishing_with_who() {
    let api = Api::new();
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=publisher:").await.status, StatusCode::OK);
    let idle = api.call(Method::GET, "/api/streams?src=cam").await.json();
    assert_eq!(idle["sources"][0]["url"], "publisher:", "{idle}");
    assert_eq!(idle["sources"][0]["state"], "idle", "{idle}");
    assert!(idle["sources"][0].get("publisher").is_none(), "{idle}");
    assert_eq!(idle["producers"][0], serde_json::json!({"url": "publisher:"}), "{idle}");

    let ingest = ingest(&api);
    let lease = ingest.open(&request("cam")).unwrap();
    lease.sink().set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    let held = api.call(Method::GET, "/api/streams?src=cam").await.json();
    let source = &held["sources"][0];
    assert_eq!(source["state"], "publishing", "{held}");
    assert_eq!(source["publisher"]["protocol"], "rtsp", "{held}");
    assert_eq!(source["publisher"]["remote_addr"], "127.0.0.1:50000", "{held}");
    assert!(source["publisher"].get("user").is_none(), "{held}");
    assert!(source["publisher"]["age_ms"].is_u64(), "{held}");
    assert!(source.get("derived").is_none(), "a file's own source is not derived: {held}");
    assert_eq!(held["producers"][0]["format_name"], "rtsp", "{held}");
    assert_eq!(held["producers"][0]["medias"][0], "video, recvonly, H264", "{held}");

    drop(lease);
    let left = api.call(Method::GET, "/api/streams?src=cam").await.json();
    assert_eq!(left["sources"][0]["state"], "idle", "{left}");
    assert!(left["sources"][0].get("publisher").is_none(), "{left}");
}

#[tokio::test]
async fn the_source_a_publication_added_is_derived_and_goes_with_the_client() {
    let api = Api::new();
    api.factory.add("cam", Script::video(Codec::H264, 10));
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam").await.status, StatusCode::OK);
    let ingest = ingest(&api);
    let lease = ingest.open(&request("cam")).unwrap();
    let held = api.call(Method::GET, "/api/streams?src=cam").await.json();
    let sources = held["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2, "{held}");
    assert_eq!(sources[1]["url"], "publisher:#ingest", "{held}");
    assert_eq!(sources[1]["derived"], true, "an editor that sets the stream again leaves it out: {held}");
    assert_eq!(sources[1]["publisher"]["protocol"], "rtsp", "{held}");
    assert!(sources[0].get("derived").is_none(), "{held}");
    drop(lease);
    let left = api.call(Method::GET, "/api/streams?src=cam").await.json();
    assert_eq!(left["sources"].as_array().unwrap().len(), 1, "{left}");
}

#[test]
fn a_stream_with_no_source_in_the_file_is_a_stream_a_client_publishes_into() {
    // go2rtc's README: `streams: camera1:` and FFmpeg publishes into it.
    let (cfg, warnings) = config::parse("streams:\n  camera1:\n  empty: []\n  yard: rtsp://cam/x\n").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(cfg.streams[0], ("camera1".to_owned(), vec!["publisher:".to_owned()]));
    assert_eq!(cfg.streams[1], ("empty".to_owned(), vec!["publisher:".to_owned()]));
    assert_eq!(cfg.streams[2].1, ["rtsp://cam/x"]);
}
