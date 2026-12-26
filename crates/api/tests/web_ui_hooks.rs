//! The hooks page (F23 HKB2): served like the others, calls the five routes of
//! `crate::hooks` and no other address, builds its elements by `textContent`
//! only, and is reachable from every page's navigation.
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
async fn the_hooks_page_runs_no_inline_code_and_names_no_other_site() {
    let api = Api::new();
    for path in ["/hooks.html", "/ui/hooks.js"] {
        let text = get(&api, path).await;
        assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("ws://"), "{path}");
        assert!(!text.contains("innerHTML") && !text.contains("eval(") && !text.contains("document.write"), "{path}");
        assert!(!text.contains("<script>") && !text.contains(" onclick=") && !text.contains(" style="), "{path}");
        assert!(!text.contains("insertAdjacentHTML") && !text.contains("outerHTML"), "{path}");
    }
    let page = get(&api, "/hooks.html").await;
    for file in ["ui/common.js", "ui/hooks.js", "ui/style.css"] {
        assert!(page.contains(file), "hooks.html does not load {file}");
    }
}

#[tokio::test]
async fn the_hooks_script_has_its_four_tabs_and_calls_the_five_routes() {
    let api = Api::new();
    let script = get(&api, "/ui/hooks.js").await;
    for tab in ["Endpoints", "Deliveries", "Catalogue", "Test"] {
        assert!(script.contains(&format!("{tab}'")), "no {tab} tab");
    }
    for route in [
        "api/hooks'",
        "api/hooks/deliveries",
        "api/hooks/catalog",
        "api/hooks/test?endpoint=",
        "api/hooks/flush?endpoint=",
    ] {
        assert!(script.contains(route), "hooks.js does not call {route}");
    }
    // A test is a POST, and is offered only where `allow.hooks_test` says so.
    assert!(script.contains("method: 'POST'") && script.contains("allow.hooks_test"));
    // The tab bar is a real one: roles, selection and the arrow keys.
    for word in ["role: 'tablist'", "role: 'tab'", "role: 'tabpanel'", "aria-selected", "ArrowRight"] {
        assert!(script.contains(word), "hooks.js does not say {word}");
    }
}

#[tokio::test]
async fn every_page_with_a_menu_links_to_the_hooks_page() {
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
    ] {
        let text = get(&api, path).await;
        assert!(text.contains("<li><a href=\"hooks.html\">Hooks</a></li>"), "{path} has no link to the hooks page");
    }
}
