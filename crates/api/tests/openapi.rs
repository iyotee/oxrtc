//! `GET /api/openapi.yaml`: this server's own OpenAPI description, held to
//! the router both ways (M5 F7, D48).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_norway::Value;

/// A `ROUTES` entry of the native v1 API (`/api/v1/streams/x/restart`) as
/// the description spells it (`/api/v1/streams/{name}/restart`).
fn v1_template(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/api/v1/config/streams/") {
        return format!("/api/v1/config/streams/{{name}}{}", rest.strip_prefix("x").unwrap_or(rest));
    }
    match path.strip_prefix("/api/v1/streams/") {
        Some(rest) => format!("/api/v1/streams/{{name}}{}", rest.strip_prefix("x").unwrap_or(rest)),
        None => path.to_owned(),
    }
}

async fn description(api: &Api) -> Value {
    let reply = api.call(Method::GET, "/api/openapi.yaml").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/yaml");
    let text = reply.text();
    assert!(!text.contains("{{"), "every placeholder filled: {text}");
    serde_norway::from_str(&text).unwrap()
}

/// The HLS session's routes, outside `ROUTES` (read with the session's id).
const HLS: [&str; 7] = [
    "/api/hls/playlist.m3u8",
    "/api/hls/init.mp4",
    "/api/hls/segment.m4s",
    "/api/hls/segment.ts",
    "/api/hls/part.m4s",
    "/api/hls/part.ts",
    "/api/hls/manifest.mpd",
];

#[tokio::test]
async fn the_description_is_openapi_3_1_with_this_servers_version() {
    let api = Api::new();
    let doc = description(&api).await;
    assert_eq!(doc["openapi"], Value::from("3.1.0"));
    assert_eq!(doc["info"]["version"], Value::from("1.2.3-test"));
    assert_eq!(doc["info"]["title"], Value::from("oxrtc"));
}

#[tokio::test]
async fn every_route_of_the_router_is_described() {
    let api = Api::new();
    let doc = description(&api).await;
    let paths = &doc["paths"];
    let mut routes: Vec<(String, String)> = ROUTES
        .iter()
        .filter(|(_, uri)| {
            uri.starts_with("/api") || uri.starts_with("/stream") || *uri == "/static" || *uri == "/schema.json"
        })
        .map(|(method, uri)| {
            let path = uri.split('?').next().unwrap();
            // The RTSPtoWeb routes (HASSHM1) as the description spells them.
            let path = match path.strip_prefix("/stream/receiver/").or_else(|| path.strip_prefix("/stream/codec/")) {
                Some(_) => path.trim_end_matches('x').to_owned() + "{id}",
                None => path.to_owned(),
            };
            let path = match path.strip_prefix("/stream/x/") {
                Some(rest) => match rest.strip_prefix("channel/0") {
                    Some(tail) => format!("/stream/{{id}}/channel/{{channel}}{tail}"),
                    None => format!("/stream/{{id}}/{rest}"),
                },
                None => path.to_owned(),
            };
            let path = path.as_str();
            let path =
                if path.starts_with("/api/webrtc/") && path != "/api/webrtc/ice" { "/api/webrtc/{id}" } else { path };
            (method.to_ascii_lowercase(), v1_template(path))
        })
        .collect();
    routes.extend(HLS.iter().map(|path| ("get".to_owned(), (*path).to_owned())));
    routes.push(("get".into(), "/api/openapi.yaml".into()));
    routes.push(("get".into(), "/api/login".into()));
    routes.push(("post".into(), "/api/login".into()));
    routes.push(("post".into(), "/api/logout".into()));
    for (method, path) in routes {
        assert!(paths[path.as_str()][method.as_str()].is_mapping(), "{method} {path} is not described");
    }
}

#[tokio::test]
async fn every_described_route_is_answered() {
    let api = profiled();
    let doc = description(&api).await;
    let Value::Mapping(paths) = &doc["paths"] else { panic!("no paths") };
    let mut seen = 0;
    for (path, operations) in paths {
        let path = path.as_str().unwrap().replace("{id}", "abc").replace("{name}", "abc").replace("{channel}", "0");
        let Value::Mapping(operations) = operations else { panic!("{path}") };
        for method in operations.keys().filter_map(Value::as_str).filter(|m| *m != "parameters") {
            let method = Method::from_bytes(method.to_ascii_uppercase().as_bytes()).unwrap();
            let reply = api.call(method.clone(), &path).await;
            assert_ne!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
            assert!(
                !(reply.status == StatusCode::NOT_FOUND && reply.text() == "not found"),
                "{method} {path}: no such route"
            );
            seen += 1;
        }
    }
    assert!(seen >= 37, "{seen} operations");
}

/// oxrtc's `start` (D42, D60), described once and named by every route that
/// reads it: `frame.jpeg`, `frame.mp4`, `stream.mp4`, `stream.aac`, `stream.ts` and `/api/ws`. Each
/// is also shown to read it (a value it cannot read answered as the
/// description says).
#[tokio::test]
async fn every_route_that_reads_start_describes_it() {
    let api = Api::new();
    let doc = description(&api).await;
    let start = &doc["components"]["parameters"]["start"];
    assert_eq!(start["name"], Value::from("start"));
    assert_eq!(start["in"], Value::from("query"));
    assert_eq!(start["schema"]["enum"], Value::Sequence(vec![Value::from("cache"), Value::from("next")]));
    for path in ["/api/frame.jpeg", "/api/frame.mp4", "/api/stream.mp4", "/api/stream.aac", "/api/stream.ts", "/api/ws"]
    {
        let Value::Sequence(parameters) = &doc["paths"][path]["get"]["parameters"] else { panic!("{path}") };
        let named = parameters.iter().any(|p| p["$ref"] == "#/components/parameters/start");
        assert!(named, "{path} does not describe start");
    }
    api.factory.add("cam1", Script::video(oxrtc_core::Codec::H264, 0));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    for path in ["/api/frame.mp4", "/api/stream.mp4", "/api/stream.aac", "/api/stream.ts"] {
        let reply = api.call(Method::GET, &format!("{path}?src=cam&start=now")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{path}: {}", reply.text());
        assert!(reply.text().contains("start"), "{path}: {}", reply.text());
    }
}
