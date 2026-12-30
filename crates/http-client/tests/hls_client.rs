//! The general HTTP client of the HLS source (HSEN1) against scripted origins
//! on 127.0.0.1:0: keep-alive, `Range`, `304`, the three timeouts, the byte
//! caps, redirects, credentials and cookies that stay with their origin, and
//! the connection budget. The origin is the one of the webcam tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::{Reply, Req, Server, digest_ok, ok, status};
use oxrtc_core::{SourceError, SourceSpec};
use oxrtc_http_client::{Budget, Client, ClientOptions, HttpClientConfig, HttpFactory, Kind, Request, UrlCheck};
use url::Url;

fn client_with(source: &str, header: Duration, budget: Budget, check: Option<UrlCheck>) -> Client {
    let factory = HttpFactory::new(HttpClientConfig::default());
    let spec = SourceSpec::parse(source).unwrap();
    factory.client(&spec, ClientOptions { budget, header_timeout: header, ..ClientOptions::default() }, check).unwrap()
}

fn client(source: &str) -> Client {
    client_with(source, Duration::from_secs(5), Budget::default(), None)
}

fn url(server: &Server, path: &str) -> Url {
    Url::parse(&server.url(path)).unwrap()
}

/// A response with extra headers and a body.
fn full(code: u16, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {code} X\r\n");
    for header in headers {
        out.push_str(header);
        out.push_str("\r\n");
    }
    out.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

async fn text(reply: oxrtc_http_client::Reply) -> String {
    String::from_utf8(reply.bytes().await.unwrap().to_vec()).unwrap()
}

#[tokio::test]
async fn a_304_keeps_the_connection_and_the_next_request_reuses_it() {
    let server = Server::start(|req: &Req| match req.header("if-none-match") {
        Some("\"v1\"") => Reply::Raw(status(304, &["ETag: \"v1\""])),
        _ => Reply::Raw(full(200, &["ETag: \"v1\"", "Content-Type: application/vnd.apple.mpegurl"], b"#EXTM3U\n")),
    })
    .await;
    let client = client(&server.url("/"));
    let first = client.get(&url(&server, "/a.m3u8"), &Request::new(Kind::Playlist)).await.unwrap();
    let etag = first.head().etag.clone().unwrap();
    assert_eq!(first.head().content_type.as_deref(), Some("application/vnd.apple.mpegurl"));
    assert_eq!(text(first).await, "#EXTM3U\n");
    let mut again = Request::new(Kind::Playlist);
    again.if_none_match = Some(etag);
    let second = client.get(&url(&server, "/a.m3u8"), &again).await.unwrap();
    assert!(second.is_not_modified());
    assert!(second.bytes().await.unwrap().is_empty());
    let third = client.get(&url(&server, "/b.ts"), &Request::new(Kind::Segment)).await.unwrap();
    assert_eq!(text(third).await, "#EXTM3U\n");
    let stats = client.stats();
    assert_eq!(stats.connects.load(Ordering::Relaxed), 1, "one connection for three requests");
    assert_eq!(stats.reuses.load(Ordering::Relaxed), 2);
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_range_is_a_206_a_sliced_200_or_a_refusal() {
    let whole: &[u8] = b"0123456789";
    let server = Server::start(move |req: &Req| match (req.path.as_str(), req.header("range")) {
        ("/honours", Some("bytes=2-5")) => Reply::Raw(full(206, &["Content-Range: bytes 2-5/10"], &whole[2..6])),
        ("/ignores", _) => Reply::Raw(full(200, &[], whole)),
        ("/past", _) => Reply::Raw(status(416, &["Content-Range: bytes */10"])),
        ("/wrong", _) => Reply::Raw(full(206, &["Content-Range: bytes 0-3/10"], &whole[..4])),
        ("/unasked", None) => Reply::Raw(full(206, &["Content-Range: bytes 0-3/10"], &whole[..4])),
        _ => Reply::Raw(status(500, &[])),
    })
    .await;
    let client = client(&server.url("/"));
    let mut request = Request::new(Kind::Segment);
    request.range = Some(oxrtc_http_client::ByteRange { start: 2, len: Some(4) });
    let part = client.get(&url(&server, "/honours"), &request).await.unwrap();
    assert_eq!((part.status(), part.head().content_length), (206, Some(4)));
    assert_eq!(text(part).await, "2345");
    let sliced = client.get(&url(&server, "/ignores"), &request).await.unwrap();
    assert_eq!(sliced.status(), 200);
    assert_eq!(text(sliced).await, "2345", "a server that ignores Range is sliced");
    request.range = Some(oxrtc_http_client::ByteRange { start: 7, len: None });
    assert_eq!(text(client.get(&url(&server, "/ignores"), &request).await.unwrap()).await, "789");
    assert!(matches!(client.get(&url(&server, "/past"), &request).await, Err(SourceError::Declined(_))));
    assert!(matches!(client.get(&url(&server, "/wrong"), &request).await, Err(SourceError::Protocol(_))));
    assert!(matches!(
        client.get(&url(&server, "/unasked"), &Request::new(Kind::Segment)).await,
        Err(SourceError::Protocol(_))
    ));
}

#[tokio::test]
async fn statuses_map_to_the_errors_of_the_webcam_driver() {
    let server = Server::start(|req: &Req| {
        let code: u16 = req.path.trim_start_matches('/').parse().unwrap();
        Reply::Raw(status(code, &[]))
    })
    .await;
    let client = client(&server.url("/"));
    for (code, want) in [
        (401, "auth"),
        (407, "auth"),
        (404, "declined"),
        (410, "declined"),
        (400, "declined"),
        (403, "busy"),
        (429, "busy"),
        (500, "busy"),
        (503, "busy"),
        (204, "protocol"),
    ] {
        let error = client.get(&url(&server, &format!("/{code}")), &Request::new(Kind::Playlist)).await.unwrap_err();
        let got = match error {
            SourceError::Auth => "auth",
            SourceError::Declined(_) => "declined",
            SourceError::Busy(_) => "busy",
            SourceError::Protocol(_) => "protocol",
            other => panic!("{code}: {other:?}"),
        };
        assert_eq!(got, want, "status {code}");
    }
}

#[tokio::test]
async fn a_server_that_never_answers_is_cut_at_the_header_timeout() {
    let server = Server::start(|_| Reply::Silent(b"HTTP/1.1 200 OK\r\nX-Slow: ".to_vec())).await;
    let client = client_with(&server.url("/"), Duration::from_millis(300), Budget::default(), None);
    let began = Instant::now();
    let error = client.get(&url(&server, "/"), &Request::new(Kind::Playlist)).await.unwrap_err();
    assert!(matches!(error, SourceError::Unreachable(_)), "{error:?}");
    assert!(began.elapsed() < Duration::from_secs(3), "{:?}", began.elapsed());
}

fn drip(length: usize, every: Duration) -> Reply {
    Reply::Stream {
        head: format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n").into_bytes(),
        next: Box::new(|| b"x".to_vec()),
        every,
    }
}

#[tokio::test]
async fn a_body_that_keeps_arriving_is_not_cut_by_the_stall_timeout_but_by_its_deadline() {
    // #timeout=1: one second of silence at most. One byte every 300 ms is no silence.
    let server = Server::start(|_| drip(6, Duration::from_millis(300))).await;
    let client = client(&format!("{}#timeout=1", server.url("/")));
    let began = Instant::now();
    let reply = client.get(&url(&server, "/slow"), &Request::new(Kind::Segment)).await.unwrap();
    assert_eq!(text(reply).await, "xxxxxx");
    assert!(began.elapsed() > Duration::from_millis(1200), "longer than the stall timeout: {:?}", began.elapsed());
    // The same body under a deadline of 700 ms is cut.
    let mut request = Request::new(Kind::Segment);
    request.deadline = Some(Duration::from_millis(700));
    let error = match client.get(&url(&server, "/slow"), &request).await {
        Ok(reply) => reply.bytes().await.unwrap_err(),
        Err(error) => error,
    };
    assert!(format!("{error}").contains("deadline"), "{error}");
}

#[tokio::test]
async fn a_body_that_goes_quiet_is_cut_at_the_stall_timeout() {
    let server = Server::start(|_| drip(6, Duration::from_secs(30))).await;
    let client = client(&format!("{}#timeout=1", server.url("/")));
    let reply = client.get(&url(&server, "/stuck"), &Request::new(Kind::Segment)).await.unwrap();
    let began = Instant::now();
    let error = reply.bytes().await.unwrap_err();
    assert!(format!("{error}").contains("no data"), "{error}");
    assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
}

#[tokio::test]
async fn every_kind_of_body_has_its_cap() {
    let server = Server::start(|req: &Req| match req.path.as_str() {
        "/endless" => Reply::Stream {
            head: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
            next: Box::new(|| {
                let mut chunk = b"1000\r\n".to_vec();
                chunk.extend(std::iter::repeat_n(b'k', 4096));
                chunk.extend_from_slice(b"\r\n");
                chunk
            }),
            every: Duration::from_millis(1),
        },
        "/ten-gigabytes" => Reply::Raw(b"HTTP/1.1 200 OK\r\nContent-Length: 10000000000\r\n\r\nabc".to_vec()),
        "/nine-mib" => Reply::Raw(b"HTTP/1.1 200 OK\r\nContent-Length: 9437184\r\n\r\nabc".to_vec()),
        "/key" => Reply::Raw(full(200, &[], &[7u8; 16])),
        "/big-key" => Reply::Raw(full(200, &[], &[7u8; 5000])),
        _ => Reply::Raw(status(500, &[])),
    })
    .await;
    let client = client(&server.url("/"));
    let over = |error: SourceError| matches!(&error, SourceError::Protocol(m) if m.contains("limit"));
    assert_eq!(
        client.get(&url(&server, "/key"), &Request::new(Kind::Key)).await.unwrap().bytes().await.unwrap().len(),
        16
    );
    let began = Instant::now();
    let endless = client.get(&url(&server, "/endless"), &Request::new(Kind::Key)).await.unwrap();
    assert!(over(endless.bytes().await.unwrap_err()));
    assert!(began.elapsed() < Duration::from_secs(5), "an endless body is cut by the cap");
    for (path, kind) in [("/ten-gigabytes", Kind::Segment), ("/nine-mib", Kind::Playlist), ("/big-key", Kind::Key)] {
        let result = client.get(&url(&server, path), &Request::new(kind)).await;
        let error = match result {
            Ok(reply) => reply.bytes().await.unwrap_err(),
            Err(error) => error,
        };
        assert!(over(error), "{path}");
    }
}

#[tokio::test]
async fn lies_in_the_framing_are_errors_and_never_a_hang() {
    for (name, wire) in [
        ("huge chunk size", &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFF\r\nabc"[..]),
        ("not hex", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\nabc\r\n0\r\n\r\n"),
        ("short body", b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc"),
        ("two lengths", b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Length: 4\r\n\r\nabc"),
    ] {
        let wire = wire.to_vec();
        let server = Server::start(move |_| Reply::Close(wire.clone())).await;
        let client = client(&format!("{}#timeout=1", server.url("/")));
        let result = match client.get(&url(&server, "/"), &Request::new(Kind::Segment)).await {
            Ok(reply) => reply.bytes().await.map(|_| ()),
            Err(error) => Err(error),
        };
        assert!(result.is_err(), "{name}");
    }
}

#[tokio::test]
async fn redirects_stop_at_five() {
    let server = Server::start(|req: &Req| {
        let n: u32 = req.path.trim_start_matches("/r").parse().unwrap_or(0);
        if req.path == "/loop" {
            return Reply::Raw(status(302, &["Location: /loop"]));
        }
        if n >= 5 && req.path != "/r6chain" {
            return Reply::Raw(full(200, &[], b"arrived"));
        }
        Reply::Raw(status(302, &[&format!("Location: /r{}", n + 1)]))
    })
    .await;
    let client = client(&server.url("/"));
    // Five hops (/r0 to /r5) arrive; the sixth hop of a loop does not.
    assert_eq!(text(client.get(&url(&server, "/r0"), &Request::new(Kind::Playlist)).await.unwrap()).await, "arrived");
    let error = client.get(&url(&server, "/loop"), &Request::new(Kind::Playlist)).await.unwrap_err();
    assert!(matches!(&error, SourceError::Protocol(m) if m.contains("redirects")), "{error:?}");
}

#[tokio::test]
async fn credentials_headers_and_cookies_stay_with_their_origin() {
    let other = Server::start(|_| Reply::Raw(full(200, &[], b"elsewhere"))).await;
    let other_port = other.port;
    let home = Server::start(move |req: &Req| match req.path.as_str() {
        "/away" => Reply::Raw(status(302, &[&format!("Location: http://localhost:{other_port}/x")])),
        "/cookies" => {
            let mut head = vec!["Set-Cookie: sig=abc; Path=/".to_owned()];
            head.extend((0..90).map(|i| format!("Set-Cookie: flood{i}=v; Path=/")));
            Reply::Raw(full(200, &head.iter().map(String::as_str).collect::<Vec<_>>(), b"ok"))
        }
        _ if digest_ok(req.header("authorization"), &req.path, "user", "pw", "cams", "n0nce") => {
            Reply::Raw(full(200, &[], b"private"))
        }
        _ => Reply::Raw(status(401, &["WWW-Authenticate: Digest realm=\"cams\", nonce=\"n0nce\", qop=\"auth\""])),
    })
    .await;
    let source = format!("http://user:pw@127.0.0.1:{}/#header=X-Api-Key: k3y", home.port);
    let client = client(&source);
    // The 401 is answered, and the answer is kept for the next path.
    assert_eq!(text(client.get(&url(&home, "/a"), &Request::new(Kind::Playlist)).await.unwrap()).await, "private");
    assert_eq!(text(client.get(&url(&home, "/b"), &Request::new(Kind::Playlist)).await.unwrap()).await, "private");
    let requests = home.requests();
    assert!(requests.iter().filter(|r| r.path == "/b").all(|r| r.header("authorization").is_some()));
    assert!(requests.iter().all(|r| r.header("x-api-key") == Some("k3y")));
    // Cookies: kept at 16, and sent back to the origin that set them.
    client.get(&url(&home, "/cookies"), &Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
    client.get(&url(&home, "/c"), &Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
    let cookie = home.requests().into_iter().rfind(|r| r.path == "/c").unwrap().header("cookie").unwrap().to_owned();
    assert_eq!(cookie.split("; ").count(), 16, "{cookie}");
    assert!(cookie.contains("sig=abc"));
    // A redirect to another origin (localhost is not 127.0.0.1) carries none of it.
    assert_eq!(text(client.get(&url(&home, "/away"), &Request::new(Kind::Playlist)).await.unwrap()).await, "elsewhere");
    let seen = other.requests().remove(0);
    for name in ["authorization", "x-api-key", "cookie"] {
        assert_eq!(seen.header(name), None, "{name} went to the second origin");
    }
}

#[tokio::test]
async fn a_wrong_password_is_refused_once_and_without_a_loop() {
    let server = Server::start(|_| {
        Reply::Raw(status(401, &["WWW-Authenticate: Digest realm=\"cams\", nonce=\"n0nce\", qop=\"auth\""]))
    })
    .await;
    let client = client(&format!("http://user:bad@127.0.0.1:{}/", server.port));
    let error = client.get(&url(&server, "/a"), &Request::new(Kind::Playlist)).await.unwrap_err();
    assert!(matches!(error, SourceError::Auth));
    assert_eq!(server.requests().len(), 2, "one try, one answer, no more");
}

#[tokio::test]
async fn heads_are_bounded() {
    let server = Server::start(|req: &Req| {
        let size: usize = req.path.trim_start_matches('/').parse().unwrap();
        Reply::Raw(full(200, &[&format!("X-Big: {}", "a".repeat(size))], b"ok"))
    })
    .await;
    let client = client(&server.url("/"));
    assert_eq!(text(client.get(&url(&server, "/16384"), &Request::new(Kind::Playlist)).await.unwrap()).await, "ok");
    assert!(client.get(&url(&server, "/1048576"), &Request::new(Kind::Playlist)).await.is_err());
}

#[tokio::test]
async fn the_url_check_sees_the_first_url_and_every_redirect() {
    let server = Server::start(|req: &Req| match req.path.as_str() {
        "/hop" => Reply::Raw(status(302, &["Location: /blocked"])),
        _ => Reply::Raw(full(200, &[], b"ok")),
    })
    .await;
    let check: UrlCheck = std::sync::Arc::new(|url: &Url| {
        if url.path() == "/blocked" { Err(SourceError::Declined("target refused".into())) } else { Ok(()) }
    });
    let client = client_with(&server.url("/"), Duration::from_secs(5), Budget::default(), Some(check));
    assert!(client.get(&url(&server, "/fine"), &Request::new(Kind::Playlist)).await.is_ok());
    assert!(matches!(
        client.get(&url(&server, "/blocked"), &Request::new(Kind::Playlist)).await,
        Err(SourceError::Declined(_))
    ));
    assert!(matches!(
        client.get(&url(&server, "/hop"), &Request::new(Kind::Playlist)).await,
        Err(SourceError::Declined(_))
    ));
    assert_eq!(
        server.requests().iter().filter(|r| r.path == "/blocked").count(),
        0,
        "a refused URL is never requested"
    );
}

#[tokio::test]
async fn connections_are_capped_per_origin_and_for_the_process() {
    let server = Server::start(|_| drip(1000, Duration::from_secs(30))).await;
    let held = Vec::new();
    let client = client(&server.url("/"));
    let mut held = held;
    for _ in 0..4 {
        held.push(client.get(&url(&server, "/s"), &Request::new(Kind::Segment)).await.unwrap());
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 4);
    let mut fifth = Request::new(Kind::Segment);
    fifth.deadline = Some(Duration::from_millis(400));
    let began = Instant::now();
    let error = client.get(&url(&server, "/s"), &fifth).await.unwrap_err();
    assert!(matches!(error, SourceError::Unreachable(_)));
    assert!(began.elapsed() < Duration::from_secs(3));
    assert_eq!(server.connections.load(Ordering::SeqCst), 4, "no fifth connection");
    // Dropping one frees its place.
    held.pop();
    assert!(client.get(&url(&server, "/s"), &Request::new(Kind::Segment)).await.is_ok());
    drop(held);
    // The process-wide budget binds sources that share it.
    let budget = Budget::new(1);
    let (a, b) = (
        client_with(&server.url("/"), Duration::from_secs(5), budget.clone(), None),
        client_with(&server.url("/"), Duration::from_secs(5), budget.clone(), None),
    );
    let _first = a.get(&url(&server, "/s"), &Request::new(Kind::Segment)).await.unwrap();
    assert_eq!(budget.available(), 0);
    let mut quick = Request::new(Kind::Segment);
    quick.deadline = Some(Duration::from_millis(300));
    assert!(b.get(&url(&server, "/s"), &quick).await.is_err());
}

#[tokio::test]
async fn a_body_dropped_half_read_does_not_poison_the_next_request() {
    let server = Server::start(|req: &Req| match req.path.as_str() {
        "/half" => drip(1000, Duration::from_millis(50)),
        _ => Reply::Raw(full(200, &[], b"fine")),
    })
    .await;
    let client = client(&server.url("/"));
    let mut half = client.get(&url(&server, "/half"), &Request::new(Kind::Segment)).await.unwrap();
    assert!(half.chunk().await.unwrap().is_ok());
    drop(half);
    assert_eq!(text(client.get(&url(&server, "/next"), &Request::new(Kind::Playlist)).await.unwrap()).await, "fine");
    assert_eq!(server.connections.load(Ordering::SeqCst), 2, "the half-read connection was closed, not reused");
}

#[tokio::test]
async fn small_redirect_and_error_bodies_are_drained_so_the_connection_lives() {
    let server = Server::start(|req: &Req| match req.path.as_str() {
        "/old" => Reply::Raw(full(301, &["Location: /new"], b"moved")),
        "/gone" => Reply::Raw(full(404, &[], b"nothing here")),
        _ => Reply::Raw(ok("text/plain", b"new")),
    })
    .await;
    let client = client(&server.url("/"));
    assert_eq!(text(client.get(&url(&server, "/old"), &Request::new(Kind::Playlist)).await.unwrap()).await, "new");
    assert!(client.get(&url(&server, "/gone"), &Request::new(Kind::Playlist)).await.is_err());
    assert!(client.get(&url(&server, "/new"), &Request::new(Kind::Playlist)).await.is_ok());
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}
