//! The web interface (M5 F8, D50): every page and file served under the
//! API's authentication, with its security headers, its cache tag, and
//! nothing at all when `api.web_ui` is off.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode, header};
use common::*;

/// The pages, at go2rtc's names (and `/`).
const PAGES: [&str; 13] = [
    "/",
    "/index.html",
    "/stream.html",
    "/links.html",
    "/add.html",
    "/config.html",
    "/log.html",
    "/net.html",
    "/hooks.html",
    "/paths.html",
    "/recordings.html",
    "/publish.html",
    "/webrtc.html",
];

fn paths() -> Vec<&'static str> {
    oxrtc_api::web_ui_paths().collect()
}

#[tokio::test]
async fn every_page_and_file_is_served_with_its_type_and_security_headers() {
    let api = Api::new();
    let all = paths();
    for page in PAGES {
        assert!(all.contains(&page), "{page} is not served");
    }
    assert!(all.iter().any(|p| p.ends_with(".css")) && all.iter().any(|p| p.ends_with(".js")));
    for path in all {
        let reply = api
            .send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[(header::HOST, b"192.168.1.10:1984")])
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert!(!reply.body.is_empty(), "{path}");
        let kind = reply.content_type();
        let expected = match path.rsplit('.').next().unwrap() {
            "css" => "text/css; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "svg" => "image/svg+xml",
            _ => "text/html; charset=utf-8",
        };
        assert_eq!(kind, expected, "{path}");
        let header = |name: &str| reply.headers.get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
        let policy = header("content-security-policy");
        for directive in [
            "default-src 'none'",
            "script-src 'self'",
            "style-src 'self'",
            "connect-src 'self' ws://192.168.1.10:1984 wss://192.168.1.10:1984",
            "frame-ancestors 'self'",
            "object-src 'none'",
            "base-uri 'none'",
        ] {
            assert!(policy.contains(directive), "{path}: {directive} not in {policy}");
        }
        assert!(!policy.contains("unsafe"), "{path}: {policy}");
        assert_eq!(header("x-content-type-options"), "nosniff", "{path}");
        assert_eq!(header("x-frame-options"), "SAMEORIGIN", "{path}");
        assert_eq!(header("referrer-policy"), "same-origin", "{path}");
        assert_eq!(header("cache-control"), "no-cache", "{path}");
        assert!(header("etag").starts_with('"'), "{path}");
    }
}

/// The header `name` of a reply, empty when absent.
fn header_of(reply: &Reply, name: &str) -> String {
    reply.headers.get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default()
}

#[tokio::test]
async fn only_the_capture_pages_may_use_the_camera_the_microphone_and_the_screen() {
    let api = Api::new();
    for path in paths() {
        let reply = api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await;
        let permissions = header_of(&reply, "permissions-policy");
        let policy = header_of(&reply, "content-security-policy");
        if matches!(path, "/publish.html" | "/webrtc.html") {
            for grant in ["camera=(self)", "microphone=(self)", "display-capture=(self)"] {
                assert!(permissions.contains(grant), "{path}: {grant} not in {permissions}");
            }
            assert!(policy.contains("media-src 'self' blob: mediastream:"), "{policy}");
            assert!(policy.contains("connect-src 'self'"), "{policy}");
            // Framed by this server's pages only, so no other site can ask through it.
            assert!(policy.contains("frame-ancestors 'self'"), "{policy}");
        } else if path == "/stream.html" {
            // The player's Talk control: the microphone, and nothing else of the machine.
            assert!(permissions.contains("microphone=(self)"), "{path}: {permissions}");
            for denied in ["camera=()", "display-capture=()"] {
                assert!(permissions.contains(denied), "{path}: {denied} not in {permissions}");
            }
            assert!(!policy.contains("mediastream:"), "{path}: {policy}");
        } else {
            for denied in ["camera=()", "microphone=()", "display-capture=()"] {
                assert!(permissions.contains(denied), "{path}: {denied} not in {permissions}");
            }
            assert!(!policy.contains("mediastream:"), "{path}: {policy}");
        }
    }
}

#[tokio::test]
async fn the_player_talks_to_this_server_only_and_only_when_asked() {
    let api = Api::new();
    let get = async |path| api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await.text();
    let page = get("/stream.html").await;
    for script in ["ui/whip_parts.js", "ui/webrtc_parts.js", "ui/talk_parts.js", "ui/talk.js", "ui/player.js"] {
        assert!(page.contains(&format!("src=\"{script}\"")), "stream.html loads no {script}");
    }
    // The control's connection is this server's socket; it names no other host, and the
    // microphone is asked for in a press, never as the page loads.
    let talk = get("/ui/talk.js").await;
    assert!(talk.contains("socketUrl(location.href, '?src=' + q(this.src))"));
    assert!(!talk.contains("http://") && !talk.contains("https://") && !talk.contains("iceServers: [{"));
    assert_eq!(talk.matches("this.start()").count(), 2, "a start outside a press");
    let parts = get("/ui/talk_parts.js").await;
    for word in ["echoCancellation", "noiseSuppression", "autoGainControl", "channelCount"] {
        assert!(parts.contains(word), "talk_parts.js does not ask for {word}");
    }
}

#[tokio::test]
async fn the_publish_page_publishes_to_this_server_only() {
    // The page carries no field for an endpoint and its scripts name no other origin: a
    // page that published to an address of the visitor's choosing would be a relay.
    let api = Api::new();
    for path in [
        "/publish.html",
        "/ui/publish.js",
        "/ui/publish_capture.js",
        "/ui/selftest.js",
        "/ui/whip.js",
        "/ui/whip_parts.js",
    ] {
        let reply = api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        let text = reply.text();
        assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("ws://"), "{path}");
        assert!(!text.contains("innerHTML") && !text.contains("eval(") && !text.contains("document.write"), "{path}");
        assert!(!text.contains("id=\"endpoint\""), "{path}: an endpoint field");
    }
    let script = api.send_with(Method::GET, "/ui/publish.js", Vec::new(), Some(&basic(USER, PASS)), &[]).await;
    let script = script.text();
    assert!(script.contains("const ENDPOINT = 'api/webrtc?dst='"), "the one endpoint, relative to the page");
}

#[tokio::test]
async fn the_publish_page_carries_its_live_controls_and_loads_every_script_it_needs() {
    // F11 WHIPW3: Mute picture and Mute sound, the self-test to copy, and the scripts that hold
    // the capture and the report; each script the page loads is one the server serves.
    let api = Api::new();
    let page = api.send_with(Method::GET, "/publish.html", Vec::new(), Some(&basic(USER, PASS)), &[]).await.text();
    for id in ["mute-video", "mute-audio", "selftest-run", "selftest-copy", "selftest-out"] {
        assert!(page.contains(&format!("id=\"{id}\"")), "publish.html has no {id}");
    }
    for script in
        page.split("src=\"").skip(1).filter_map(|rest| rest.split('"').next()).filter(|src| src.ends_with(".js"))
    {
        let reply = api.send_with(Method::GET, &format!("/{script}"), Vec::new(), Some(&basic(USER, PASS)), &[]).await;
        assert_eq!(reply.status, StatusCode::OK, "{script} is loaded by the page and not served");
    }
    let capture =
        api.send_with(Method::GET, "/ui/publish_capture.js", Vec::new(), Some(&basic(USER, PASS)), &[]).await.text();
    let display = capture.find("getDisplayMedia(").expect("the screen is asked for");
    let devices = capture.find("getUserMedia(").expect("the devices are asked for");
    assert!(display < devices, "the screen is asked for before the devices: its picker needs the click");
    let report = api.send_with(Method::GET, "/ui/selftest.js", Vec::new(), Some(&basic(USER, PASS)), &[]).await.text();
    assert!(!report.contains(".label") && !report.contains(".deviceId"), "the self-test names no device");
}

#[tokio::test]
async fn the_webrtc_page_speaks_go2rtcs_socket_and_names_no_other_site() {
    // go2rtc's webrtc.html contract: the query goes to /api/ws as it is, the three message
    // types, the media words; and no public STUN server, no other origin, no inline code.
    let api = Api::new();
    for path in ["/webrtc.html", "/ui/webrtc.js", "/ui/webrtc_parts.js", "/ui/webrtc.css"] {
        let reply = api.send_with(Method::GET, path, Vec::new(), Some(&basic(USER, PASS)), &[]).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        let text = reply.text();
        assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("ws://"), "{path}");
        assert!(!text.contains("stun:") && !text.contains("turn:"), "{path}: an ICE server");
        assert!(!text.contains("innerHTML") && !text.contains("eval(") && !text.contains("document.write"), "{path}");
        assert!(!text.contains("<script>"), "{path}: an inline script");
    }
    let script = api.send_with(Method::GET, "/ui/webrtc.js", Vec::new(), Some(&basic(USER, PASS)), &[]).await.text();
    for word in ["webrtc/offer", "webrtc/candidate", "webrtc/answer", "socketUrl(location.href, location.search)"] {
        assert!(script.contains(word), "webrtc.js does not say {word}");
    }
    let parts =
        api.send_with(Method::GET, "/ui/webrtc_parts.js", Vec::new(), Some(&basic(USER, PASS)), &[]).await.text();
    for word in ["camera", "microphone", "display", "speaker", "video+audio", "'api/ws' + search"] {
        assert!(parts.contains(word), "webrtc_parts.js does not say {word}");
    }
}

#[tokio::test]
async fn a_page_the_browser_holds_is_answered_not_modified() {
    let api = Api::new();
    let first = api.call(Method::GET, "/stream.html").await;
    let tag = first.headers.get(header::ETAG).unwrap().to_str().unwrap().to_owned();
    let again = api
        .send_with(
            Method::GET,
            "/stream.html",
            Vec::new(),
            Some(&basic(USER, PASS)),
            &[(header::IF_NONE_MATCH, tag.as_bytes())],
        )
        .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());
    assert!(again.headers.get("content-security-policy").is_some(), "the headers on a 304 too");
    let other = api
        .send_with(
            Method::GET,
            "/stream.html",
            Vec::new(),
            Some(&basic(USER, PASS)),
            &[(header::IF_NONE_MATCH, b"\"0\"")],
        )
        .await;
    assert_eq!(other.status, StatusCode::OK);
    // Two files, two tags.
    let index = api.call(Method::GET, "/index.html").await;
    assert_ne!(index.headers.get(header::ETAG), first.headers.get(header::ETAG));
}

#[tokio::test]
async fn every_page_asks_for_the_api_credential_and_a_browser_can_give_it() {
    let api = Api::new();
    // The login page and what it needs, read before any credential (D58).
    let public =
        ["/login.html", "/ui/login.js", "/ui/style.css", "/ui/icon.svg", "/ui/logo-light.svg", "/ui/logo-dark.svg"];
    for path in public {
        assert_eq!(api.send(Method::GET, path, Vec::new(), None).await.status, StatusCode::OK, "{path}");
    }
    for path in paths().into_iter().filter(|p| !public.contains(p)) {
        for authorization in [None, Some(basic(USER, "wrong")), Some("Bearer nope".into())] {
            let reply = api.send(Method::GET, path, Vec::new(), authorization.as_deref()).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path} with {authorization:?}");
            // The challenge a browser answers with its own prompt.
            let challenge = reply.headers.get(header::WWW_AUTHENTICATE).unwrap().to_str().unwrap();
            assert!(challenge.starts_with("Basic"), "{path}: {challenge}");
            assert!(!reply.text().contains("<html"), "{path}: nothing of the page before the credential");
        }
        let reply = api.send(Method::GET, path, Vec::new(), Some(&format!("Bearer {TOKEN}"))).await;
        assert_eq!(reply.status, StatusCode::OK, "{path} with the token");
    }
}

#[tokio::test]
async fn head_answers_as_get_without_a_body() {
    let api = Api::new();
    let reply = api.call(Method::HEAD, "/").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.is_empty());
    assert_eq!(reply.content_type(), "text/html; charset=utf-8");
}

#[tokio::test]
async fn nothing_else_is_served_and_no_other_method_answers() {
    let api = Api::new();
    for path in
        ["/ui/", "/ui/missing.js", "/ui/../index.html", "/video-rtc.js", "/main.js", "/index.htm", "/ui/style.css/"]
    {
        assert_eq!(api.call(Method::GET, path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    for method in [Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
        let reply = api
            .send_with(
                method.clone(),
                "/index.html",
                Vec::new(),
                Some(&basic(USER, PASS)),
                &[(header::ORIGIN, b"http://localhost:1984"), (header::HOST, b"localhost:1984")],
            )
            .await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
}

#[tokio::test]
async fn the_file_can_turn_the_pages_off() {
    let (config, _) = oxrtc_api::config::parse("api:\n  token: t\n  web_ui: false\n").unwrap();
    assert!(!config.api.web_ui);
    let api = Api::build(|s| s.with_web_ui(config.api.web_ui));
    for path in paths() {
        assert_eq!(api.call(Method::GET, path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(api.call(Method::GET, "/api").await.json()["web_ui"], false);
    // On by default, as go2rtc's; an empty value keeps the default; anything
    // but a boolean is refused.
    assert!(oxrtc_api::config::parse("api:\n  token: t\n").unwrap().0.api.web_ui);
    assert!(oxrtc_api::config::parse("api:\n  token: t\n  web_ui:\n").unwrap().0.api.web_ui);
    assert!(oxrtc_api::config::parse("api:\n  token: t\n  web_ui: maybe\n").is_err());
    assert_eq!(Api::new().call(Method::GET, "/api").await.json()["web_ui"], true);
}

#[test]
fn the_key_is_documented_with_the_others() {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/COMPATIBILITY.md")).unwrap();
    assert!(doc.contains("| `api.web_ui` |"), "api.web_ui is not in COMPATIBILITY.md's table of keys");
}
