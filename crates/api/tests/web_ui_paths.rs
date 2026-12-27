//! The paths page (N-PATHS-REGEX PA3): served like the others, calls the routes
//! of the dry run and the path configuration and no other address, builds its
//! elements by `textContent` only, and is reachable from every page's menu.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode};
use common::*;

async fn get(api: &Api, path: &str) -> String {
    let reply = api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}");
    reply.text()
}

#[tokio::test]
async fn the_paths_page_runs_no_inline_code_and_names_no_other_site() {
    let api = Api::new();
    for path in ["/paths.html", "/ui/paths.js"] {
        let text = get(&api, path).await;
        assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("ws://"), "{path}");
        assert!(!text.contains("innerHTML") && !text.contains("eval(") && !text.contains("document.write"), "{path}");
        assert!(!text.contains("<script>") && !text.contains(" onclick=") && !text.contains(" style="), "{path}");
        assert!(!text.contains("insertAdjacentHTML") && !text.contains("outerHTML"), "{path}");
    }
    let page = get(&api, "/paths.html").await;
    for file in ["ui/common.js", "ui/paths.js", "ui/style.css"] {
        assert!(page.contains(file), "paths.html does not load {file}");
    }
}

#[tokio::test]
async fn the_paths_script_calls_the_table_the_dry_run_and_the_configuration() {
    let api = Api::new();
    let script = get(&api, "/ui/paths.js").await;
    for route in ["api/paths/table", "api/paths/resolve?name=", "api/paths/config?name="] {
        assert!(script.contains(route), "paths.js does not call {route}");
    }
    // A change is offered only where `allow.path_changes` says so, and a delete asks first.
    assert!(script.contains("allow.path_changes") && script.contains("OX.confirm"));
    for method in ["'POST'", "'PATCH'", "'DELETE'"] {
        assert!(script.contains(method), "no {method}");
    }
}

#[tokio::test]
async fn every_page_with_a_menu_links_to_the_paths_page() {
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
        "/paths.html",
    ] {
        let text = get(&api, path).await;
        assert!(text.contains("<li><a href=\"paths.html\">Paths</a></li>"), "{path} has no link to the paths page");
    }
}

#[tokio::test]
async fn the_links_page_says_which_entry_serves_the_stream() {
    let api = Api::new();
    let script = get(&api, "/ui/links.js").await;
    assert!(script.contains("api/paths/resolve?name=") && script.contains("paths.html"));
}
