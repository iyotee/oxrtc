//! The examples of `docs/SOURCES.md` and `docs/OUTPUTS.md` on the real
//! binary (M5 F9): every stream of every example of SOURCES.md is started on
//! the drivers the binary wires and must be accepted, the schemes it
//! documents are the server's, every `/api/...` address of OUTPUTS.md is a
//! route of `docs/API.md` (itself held to the router), every RTSP query of
//! it is one the RTSP server reads, and every test file the two pages name as
//! proof exists.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;

use common::http::Request;
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::Value;

fn root() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", ".."].iter().collect()
}

fn doc(name: &str) -> String {
    let path = root().join("docs").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The bodies of the page's ```yaml blocks.
fn yaml_blocks(page: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut rest = page;
    while let Some(start) = rest.find("```yaml\n") {
        let body = &rest[start + 8..];
        let end = body.find("```").expect("a closed block");
        blocks.push(body[..end].to_owned());
        rest = &body[end + 3..];
    }
    blocks
}

/// Every `code` span of the page.
fn codes(page: &str) -> Vec<String> {
    page.split('`').skip(1).step_by(2).map(str::to_owned).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_stream_of_the_sources_page_is_accepted_by_the_binarys_drivers() {
    let blocks = yaml_blocks(&doc("SOURCES.md"));
    assert!(blocks.len() >= 5, "an example per scheme: {}", blocks.len());
    for block in blocks {
        let rtsp_port = common::free_tcp_port();
        let text = format!(
            "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{rtsp_port}\nwebrtc:\n  listen: 127.0.0.1:0\n{}",
            block.replace("127.0.0.1:8554", &format!("127.0.0.1:{rtsp_port}"))
        );
        let (config, warnings) = parse(&text).unwrap_or_else(|e| panic!("{block}: {e}"));
        assert!(warnings.is_empty(), "{warnings:?} in {block}");
        assert!(!config.streams.is_empty(), "{block}");
        let app = App::start(&config, None).await.unwrap_or_else(|e| panic!("{block}: {e}"));
        for (name, _) in &config.streams {
            assert!(app.hub().get(name).is_some(), "the stream {name} was refused: {block}");
        }
        assert!(app.shutdown().await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_schemes_documented_are_the_servers() {
    let page = doc("SOURCES.md");
    let rtsp_port = common::free_tcp_port();
    let text = format!(
        "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{rtsp_port}\nwebrtc:\n  listen: 127.0.0.1:0\n"
    );
    let (config, _) = parse(&text).unwrap();
    let app = App::start(&config, None).await.unwrap();
    let schemes = app.hub().schemes();
    assert!(app.shutdown().await);
    assert!(schemes.len() >= 6, "{schemes:?}");
    let table: Vec<String> = page
        .lines()
        .skip_while(|line| !line.starts_with("| Scheme |"))
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .flat_map(|line| codes(line.split('|').nth(1).unwrap_or_default()))
        .collect();
    let documented: BTreeSet<String> = table
        .iter()
        .filter(|code| !code.starts_with("rtsp://127.0.0.1"))
        .map(|code| code.trim_end_matches("//").trim_end_matches(':').to_owned())
        .collect();
    let served: BTreeSet<String> = schemes.into_iter().collect();
    assert_eq!(documented, served, "the table of docs/SOURCES.md against GET /api/schemes");
}

#[test]
fn every_api_address_of_the_outputs_page_is_a_documented_route() {
    let api = doc("API.md");
    let routes: BTreeSet<String> = api
        .lines()
        .filter_map(|line| line.strip_prefix("### `"))
        .filter_map(|heading| heading.split_once('`'))
        .filter_map(|(operation, _)| operation.split_once(' ').map(|(_, path)| path.to_owned()))
        .collect();
    let page = doc("OUTPUTS.md");
    let mut seen = 0;
    let mut rest = page.as_str();
    while let Some(at) = rest.find("/api/") {
        if rest[..at].ends_with(|c: char| c.is_ascii_alphabetic()) {
            // A file of the repository (`crates/api/tests/ws.rs`), not an address.
            rest = &rest[at + 5..];
            continue;
        }
        let tail = &rest[at..];
        let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || "/._{}".contains(c))).unwrap_or(tail.len());
        let path = tail[..end].trim_end_matches('.');
        if path == "/api/" {
            // The page's own words: "every `/api/...` address".
            rest = &tail[end..];
            continue;
        }
        let path =
            if path.starts_with("/api/webrtc/") && path != "/api/webrtc/ice" { "/api/webrtc/{id}" } else { path };
        assert!(routes.contains(path), "{path} is not a route of docs/API.md");
        seen += 1;
        rest = &tail[end..];
    }
    assert!(seen >= 15, "{seen} addresses");
}

#[test]
fn every_rtsp_query_of_the_outputs_page_is_read_by_the_server() {
    let page = doc("OUTPUTS.md");
    let mut queries: Vec<String> = codes(&page).into_iter().filter(|code| code.starts_with('?')).collect();
    for line in page.lines() {
        if let Some((_, url)) = line.split_once("rtsp://127.0.0.1:8554/") {
            let url = url.split(['"', ' ', '`']).next().unwrap_or_default();
            if let Some((_, query)) = url.split_once('?') {
                queries.push(format!("?{query}"));
            }
        }
    }
    assert!(queries.len() >= 8, "{queries:?}");
    for query in queries {
        oxrtc_core::Want::from_query(&query).unwrap_or_else(|e| panic!("{query}: {e}"));
        oxrtc_core::ConsumerClass::from_query(&query).unwrap_or_else(|e| panic!("{query}: {e}"));
    }
}

#[test]
fn every_test_the_pages_name_as_proof_exists() {
    let mut named = 0;
    for page in ["SOURCES.md", "OUTPUTS.md"] {
        for code in codes(&doc(page)) {
            if code.ends_with(".rs") && code.contains('/') {
                assert!(root().join(&code).is_file(), "{page} names {code}, which does not exist");
                named += 1;
            }
        }
    }
    assert!(named >= 20, "{named} test files named");
}

/// GitHub's anchor of a heading: lower case, spaces to `-`, every character
/// but letters, digits, `-` and `_` left out.
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// A merge that keeps both sides of a section leaves two copies, one of them stale.
#[test]
fn no_document_says_a_section_twice() {
    for entry in std::fs::read_dir(root().join("docs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut seen = BTreeSet::new();
        for heading in text.lines().filter(|l| l.starts_with("## ")) {
            assert!(seen.insert(heading), "{}: {heading}", path.display());
        }
    }
}

/// MediaMTX's documents have a linter for their links (`internal/linters/docslinks`):
/// every relative link of README.md and `docs/`, and its anchor, exists.
#[test]
fn every_relative_link_of_the_documents_exists() {
    let mut pages = vec![root().join("README.md")];
    for entry in std::fs::read_dir(root().join("docs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "md") {
            pages.push(path);
        }
    }
    let mut checked = 0;
    for page in pages {
        let text = std::fs::read_to_string(&page).unwrap();
        let mut rest = text.as_str();
        while let Some(at) = rest.find("](") {
            let tail = &rest[at + 2..];
            let Some(end) = tail.find(')') else { break };
            let target = &tail[..end];
            rest = &tail[end..];
            if target.contains("://") || target.starts_with("mailto:") || target.contains(' ') || target.is_empty() {
                continue;
            }
            let (file, fragment) = target.split_once('#').unwrap_or((target, ""));
            let linked = if file.is_empty() { page.clone() } else { page.parent().unwrap().join(file) };
            assert!(linked.exists(), "{}: {target} does not exist", page.display());
            if !fragment.is_empty() {
                let headings = std::fs::read_to_string(&linked).unwrap();
                let found = headings
                    .lines()
                    .filter_map(|line| line.strip_prefix('#'))
                    .map(|line| anchor(line.trim_start_matches('#')))
                    .any(|slug| slug == fragment);
                assert!(found, "{}: no heading of {} has the anchor #{fragment}", page.display(), linked.display());
            }
            checked += 1;
        }
    }
    assert!(checked >= 40, "{checked} links");
}

/// Every key of a JSON value, as dotted paths (`output_memory.budget`).
fn keys(value: &Value, at: &str, out: &mut BTreeSet<String>) {
    if let Value::Object(map) = value {
        for (key, inner) in map {
            let path = if at.is_empty() { key.clone() } else { format!("{at}.{key}") };
            keys(inner, &path, out);
            out.insert(path);
        }
    }
}

/// The answer of `GET /api` that docs/API.md shows is the binary's, key for
/// key: the page showed four of `output_memory`'s seven.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_of_get_api_on_the_api_page_is_the_binarys() {
    let page = doc("API.md");
    let section = &page[page.find("### `GET /api`\n").expect("GET /api's section")..];
    let body = &section[section.find("```json\n").expect("its example") + 8..];
    let shown: Value = serde_json::from_str(&body[..body.find("```").unwrap()]).unwrap();
    let rtsp_port = common::free_tcp_port();
    let text = format!(
        "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{rtsp_port}\nwebrtc:\n  listen: 127.0.0.1:0\n"
    );
    let (config, _) = parse(&text).unwrap();
    let launch = oxrtc::Launch { config_path: Some(root().join("oxrtc.yaml")), ..Default::default() };
    let app = App::start_with(&config, None, launch).await.unwrap();
    let reply = Request::new("GET", "/api").auth("a", "b").send(app.addresses().api).await;
    assert!(app.shutdown().await);
    let (mut answered, mut documented) = (BTreeSet::new(), BTreeSet::new());
    keys(&reply.json(), "", &mut answered);
    keys(&shown, "", &mut documented);
    assert_eq!(documented, answered, "docs/API.md's GET /api against the binary's answer");
}
