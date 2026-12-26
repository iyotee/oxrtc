//! The route table of `authz::table` and the router agree, both ways (F20-AUTH
//! 3.4): a route with no row, a row with no route, a method the router
//! answers that no row lists and a method a row lists that the router does
//! not answer all fail here, so a lane that adds a route declares its class
//! in the same commit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::RtspToWebSettings;
use oxrtc_api::authz::table::ROWS;

/// The path of every `.route("...", ...)` literal the crate's sources register.
fn registered(dir: &Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            registered(&path, found);
        } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "playback_server.rs" {
            // The playback listener's own router (`/list`, `/get`) checks the
            // API's credential and has no row: its routes are the API's
            // `/api/recordings/list` and `get` under another spelling.
            let text = std::fs::read_to_string(&path).unwrap();
            for (at, _) in text.match_indices(".route(") {
                let after = text.get(at + 7..).unwrap().trim_start();
                if let Some(rest) = after.strip_prefix('"') {
                    found.insert(rest.split('"').next().unwrap().to_owned());
                }
            }
        }
    }
}

fn routed() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    registered(&[env!("CARGO_MANIFEST_DIR"), "src"].iter().collect::<PathBuf>(), &mut found);
    // The metrics page is registered under `metrics.path`, not a literal: its default.
    found.insert("/metrics".to_owned());
    assert!(found.len() >= 60, "{} routes read from the sources", found.len());
    found
}

#[test]
fn every_route_the_sources_register_has_a_class() {
    let classed: BTreeSet<&str> = ROWS.iter().map(|row| row.pattern).collect();
    let missing: Vec<String> = routed().into_iter().filter(|path| !classed.contains(path.as_str())).collect();
    assert!(missing.is_empty(), "routed in crates/api/src with no row in authz/table.rs: {missing:?}");
}

#[test]
fn every_class_has_a_route() {
    let routed = routed();
    let gone: Vec<&str> = ROWS.iter().map(|row| row.pattern).filter(|pattern| !routed.contains(*pattern)).collect();
    assert!(gone.is_empty(), "a row in authz/table.rs whose route is not registered in crates/api/src: {gone:?}");
}

#[test]
fn no_method_is_classed_twice_and_every_one_is_upper_case() {
    let mut seen = BTreeSet::new();
    for row in ROWS {
        assert!(!row.methods.is_empty(), "{}", row.pattern);
        for method in row.methods {
            assert_eq!(*method, method.to_ascii_uppercase(), "{}", row.pattern);
            assert!(seen.insert((*method, row.pattern)), "{method} {} has two rows", row.pattern);
        }
    }
}

/// A request path for `pattern`: every `{x}` is a segment.
fn concrete(pattern: &str) -> String {
    pattern.split('/').map(|s| if s.starts_with('{') { "x" } else { s }).collect::<Vec<_>>().join("/")
}

fn credential(path: &str) -> String {
    if path.starts_with("/debug/pprof") {
        format!("Bearer {PROFILER_TOKEN}")
    } else if path == "/metrics" {
        format!("Bearer {METRICS_TOKEN}")
    } else {
        basic(USER, PASS)
    }
}

/// An API with every optional route group on.
fn everything() -> Api {
    let profiling = |s: oxrtc_api::ApiState| {
        s.with_onvif(std::sync::Arc::new(NullOnvif))
            .with_rtsp_to_web(RtspToWebSettings { enabled: true, ..RtspToWebSettings::default() })
            .with_profiling(
                oxrtc_api::Auth::Credentials { basic: None, bearer: Some(PROFILER_TOKEN.into()) },
                1,
                false,
                None,
                oxrtc_core::CancellationToken::new(),
            )
    };
    Api::build(|s| with_metrics_page(profiling(s)))
}

#[tokio::test]
async fn the_router_answers_the_methods_of_each_row_and_no_other() {
    let api = everything();
    let mut by_pattern: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for row in ROWS {
        by_pattern.entry(row.pattern).or_default().extend(row.methods.iter().copied());
    }
    let mut wrong = Vec::new();
    for (pattern, listed) in by_pattern {
        let path = concrete(pattern);
        let auth = credential(&path);
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            let uri = format!("{path}?src=x");
            let reply = api.send(Method::from_bytes(method.as_bytes()).unwrap(), &uri, Vec::new(), Some(&auth)).await;
            let answered = reply.status != StatusCode::METHOD_NOT_ALLOWED
                && !(reply.status == StatusCode::NOT_FOUND && reply.text() == "not found");
            if answered != listed.contains(method) {
                wrong.push(format!(
                    "{method} {pattern}: row says {}, router status {}",
                    listed.contains(method),
                    reply.status
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
