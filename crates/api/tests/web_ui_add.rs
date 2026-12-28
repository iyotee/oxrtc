//! The add page's finders and test-pattern builder (F16 FFAPI3): served like
//! the other files, run no inline code, name no other site, build every
//! element from text (the names come from hardware and from the file system),
//! and call the FFmpeg routes and no other address.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode};
use common::*;

const SCRIPTS: [&str; 3] = ["/ui/add.js", "/ui/add_finders.js", "/ui/add_virtual.js"];

async fn get(api: &Api, path: &str) -> String {
    let reply = api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}");
    reply.text()
}

#[tokio::test]
async fn the_add_page_loads_the_finders_before_its_own_script() {
    let api = Api::new();
    let page = get(&api, "/add.html").await;
    let at = |file: &str| page.find(file).unwrap_or_else(|| panic!("add.html does not load {file}"));
    let (common, finders, builder, own) =
        (at("ui/common.js"), at("ui/add_finders.js"), at("ui/add_virtual.js"), at("ui/add.js"));
    assert!(common < finders && finders < own && builder < own, "the finders must be defined before add.js uses them");
    assert!(!page.contains("<script>") && !page.contains(" onclick=") && !page.contains(" style="));
}

#[tokio::test]
async fn the_scripts_render_names_as_text_and_name_no_other_site() {
    let api = Api::new();
    for path in SCRIPTS {
        let text = get(&api, path).await;
        for bad in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "srcdoc"]
        {
            assert!(!text.contains(bad), "{path} uses {bad}");
        }
        // add.js has example addresses of cameras in its text; the new scripts name no site at all.
        if path != "/ui/add.js" {
            assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("ws://"), "{path}");
        }
        if path != "/ui/add.js" {
            assert!(text.lines().all(|l| l.len() <= 200), "{path} has a line over 200 characters");
        }
        assert!(text.lines().count() < 400, "{path} is over 400 lines");
    }
}

#[tokio::test]
async fn the_finders_call_the_three_lists_and_say_why_one_is_refused() {
    let api = Api::new();
    let script = get(&api, "/ui/add_finders.js").await;
    for route in ["api/ffmpeg/devices", "api/ffmpeg/hardware", "api/ffmpeg/files", "?refresh=1"] {
        assert!(script.contains(route), "add_finders.js does not call {route}");
    }
    // The key a 403 names, and a message for each status the routes answer.
    for word in ["ffmpeg.allow_devices", "ffmpeg.allow_files", "403", "404", "503", "504", "None found", "try again"] {
        assert!(script.contains(word), "add_finders.js lacks {word}");
    }
    // A table has headers, and a status is a word as well as a colour.
    assert!(script.contains("scope: 'col'") && script.contains("scope: 'row'") && script.contains("'ERROR'"));
    assert!(script.contains("aria-live"));
}

#[tokio::test]
async fn the_builder_writes_go2rtcs_source_and_refuses_what_would_split_it() {
    let api = Api::new();
    let script = get(&api, "/ui/add_virtual.js").await;
    for part in ["ffmpeg:virtual?video=", "&size=", "&rate=", "#video=", "#drawtext=", "smptebars", "testsrc"] {
        assert!(script.contains(part), "add_virtual.js lacks {part}");
    }
    // The colour is checked against a pattern that has no `#`, `&` or space.
    assert!(script.contains("const COLOUR = /^[A-Za-z0-9_.@]{1,32}$/;"));
}
