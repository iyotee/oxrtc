//! `docs/API.md` held to the router and to `openapi.yaml` both ways (M5
//! F9): every operation the page documents (`### \`METHOD /path\``) is
//! in the OpenAPI file and answered by the router, every operation of the
//! OpenAPI file and every route the router serves is on the page, and the
//! web interface's table lists exactly the files the binary serves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;

use axum::http::{Method, StatusCode};
use common::*;
use serde_norway::Value;

fn page() -> String {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "docs", "API.md"].iter().collect();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The operations the page documents, `(method, path)` in the OpenAPI
/// file's spelling (lower-case method).
fn documented(page: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for line in page.lines() {
        let Some(heading) = line.strip_prefix("### `") else { continue };
        let Some((operation, _)) = heading.split_once('`') else { continue };
        let (method, path) = operation.split_once(' ').unwrap_or_else(|| panic!("not METHOD /path: {line}"));
        assert!(
            path.starts_with("/api")
                || is_shim(path)
                || is_profiler(path)
                || is_v3(path)
                || is_onvif(path)
                || is_playback(path)
                || is_mediamtx_layout(path),
            "{line}"
        );
        assert!(found.insert((method.to_ascii_lowercase(), path.to_owned())), "{line} documented twice");
    }
    assert!(found.len() >= 37, "{} operations on the page", found.len());
    found
}

/// A route of the profiler (F21D2) or the metrics page (F21O3): outside
/// `/api`, the spelling their tools use, and not in the OpenAPI file (a tool
/// on its own credential).
fn is_profiler(path: &str) -> bool {
    path.starts_with("/debug/pprof") || path == "/metrics"
}

/// A route of the ONVIF device (F18 OVC3, D199): SOAP over POST with a
/// credential of its own, not in the OpenAPI file.
fn is_onvif(path: &str) -> bool {
    path == "/onvif" || path.starts_with("/onvif/")
}

/// A route of MediaMTX's WebRTC URL layout (F11 WHIPR3): the stream is the
/// first segment (`/{name}/whip`), outside `/api`, not in the OpenAPI file.
fn is_mediamtx_layout(path: &str) -> bool {
    path.starts_with("/{name}")
}

/// A route of the playback listener (F19): MediaMTX's own `/list` and `/get`
/// with no prefix, the API's `/api/recordings/list` and `get` under another
/// spelling, so the OpenAPI file of the API does not repeat them.
fn is_playback(path: &str) -> bool {
    matches!(path, "/list" | "/get")
}

/// A route of MediaMTX's control API (F21C3): outside `/api`, MediaMTX's own
/// spelling, described by MediaMTX's `api/openapi.yaml` and not by oxrtc's.
fn is_v3(path: &str) -> bool {
    path.starts_with("/v3/")
}

/// An RTSPtoWeb route (HASSHM1): outside `/api`, RTSPtoWeb's own spelling.
fn is_shim(path: &str) -> bool {
    path == "/static"
        || path == "/streams"
        || path == "/stream"
        || path == "/schema.json"
        || path.starts_with("/stream/")
        || path.starts_with("/streams/")
}

/// A `ROUTES` entry of the RTSPtoWeb routes (`/stream/x/channel/0/add`) as
/// the page spells it (`/stream/{id}/channel/{channel}/add`).
fn shim_template(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/stream/receiver/").or_else(|| path.strip_prefix("/stream/codec/")) {
        return path.replace(rest, "{id}");
    }
    match path.strip_prefix("/stream/x/") {
        Some(rest) => match rest.strip_prefix("channel/0") {
            Some(tail) => format!("/stream/{{id}}/channel/{{channel}}{tail}"),
            None => format!("/stream/{{id}}/{rest}"),
        },
        None => path.to_owned(),
    }
}

async fn described(api: &Api) -> BTreeSet<(String, String)> {
    let reply = api.call(Method::GET, "/api/openapi.yaml").await;
    assert_eq!(reply.status, StatusCode::OK);
    let doc: Value = serde_norway::from_str(&reply.text()).unwrap();
    let Value::Mapping(paths) = &doc["paths"] else { panic!("no paths") };
    let mut found = BTreeSet::new();
    for (path, operations) in paths {
        let Value::Mapping(operations) = operations else { panic!("{path:?}") };
        for method in operations.keys().filter_map(Value::as_str).filter(|m| *m != "parameters") {
            found.insert((method.to_owned(), path.as_str().unwrap().to_owned()));
        }
    }
    found
}

/// A `ROUTES` entry of the native v1 API (`/api/v1/streams/x/restart`) as the
/// page spells it (`/api/v1/streams/{name}/restart`).
fn v1_template(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/api/v1/config/streams/") {
        return format!("/api/v1/config/streams/{{name}}{}", rest.strip_prefix("x").unwrap_or(rest));
    }
    match path.strip_prefix("/api/v1/streams/") {
        Some(rest) => format!("/api/v1/streams/{{name}}{}", rest.strip_prefix("x").unwrap_or(rest)),
        None => path.to_owned(),
    }
}

/// The router's routes, as `tests/openapi.rs` reads them: `ROUTES`, the
/// HLS session's (read with its id) and the description itself.
fn routed() -> BTreeSet<(String, String)> {
    let mut found: BTreeSet<(String, String)> = ROUTES
        .iter()
        .filter(|(_, uri)| uri.starts_with("/api") || is_shim(uri.split('?').next().unwrap()))
        .map(|(method, uri)| {
            let path = uri.split('?').next().unwrap();
            (method.to_ascii_lowercase(), shim_template(&v1_template(path)))
        })
        .collect();
    for path in [
        "/api/hls/playlist.m3u8",
        "/api/hls/init.mp4",
        "/api/hls/segment.m4s",
        "/api/hls/segment.ts",
        "/api/hls/part.m4s",
        "/api/hls/part.ts",
        "/api/hls/manifest.mpd",
        "/api/stream.m3u8",
        "/api/stream.mpd",
        "/api/openapi.yaml",
    ] {
        found.insert(("get".into(), path.into()));
    }
    found.insert(("get".into(), "/api/login".into()));
    found.insert(("post".into(), "/api/login".into()));
    found.insert(("post".into(), "/api/logout".into()));
    found.insert(("get".into(), "/api/auth/whoami".into()));
    found.insert(("patch".into(), "/api/webrtc/{id}".into()));
    found.insert(("delete".into(), "/api/webrtc/{id}".into()));
    found
}

#[tokio::test]
async fn the_page_and_the_openapi_file_name_the_same_operations() {
    let api = Api::new();
    let page: BTreeSet<_> = documented(&page())
        .into_iter()
        .filter(|(_, path)| {
            !is_profiler(path) && !is_v3(path) && !is_onvif(path) && !is_playback(path) && !is_mediamtx_layout(path)
        })
        .collect();
    let described = described(&api).await;
    let missing: Vec<_> = described.difference(&page).collect();
    let extra: Vec<_> = page.difference(&described).collect();
    assert!(missing.is_empty(), "in openapi.yaml, not in docs/API.md: {missing:?}");
    assert!(extra.is_empty(), "in docs/API.md, not in openapi.yaml: {extra:?}");
}

#[tokio::test]
async fn every_route_the_router_serves_is_on_the_page() {
    let page = documented(&page());
    let missing: Vec<_> = routed().into_iter().filter(|route| !page.contains(route)).collect();
    assert!(missing.is_empty(), "served, not in docs/API.md: {missing:?}");
}

#[tokio::test]
async fn every_operation_on_the_page_is_answered() {
    let api = profiled();
    for (method, path) in documented(&page()) {
        let path =
            path.replace("{id}", "abc").replace("{*name}", "abc").replace("{name}", "abc").replace("{channel}", "0");
        // The playback listener's routes are not the API router's.
        if is_playback(&path) {
            continue;
        }
        let method = Method::from_bytes(method.to_ascii_uppercase().as_bytes()).unwrap();
        // The profiler has a credential of its own.
        let credential = match path.as_str() {
            "/metrics" => format!("Bearer {METRICS_TOKEN}"),
            _ if is_profiler(&path) => format!("Bearer {PROFILER_TOKEN}"),
            _ => basic(USER, PASS),
        };
        let reply = api.send(method.clone(), &path, Vec::new(), Some(&credential)).await;
        assert_ne!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        assert!(
            !(reply.status == StatusCode::NOT_FOUND && reply.text() == "not found"),
            "{method} {path}: no such route"
        );
    }
}

#[tokio::test]
async fn the_web_interface_table_lists_the_files_served() {
    let page = page();
    let start = page.find("## Web interface").expect("the web interface's section");
    let section = &page[start..];
    let end = section[3..].find("\n## ").map_or(section.len(), |at| at + 3);
    let listed: BTreeSet<String> = section[..end]
        .lines()
        .filter(|line| line.starts_with('|'))
        .filter_map(|line| line.split('|').nth(1))
        .flat_map(|cell| cell.split('`').skip(1).step_by(2).map(str::to_owned).collect::<Vec<_>>())
        .filter(|path| path.starts_with('/'))
        .collect();
    let served: BTreeSet<String> = oxrtc_api::web_ui_paths().map(str::to_owned).collect();
    assert_eq!(listed, served);
    let api = Api::new();
    for path in &served {
        assert_eq!(api.call(Method::GET, path).await.status, StatusCode::OK, "{path}");
    }
}

/// The path of every `.route("...", ...)` the crate's source registers, read
/// from the source itself, so that a route added beside `ROUTES` and the
/// OpenAPI file is not missed.
fn registered(dir: &std::path::Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            registered(&path, found);
        } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            for (_, after) in text.match_indices(".route(").map(|(at, _)| text.split_at(at + 7)) {
                let literal = after.trim_start();
                if let Some(rest) = literal.strip_prefix('"') {
                    found.insert(rest.split('"').next().unwrap().to_owned());
                }
            }
        }
    }
}

#[test]
fn every_path_the_source_routes_is_on_the_page() {
    let mut found = BTreeSet::new();
    registered(&[env!("CARGO_MANIFEST_DIR"), "src"].iter().collect::<PathBuf>(), &mut found);
    assert!(found.len() >= 25, "{found:?}");
    let page = documented(&page());
    let missing: Vec<&String> = found.iter().filter(|path| !page.iter().any(|(_, p)| p == *path)).collect();
    assert!(missing.is_empty(), "routed in crates/api/src, not in docs/API.md: {missing:?}");
}
