//! The recordings page (F19B3): served like the others, asks for the routes
//! of `crate::recordings` and no other address, builds every element by
//! `textContent` or an attribute (a stream's name is whatever its owner typed),
//! and is reachable from every page's navigation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode, header};
use common::*;

async fn get(api: &Api, path: &str) -> String {
    let reply = api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}");
    reply.text()
}

/// The files of the page.
const FILES: [&str; 5] = [
    "/recordings.html",
    "/ui/recordings.js",
    "/ui/recordings_parts.js",
    "/ui/recordings_timeline.js",
    "/ui/recordings.css",
];

#[tokio::test]
async fn the_recordings_page_runs_no_inline_code_and_names_no_other_site() {
    let api = Api::new();
    for path in FILES {
        let text = get(&api, path).await;
        assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("ws://"), "{path}");
        for markup_api in
            ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "srcdoc"]
        {
            assert!(!text.contains(markup_api), "{path} uses {markup_api}");
        }
        assert!(!text.contains("<script>") && !text.contains(" onclick=") && !text.contains(" style="), "{path}");
        assert!(!text.contains("@import") && !text.contains("url("), "{path}");
    }
    let page = get(&api, "/recordings.html").await;
    for file in [
        "ui/common.js",
        "ui/recordings_parts.js",
        "ui/recordings_timeline.js",
        "ui/recordings.js",
        "ui/recordings.css",
        "ui/style.css",
    ] {
        assert!(page.contains(file), "recordings.html does not load {file}");
    }
}

#[tokio::test]
async fn the_page_asks_the_recordings_routes_with_relative_addresses() {
    let api = Api::new();
    let page = get(&api, "/ui/recordings.js").await + &get(&api, "/ui/recordings_parts.js").await;
    for route in ["api/recordings?itemsPerPage=1000", "api/recordings/list?", "api/recordings/get?src="] {
        assert!(page.contains(route), "the page does not ask for {route}");
    }
    // Relative, so that a proxy's prefix (`api.base_path`) holds; never a path from the root.
    assert!(!page.contains("'/api/") && !page.contains("\"/api/"));
    // A name goes into a query encoded, never by concatenation of the raw name.
    assert!(page.contains("encodeURIComponent"));
    // The page plays what the CSP lets it (`media-src 'self' blob:`): the server's own address.
    assert!(!page.contains("createObjectURL"));
}

#[tokio::test]
async fn the_page_may_play_a_recording_of_this_server_and_nothing_else() {
    let api = Api::new();
    let reply = api.send_with(Method::GET, "/recordings.html", Vec::new(), Some(&basic(USER, PASS)), &[]).await;
    let policy = reply.headers.get("content-security-policy").unwrap().to_str().unwrap().to_owned();
    assert!(policy.contains("media-src 'self' blob:") && policy.contains("script-src 'self'"), "{policy}");
    assert!(!policy.contains("unsafe") && !policy.contains("mediastream:"), "{policy}");
    assert!(reply.headers.get(header::CACHE_CONTROL).is_some());
}

#[tokio::test]
async fn every_page_with_a_menu_links_to_the_recordings_page() {
    let api = Api::new();
    for path in [
        "/index.html",
        "/stream.html",
        "/links.html",
        "/add.html",
        "/config.html",
        "/log.html",
        "/net.html",
        "/publish.html",
        "/hooks.html",
        "/recordings.html",
    ] {
        let text = get(&api, path).await;
        assert!(
            text.contains("<li><a href=\"recordings.html\">Recordings</a></li>"),
            "{path} has no link to the recordings page"
        );
    }
}

#[tokio::test]
async fn the_links_page_offers_the_recordings_of_a_stream() {
    let api = Api::new();
    let script = get(&api, "/ui/links.js").await;
    for word in ["recordings.html?src=", "api/recordings/list?src=", "api/recordings/get?src="] {
        assert!(script.contains(word), "links.js does not offer {word}");
    }
}
