//! `api.origin` as a list of origins (D59), as MediaMTX 1.21.3's
//! `apiAllowOrigins`: a page of a listed origin gets what `*` gives every
//! page (the CORS headers with its own origin echoed, a preflight answered
//! without a credential, changes and `/api/ws` let in), every answer says
//! `Vary: Origin`, a page of another origin gets nothing; the configuration
//! file is never shared. And `api.frame_ancestors`: the sites that may frame
//! the web interface's pages.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{HeaderName, Method, StatusCode, header};
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{Framing, OriginPolicy};

const LISTED: &[u8] = b"http://nvr.lan:8123";
const OTHER: &[u8] = b"http://evil.example";
const HOST: &[u8] = b"127.0.0.1:1984";

fn allow_all() -> Permissions {
    Permissions {
        stream_changes: true,
        config_read: true,
        config_write: true,
        restart: true,
        exit: true,
        allow_kick: true,
        reload: true,
        hooks_test: false,
        path_changes: false,
        talk: false,
        ingest: false,
    }
}

fn listing() -> OriginPolicy {
    OriginPolicy::from_list([
        "http://nvr.lan:8123",
        "https://*.example.org",
        "http://home_assistant:8123",
        "http://192.168.1.*:8124",
    ])
    .unwrap()
}

fn listed_api() -> Api {
    let api = Api::build(|s| {
        s.with_ws_origin(listing())
            .with_permissions(allow_all())
            .with_snapshots(FakeSnapshotter::new(Ok(bytes::Bytes::from_static(b"\xff\xd8"))))
    });
    api.factory.add("cam1", Script::video(oxrtc_core::Codec::H264, 100_000));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    api
}

fn header(reply: &Reply, name: HeaderName) -> Option<&str> {
    reply.headers.get(name).and_then(|v| v.to_str().ok())
}

fn varies_on_origin(reply: &Reply) -> bool {
    reply.headers.get_all(header::VARY).iter().any(|v| v.to_str().unwrap_or_default().contains("Origin"))
}

async fn get(api: &Api, uri: &str, origin: &[u8], credential: bool) -> Reply {
    let auth = basic(USER, PASS);
    api.send_with(Method::GET, uri, Vec::new(), credential.then_some(auth.as_str()), &[(header::ORIGIN, origin)]).await
}

async fn preflight(api: &Api, uri: &str, origin: &[u8], method: &[u8]) -> Reply {
    api.send_with(
        Method::OPTIONS,
        uri,
        Vec::new(),
        None,
        &[(header::ORIGIN, origin), (header::ACCESS_CONTROL_REQUEST_METHOD, method)],
    )
    .await
}

#[tokio::test]
async fn a_listed_origin_reads_the_api_with_its_origin_echoed_and_others_read_nothing() {
    let api = listed_api();
    for origin in [
        LISTED,
        b"https://example.org",
        b"https://cam.example.org",
        b"http://home_assistant:8123",
        b"http://192.168.1.20:8124",
    ] {
        let reply = get(&api, "/api/streams", origin, true).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(header(&reply, header::ACCESS_CONTROL_ALLOW_ORIGIN).map(str::as_bytes), Some(origin));
        assert!(header(&reply, header::ACCESS_CONTROL_ALLOW_METHODS).unwrap().contains("PUT"));
        assert!(header(&reply, header::ACCESS_CONTROL_ALLOW_HEADERS).unwrap().contains("Authorization"));
        assert!(header(&reply, header::ACCESS_CONTROL_EXPOSE_HEADERS).unwrap().contains("Location"));
        assert!(varies_on_origin(&reply), "{:?}", reply.headers);
        // No credentialed read, as under "*".
        assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS));
    }
    // A refused credential too: the page tells it from a network failure.
    let refused = get(&api, "/api/streams", LISTED, false).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(header(&refused, header::ACCESS_CONTROL_ALLOW_ORIGIN).map(str::as_bytes), Some(LISTED));
    // Another origin: nothing but Vary, as MediaMTX answers it.
    for origin in [
        OTHER,
        b"http://nvr.lan:8124",
        b"https://nvr.lan:8123",
        b"null",
        b"https://xexample.org",
        b"http://192.168.1.evil.example:8124",
    ] {
        let reply = get(&api, "/api/streams", origin, true).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN), "{:?}", reply.headers);
        assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_ALLOW_METHODS));
        assert!(varies_on_origin(&reply));
    }
}

#[tokio::test]
async fn a_listed_origin_s_preflight_is_answered_without_a_credential_and_another_s_is_not() {
    let api = listed_api();
    let reply = preflight(&api, "/api/streams?src=fake:cam1&name=new", LISTED, b"PUT").await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(header(&reply, header::ACCESS_CONTROL_ALLOW_ORIGIN).map(str::as_bytes), Some(LISTED));
    assert!(reply.headers.contains_key(header::ACCESS_CONTROL_MAX_AGE));
    assert!(varies_on_origin(&reply));
    assert!(api.hub.get("new").is_none(), "nothing behind the preflight ran");
    let reply = preflight(&api, "/api/streams", OTHER, b"PUT").await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[tokio::test]
async fn whatever_the_list_the_configuration_file_is_never_shared() {
    let dir = std::env::temp_dir().join(format!("oxrtc-api-origins-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, "streams:\n  cam: rtsp://viewer:s3cret@192.0.2.1/live\n").unwrap();
    let api = Api::build(|s| s.with_ws_origin(listing()).with_config_path(path.clone()).with_permissions(allow_all()));
    let read = get(&api, "/api/config", LISTED, true).await;
    assert_eq!(read.status, StatusCode::OK, "a program still reads it");
    assert!(!read.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN), "{:?}", read.headers);
    for method in [&b"PATCH"[..], b"POST", b"GET"] {
        let reply = preflight(&api, "/api/config", LISTED, method).await;
        assert_ne!(reply.status, StatusCode::NO_CONTENT);
        assert!(!reply.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_listed_origin_may_change_the_server_and_another_may_not() {
    let api = listed_api();
    let auth = basic(USER, PASS);
    let send = |method: Method, uri: &'static str, origin: Option<&'static [u8]>, site: Option<&'static [u8]>| {
        let mut headers: Vec<(HeaderName, &[u8])> = vec![(header::HOST, HOST)];
        if let Some(origin) = origin {
            headers.push((header::ORIGIN, origin));
        }
        if let Some(site) = site {
            headers.push((HeaderName::from_static("sec-fetch-site"), site));
        }
        let api = &api;
        let auth = auth.clone();
        async move { api.send_with(method, uri, Vec::new(), Some(&auth), &headers).await }
    };
    let reply = send(Method::PUT, "/api/streams?name=a&src=fake:cam1", Some(LISTED), Some(b"cross-site")).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert!(api.hub.get("a").is_some());
    let reply = send(Method::PUT, "/api/streams?name=b&src=fake:cam1", Some(OTHER), Some(b"cross-site")).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(reply.text().contains("api.origin lists the page's origin"), "{}", reply.text());
    assert!(api.hub.get("b").is_none());
    // A listed page's fetch sets a stream from a GET's src, as under "*"; an
    // <img> names no origin and is still held to the rule.
    let fetched = send(Method::GET, "/api/frame.jpeg?src=fake:cam1&name=c", Some(LISTED), Some(b"cross-site")).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.text());
    assert!(api.hub.get("c").is_some());
    let image = send(Method::GET, "/api/frame.jpeg?src=fake:cam1&name=d", None, Some(b"cross-site")).await;
    assert_eq!(image.status, StatusCode::NOT_FOUND, "{}", image.text());
    assert!(api.hub.get("d").is_none());
    // The server's own page and a program, as before.
    let own = send(Method::DELETE, "/api/streams?src=a", Some(b"http://127.0.0.1:1984"), Some(b"same-origin")).await;
    assert_eq!(own.status, StatusCode::OK);
    assert_eq!(send(Method::DELETE, "/api/streams?src=c", None, None).await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_pages_are_framed_by_this_server_alone_unless_the_key_lists_more() {
    let page = |api: Api| async move {
        let reply = api.call(Method::GET, "/stream.html").await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(header(&reply, header::X_FRAME_OPTIONS), Some("SAMEORIGIN"), "kept for a browser without CSP 2");
        let policy = header(&reply, header::CONTENT_SECURITY_POLICY).unwrap().to_owned();
        policy.split("; ").find(|d| d.starts_with("frame-ancestors")).unwrap().to_owned()
    };
    assert_eq!(page(Api::new()).await, "frame-ancestors 'self'");
    let listed = Framing::from_list(["http://ha.lan:8123", "https://*.example.org"]).unwrap();
    assert_eq!(
        page(Api::build(|s| s.with_frame_ancestors(listed))).await,
        "frame-ancestors 'self' http://ha.lan:8123 https://*.example.org https://example.org"
    );
    assert_eq!(page(Api::build(|s| s.with_frame_ancestors(Framing::Any))).await, "frame-ancestors *");
    // The login page too, read without a credential.
    let listed = Framing::from_list(["http://ha.lan:8123"]).unwrap();
    let api = Api::build(|s| s.with_frame_ancestors(listed));
    let login = api.send(Method::GET, "/login.html", Vec::new(), None).await;
    assert!(
        header(&login, header::CONTENT_SECURITY_POLICY).unwrap().ends_with("frame-ancestors 'self' http://ha.lan:8123")
    );
}

#[test]
fn api_origin_and_frame_ancestors_take_an_origin_or_a_list_checked_when_read() {
    use oxrtc_api::Origin;
    let listed = |text: &str| {
        oxrtc_api::config::parse(text).map(|(cfg, warnings)| (cfg.api.origin, cfg.api.frame_ancestors, warnings))
    };
    let (origin, framing, warnings) = listed(
        "api:\n  origin: [http://nvr.lan:8123, 'https://*.example.org']\n  frame_ancestors: http://ha.lan:8123\n",
    )
    .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let expected: Vec<Origin> =
        ["http://nvr.lan:8123", "https://*.example.org"].iter().map(|o| Origin::parse(o).unwrap()).collect();
    assert_eq!(origin, OriginPolicy::Listed(expected.into()));
    assert_eq!(framing, Framing::from_list(["http://ha.lan:8123"]).unwrap());
    // go2rtc's forms are read as before; a single origin is listed.
    assert_eq!(listed("api:\n  origin: ''\n").unwrap().0, OriginPolicy::SameHost);
    assert_eq!(listed("api:\n  origin: '*'\n").unwrap().0, OriginPolicy::Any);
    assert_eq!(listed("api:\n  origin: [http://a, '*']\n").unwrap().0, OriginPolicy::Any);
    assert_eq!(listed("api:\n  origin: same\n").unwrap().0, OriginPolicy::SameHostAndPort);
    assert!(matches!(listed("api:\n  origin: http://a:1\n").unwrap().0, OriginPolicy::Listed(_)));
    // MediaMTX's wildcards and a host name with an underscore (ORIGINS review).
    let wild = "api:\n  origin: ['http://192.168.1.*:8123', 'http://*:9123', 'http://home_assistant:8123']\n";
    assert!(matches!(listed(wild).unwrap().0, OriginPolicy::Listed(l) if l.len() == 3));
    assert_eq!(
        listed("api:\n  frame_ancestors: 'http://*:8123'\n").unwrap().1,
        Framing::from_list(["http://*:8123"]).unwrap()
    );
    assert_eq!(listed("api:\n  origin: []\n").unwrap().0, OriginPolicy::SameHost);
    assert_eq!(listed("api:\n  frame_ancestors: ''\n").unwrap().1, Framing::SelfOnly);
    assert_eq!(listed("api:\n  frame_ancestors: '*'\n").unwrap().1, Framing::Any);
    assert_eq!(listed("api:\n  frame_ancestors: []\n").unwrap().1, Framing::SelfOnly);
    // Refused when read, the entry named by its place, never its value.
    for (text, named) in [
        ("api:\n  origin: [http://a, 'http://u:secret@b']\n", "api.origin[1]"),
        ("api:\n  origin: 'http://secret.lan/path'\n", "api.origin"),
        ("api:\n  origin: [http://a, [nested]]\n", "api.origin[1]"),
        ("api:\n  origin: {a: b}\n", "api.origin"),
        ("api:\n  frame_ancestors: ['http://secret.lan:0']\n", "api.frame_ancestors[0]"),
        ("api:\n  frame_ancestors: ['http://[::1]:8123']\n", "api.frame_ancestors[0]"),
        ("api:\n  frame_ancestors: [http://a, 'http://secret_lan:8123']\n", "api.frame_ancestors[1]"),
        ("api:\n  frame_ancestors: ['http://secret*.lan']\n", "api.frame_ancestors[0]"),
        ("api:\n  frame_ancestors: [http://a, '']\n", "api.frame_ancestors[1]"),
        ("api:\n  frame_ancestors: 12\n", "api.frame_ancestors"),
    ] {
        let said = listed(text).unwrap_err().to_string();
        assert!(said.contains(named), "{text}: {said}");
        assert!(!said.contains("secret") && !said.contains("nested"), "{text}: {said}");
    }
    // Bounded: 32 origins, 300 bytes each.
    let many = |n: usize| {
        format!("api:\n  origin: [{}]\n", (0..n).map(|i| format!("'http://c{i}.lan'")).collect::<Vec<_>>().join(", "))
    };
    assert!(listed(&many(oxrtc_api::MAX_ORIGINS)).is_ok());
    assert!(listed(&many(oxrtc_api::MAX_ORIGINS + 1)).unwrap_err().to_string().contains("at most 32 origins"));
    let long = format!("api:\n  frame_ancestors: 'http://{}.lan'\n", "a.".repeat(160));
    assert!(listed(&long).unwrap_err().to_string().contains("300 bytes"));
}
