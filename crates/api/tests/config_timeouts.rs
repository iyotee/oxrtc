//! The deadlines the API and the RTSP server held as constants until 0.3.0, and
//! `rtsp.pkt_size`, as keys (P7): each bounded, tested at its limits and
//! against its neighbours, and reaching the router and the listener.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::config::{self, ApiTimeouts, ConfigError};
use oxrtc_api::{ApiState, HEAD_TIMEOUT, IDLE_TIMEOUT, QUICK_TIMEOUT, SLOW_TIMEOUT, ServeLimits};
use oxrtc_core::{Codec, TrackInfo};

fn api_of(yaml: &str) -> ApiTimeouts {
    config::parse(yaml).unwrap().0.api.timeouts
}

#[test]
fn left_out_every_deadline_is_the_constant_of_0_3_0() {
    let t = ApiTimeouts::default();
    assert_eq!((t.head(), t.idle(), t.request(), t.slow()), (HEAD_TIMEOUT, IDLE_TIMEOUT, QUICK_TIMEOUT, SLOW_TIMEOUT));
    assert_eq!(
        (HEAD_TIMEOUT.as_secs(), IDLE_TIMEOUT.as_secs(), QUICK_TIMEOUT.as_secs(), SLOW_TIMEOUT.as_secs()),
        (10, 75, 10, 60)
    );
    assert_eq!(t.serve_limits(ServeLimits::default()), ServeLimits::default());
    let (cfg, warnings) = config::parse("api: {token: t}\nrtsp: {listen: ':0'}\n").unwrap();
    assert!(warnings.is_empty());
    assert_eq!(cfg.api.timeouts, ApiTimeouts::default());
    assert_eq!(
        (
            cfg.rtsp.request_timeout_seconds,
            cfg.rtsp.session_timeout_seconds,
            cfg.rtsp.setup_play_timeout_seconds,
            cfg.rtsp.pkt_size
        ),
        (None, None, None, None)
    );
}

#[test]
fn each_key_reaches_the_listener_and_the_router() {
    let t = api_of(
        "api:\n  head_timeout_seconds: 3\n  idle_timeout_seconds: 120\n  request_timeout_seconds: 7\n  slow_request_timeout_seconds: 90\n",
    );
    assert_eq!((t.head(), t.idle(), t.request(), t.slow()), (s(3), s(120), s(7), s(90)));
    let limits = t.serve_limits(ServeLimits { max_connections: 9, ..ServeLimits::default() });
    assert_eq!((limits.head_timeout, limits.idle_timeout, limits.max_connections), (s(3), s(120), 9));
    // One alone keeps the others' defaults.
    let t = api_of("api:\n  request_timeout_seconds: 2\n");
    assert_eq!((t.request(), t.slow(), t.idle(), t.head()), (s(2), SLOW_TIMEOUT, IDLE_TIMEOUT, HEAD_TIMEOUT));
    let rtsp = config::parse(
        "rtsp:\n  request_timeout_seconds: 4\n  session_timeout_seconds: 30\n  setup_play_timeout_seconds: 2\n  pkt_size: 1400\n",
    )
    .unwrap()
    .0
    .rtsp;
    assert_eq!(
        (rtsp.request_timeout_seconds, rtsp.session_timeout_seconds, rtsp.setup_play_timeout_seconds, rtsp.pkt_size),
        (Some(4), Some(30), Some(2), Some(1400))
    );
}

fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn every_key_is_held_at_its_limits() {
    let max_idle = config::MAX_IDLE_TIMEOUT_SECONDS;
    for (key, low, high) in [
        ("api.head_timeout_seconds", 1, config::MAX_HEAD_TIMEOUT_SECONDS),
        ("api.request_timeout_seconds", 1, config::MAX_REQUEST_TIMEOUT_SECONDS),
        ("api.slow_request_timeout_seconds", config::MIN_SLOW_TIMEOUT_SECONDS, config::MAX_SLOW_TIMEOUT_SECONDS),
        ("api.idle_timeout_seconds", config::MIN_IDLE_TIMEOUT_SECONDS, max_idle),
        ("rtsp.request_timeout_seconds", 1, config::MAX_RTSP_TIMEOUT_SECONDS),
        ("rtsp.session_timeout_seconds", 1, config::MAX_RTSP_TIMEOUT_SECONDS),
        ("rtsp.setup_play_timeout_seconds", 1, config::MAX_RTSP_TIMEOUT_SECONDS),
        ("rtsp.pkt_size", config::MIN_PKT_SIZE, config::MAX_PKT_SIZE),
        ("rtsp.udp_max_payload", config::MIN_UDP_MAX_PAYLOAD, config::MAX_UDP_MAX_PAYLOAD),
        ("rtsp.udp_buffer_kib", 0, config::MAX_UDP_BUFFER_KIB),
    ] {
        let (section, name) = key.split_once('.').unwrap();
        let yaml = |value: &str| format!("{section}:\n  {name}: {value}\n");
        // The slowest deadline needs a connection to outlast it and the HLS wait under it.
        let relaxed = |value: usize| match key {
            "api.slow_request_timeout_seconds" => format!(
                "api:\n  {name}: {value}\n  request_timeout_seconds: 1\n  idle_timeout_seconds: {max_idle}\nhls:\n  max_wait_seconds: 4\n"
            ),
            "api.idle_timeout_seconds" => format!(
                "api:\n  {name}: {value}\n  request_timeout_seconds: 1\n  slow_request_timeout_seconds: 5\nhls:\n  max_wait_seconds: 4\n"
            ),
            "api.request_timeout_seconds" => {
                format!(
                    "api:\n  {name}: {value}\n  slow_request_timeout_seconds: 600\n  idle_timeout_seconds: {max_idle}\n"
                )
            }
            _ => yaml(&value.to_string()),
        };
        for ok in [low, high] {
            assert!(config::parse(&relaxed(ok)).is_ok(), "{key}: {ok}: {:?}", config::parse(&relaxed(ok)).err());
        }
        // A key whose floor is 0 (the OS's own value) has nothing below it.
        for bad in low.checked_sub(1).into_iter().chain([high + 1]) {
            let error = config::parse(&yaml(&bad.to_string())).unwrap_err();
            assert!(
                matches!(&error, ConfigError::Invalid(t) if t.contains(key) && t.contains(&format!("from {low} to {high}"))),
                "{key}: {bad}: {error}"
            );
        }
        for bad in ["soon", "1.5", "-1", "[1]"] {
            assert!(config::parse(&yaml(bad)).is_err(), "{key}: {bad}");
        }
        assert!(config::parse(&yaml("")).is_ok(), "{key}: empty is the default");
    }
}

#[test]
fn the_deadlines_are_held_against_one_another_and_the_hls_wait() {
    for (yaml, says) in [
        // The connection must outlast the slowest request it carries.
        ("api:\n  idle_timeout_seconds: 60\n", "must be longer than api.slow_request_timeout_seconds"),
        ("api:\n  slow_request_timeout_seconds: 100\n", "must be longer than api.slow_request_timeout_seconds"),
        // A slow route must outlast a quick one.
        (
            "api:\n  request_timeout_seconds: 20\n  slow_request_timeout_seconds: 15\n  idle_timeout_seconds: 100\n",
            "is shorter than api.request_timeout_seconds",
        ),
        // A blocking playlist reload waits within the slow deadline.
        ("api:\n  slow_request_timeout_seconds: 30\n", "hls.max_wait_seconds (30) must be shorter"),
        (
            "hls:\n  max_wait_seconds: 55\napi:\n  slow_request_timeout_seconds: 55\n  idle_timeout_seconds: 100\n",
            "hls.max_wait_seconds (55)",
        ),
    ] {
        let error = config::parse(yaml).unwrap_err().to_string();
        assert!(error.contains(says), "{yaml}: {error}");
    }
    assert!(
        config::parse(
            "api:\n  slow_request_timeout_seconds: 56\n  idle_timeout_seconds: 57\nhls:\n  max_wait_seconds: 55\n"
        )
        .is_ok()
    );
}

#[tokio::test]
async fn a_route_that_waits_for_a_source_is_cut_at_the_deadline_the_file_says() {
    let timeouts = api_of("api:\n  request_timeout_seconds: 1\n");
    let api = Api::build(move |s: ApiState| s.with_timeouts(timeouts));
    // A source whose tracks come after 100 s: the probe of `GET /api/streams`
    // waits for them (2 s in these tests, 5 s in the server).
    let script =
        Script { tracks_after: Duration::from_secs(100), ..Script::tracks(vec![TrackInfo::video(Codec::H264)], 10) };
    api.factory.add("slow", script);
    api.hub.upsert("slow", &["fake:slow"]).unwrap();
    let started = Instant::now();
    let reply = api.call(Method::GET, "/api/streams?src=slow&video=all&audio=all").await;
    assert_eq!(reply.status, StatusCode::REQUEST_TIMEOUT, "{}", reply.text());
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_millis(1900),
        "{took:?}: cut at 1 s, not at the default 10 s"
    );
}
