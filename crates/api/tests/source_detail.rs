//! What a source says of its connection reaches `GET /api/streams`: go2rtc's
//! `protocol` and `remote_addr` on the producer, oxrtc's `transport`,
//! `rtp_packets`, `rtp_lost`, `rtcp_packets` and `jitter_ms` on the source, and
//! nothing at all from a source that has nothing to say.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_core::{Codec, ConsumerTag, SourceDetail, Want};
use serde_json::json;

fn detail() -> SourceDetail {
    SourceDetail {
        peer: Some("192.168.1.10:554".into()),
        protocol: Some("rtsp+tcp".into()),
        transport: Some("tcp".into()),
        packets: 1234,
        lost: 5,
        control_packets: 7,
        jitter_us: 7_470,
        udp: None,
        fallback: None,
    }
}

#[tokio::test]
async fn a_connected_source_lists_its_protocol_peer_and_counters() {
    let api = Api::new();
    api.factory.add("cam1", Script { detail: Some(detail()), ..Script::video(Codec::H264, 1000) });
    api.factory.add("plain", Script::video(Codec::H264, 1000));
    let put = "/api/streams?name=cam&src=fake://admin:pw@cam1/live&src=fake:plain";
    assert_eq!(api.call(Method::PUT, put).await.status, StatusCode::OK);
    let stream = api.hub.get("cam").unwrap();
    let mut viewer = stream.subscribe(&Want::from_query("video").unwrap(), ConsumerTag::new("test")).await.unwrap();
    for _ in 0..4 {
        viewer.recv().await.unwrap();
    }
    let info = api.call(Method::GET, "/api/streams?src=cam").await.json();
    let producer = &info["producers"][0];
    assert_eq!(producer["url"], "fake://***@cam1/live");
    assert_eq!((&producer["protocol"], &producer["remote_addr"]), (&json!("rtsp+tcp"), &json!("192.168.1.10:554")));
    let source = &info["sources"][0];
    assert_eq!(source["transport"], "tcp");
    assert_eq!(
        (&source["rtp_packets"], &source["rtp_lost"], &source["rtcp_packets"], &source["jitter_ms"]),
        (&json!(1234), &json!(5), &json!(7), &json!(7.47))
    );
    // A source that says nothing has none of these, as go2rtc's other producers.
    let plain = &info["producers"][1];
    assert!(plain.get("protocol").is_none() && plain.get("remote_addr").is_none(), "{plain}");
    let source = &info["sources"][1];
    for key in ["transport", "rtp_packets", "rtp_lost", "rtcp_packets", "jitter_ms"] {
        assert!(source.get(key).is_none(), "{key}: {source}");
    }
}

/// An idle source is its `url` alone as a producer, whatever its driver says.
#[tokio::test]
async fn an_idle_source_is_its_url_alone() {
    let api = Api::new();
    api.factory.add("cam", Script { detail: Some(detail()), ..Script::video(Codec::H264, 10) });
    assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:cam").await.status, StatusCode::OK);
    let info = api.call(Method::GET, "/api/streams?src=cam").await.json();
    assert_eq!(info["producers"][0], json!({"url": "fake:cam"}));
}

/// The automatic transport's switch is shown while it lasts (F13C3), and a
/// source that did not switch has no such key.
#[tokio::test]
async fn a_switched_transport_says_why_and_a_plain_one_says_nothing() {
    let api = Api::new();
    let switched = SourceDetail { fallback: Some("udp: no packet in 3000 ms".into()), ..detail() };
    api.factory.add("cam1", Script { detail: Some(switched), ..Script::video(Codec::H264, 1000) });
    api.factory.add("cam2", Script { detail: Some(detail()), ..Script::video(Codec::H264, 1000) });
    let put = "/api/streams?name=cam&src=fake:cam1&src=fake:cam2";
    assert_eq!(api.call(Method::PUT, put).await.status, StatusCode::OK);
    let stream = api.hub.get("cam").unwrap();
    let mut viewer = stream.subscribe(&Want::from_query("video").unwrap(), ConsumerTag::new("test")).await.unwrap();
    for _ in 0..4 {
        viewer.recv().await.unwrap();
    }
    let info = api.call(Method::GET, "/api/streams?src=cam").await.json();
    assert_eq!(info["sources"][0]["transport_fallback"], "udp: no packet in 3000 ms");
    assert!(info["sources"][1].get("transport_fallback").is_none(), "{}", info["sources"][1]);
}
