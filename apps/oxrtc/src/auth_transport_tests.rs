//! The transport over real sockets: a stand-in on 127.0.0.1 (port 0) that
//! answers by path and counts its connections, and the HTTP backend method on
//! top of it.

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::future::join_all;
use oxrtc_auth::http_backend::HttpBackend;
use oxrtc_auth::http_config::HttpBackendConfig;
use oxrtc_core::auth::{Action, AuthRequest, Authorizer, Credentials, DenyKind, Protocol};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

#[derive(Default)]
struct Seen {
    requests: Mutex<Vec<String>>,
    connections: AtomicUsize,
    busy: AtomicUsize,
    peak: AtomicUsize,
}

/// One request: the head and as many body bytes as it declares.
async fn request(socket: &mut TcpStream) -> Option<String> {
    let mut read = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&read).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(str::to_owned))
                .and_then(|n| n.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if body.len() >= length {
                return Some(text);
            }
        }
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => read.extend_from_slice(&chunk[..n]),
        }
    }
}

fn answer(status: &str, headers: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())
}

async fn stand_in() -> (String, Arc<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let seen = Arc::new(Seen::default());
    let shared = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let seen = Arc::clone(&shared);
            seen.connections.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                while let Some(text) = request(&mut socket).await {
                    let path = text.split_whitespace().nth(1).unwrap_or_default().to_owned();
                    seen.requests.lock().expect("lock").push(text);
                    let now = seen.busy.fetch_add(1, Ordering::SeqCst) + 1;
                    seen.peak.fetch_max(now, Ordering::SeqCst);
                    let reply = match path.as_str() {
                        "/slow" => {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            answer("200 OK", "", "")
                        }
                        "/hang" => {
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            return;
                        }
                        "/big" => answer("200 OK", "", &"x".repeat(1025)),
                        "/big-error" => answer("500 No", "", &"x".repeat(1025)),
                        "/tag" => answer("200 OK", "ETag: \"v1\"\r\n", "keys"),
                        "/moved" => answer("302 Found", "Location: /tag\r\n", ""),
                        "/loop" => answer("302 Found", "Location: /loop\r\n", ""),
                        "/away" => answer("302 Found", "Location: http://127.0.0.2:9/tag\r\n", ""),
                        "/deny" => answer("401 No", "", "no"),
                        _ => answer("200 OK", "", "{\"user\":\"from-backend\"}"),
                    };
                    seen.busy.fetch_sub(1, Ordering::SeqCst);
                    if socket.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (format!("http://127.0.0.1:{port}"), seen)
}

fn post(url: String) -> HttpPost {
    HttpPost {
        url,
        timeout: Duration::from_secs(5),
        max_body: 1024,
        pin: None,
        headers: vec![("Authorization".into(), "Bearer backend".into())],
        body: b"{\"a\":1}".to_vec(),
    }
}

fn get(url: String) -> HttpGet {
    HttpGet { url, timeout: Duration::from_secs(5), max_body: 1024, pin: None, if_none_match: None }
}

#[tokio::test]
async fn a_post_carries_the_json_and_the_headers_and_follows_nothing() {
    let (base, seen) = stand_in().await;
    let transport = CallerTransport::new();
    let got = transport.post_json(&post(format!("{base}/auth?k=v"))).await.expect("answer");
    assert_eq!(got.status, 200);
    let sent = seen.requests.lock().expect("lock")[0].clone();
    assert!(sent.starts_with("POST /auth?k=v HTTP/1.1"), "{sent}");
    let lower = sent.to_ascii_lowercase();
    assert!(lower.contains("content-type: application/json") && lower.contains("authorization: bearer backend"));
    assert!(sent.ends_with("{\"a\":1}"));
    let got = transport.post_json(&post(format!("{base}/moved"))).await.expect("a 302 is the answer");
    assert_eq!(got.status, 302);
    assert_eq!(seen.requests.lock().expect("lock").len(), 2);
}

#[tokio::test]
async fn a_get_follows_redirects_within_the_origin_only() {
    let (base, seen) = stand_in().await;
    let transport = CallerTransport::new();
    let got = transport.get(&get(format!("{base}/moved"))).await.expect("followed");
    assert_eq!((got.status, got.etag.as_deref(), got.body.as_slice()), (200, Some("\"v1\""), &b"keys"[..]));
    assert_eq!(transport.get(&get(format!("{base}/away"))).await, Err(TransportError::Redirect));
    let before = seen.requests.lock().expect("lock").len();
    assert_eq!(transport.get(&get(format!("{base}/loop"))).await, Err(TransportError::Redirect));
    assert_eq!(seen.requests.lock().expect("lock").len() - before, 1 + MAX_REDIRECTS);
    let mut conditional = get(format!("{base}/tag"));
    conditional.if_none_match = Some("\"v1\"".into());
    transport.get(&conditional).await.expect("answer");
    let last = seen.requests.lock().expect("lock").last().cloned().unwrap_or_default();
    assert!(last.to_ascii_lowercase().contains("if-none-match: \"v1\""), "{last}");
}

#[test]
fn a_redirect_may_only_upgrade_the_same_host() {
    let from = Url::parse("http://idp.lan/keys").expect("url");
    assert!(follows(&from, "https://idp.lan/keys").is_ok());
    assert!(follows(&from, "https://other.lan/keys").is_err());
    assert!(follows(&from, "http://idp.lan:81/keys").is_err());
    assert!(follows(&from, "http://u@idp.lan/keys").is_err());
    let from = Url::parse("https://idp.lan/keys").expect("url");
    assert!(follows(&from, "http://idp.lan/keys").is_err());
}

#[tokio::test]
async fn the_bounds_and_the_failures() {
    let (base, _) = stand_in().await;
    let transport = CallerTransport::new();
    assert_eq!(transport.post_json(&post(format!("{base}/big"))).await, Err(TransportError::TooLarge));
    let cut = transport.post_json(&post(format!("{base}/big-error"))).await.expect("a status still says");
    assert_eq!((cut.status, cut.body.len()), (500, 1024));
    let mut hang = post(format!("{base}/hang"));
    hang.timeout = Duration::from_millis(300);
    assert_eq!(transport.post_json(&hang).await, Err(TransportError::Timeout));
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("address").port()
    };
    let refused = transport.post_json(&post(format!("http://127.0.0.1:{closed}/a"))).await;
    assert_eq!(refused, Err(TransportError::Connect));
    for url in ["ftp://h/a", "http://u:p@h/a", "not a url"] {
        assert_eq!(transport.post_json(&post(url.into())).await, Err(TransportError::BadUrl), "{url}");
    }
    // a server that answers in clear is no TLS server: the handshake fails
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            let mut rest = [0u8; 2048];
            let _ = socket.read(&mut rest).await;
        }
    });
    let tls = transport.post_json(&post(format!("https://127.0.0.1:{port}/a"))).await;
    assert_eq!(tls, Err(TransportError::Tls));
}

#[tokio::test]
async fn forty_readers_of_a_slow_backend_reuse_its_connections_and_stay_under_the_bound() {
    let (base, seen) = stand_in().await;
    let mut config = HttpBackendConfig::new(format!("{base}/slow"));
    config.max_in_flight = 4;
    let backend = HttpBackend::new(config, Arc::new(CallerTransport::new()));
    let ip = std::net::IpAddr::from([127, 0, 0, 1]);
    let requests: Vec<_> = (0..40)
        .map(|_| {
            AuthRequest::new(Action::Read, "cam1", Protocol::Hls, ip)
                .with_credentials(Credentials::Password { user: "u".into(), pass: "p".into() })
        })
        .collect();
    let answers = join_all(requests.iter().map(|request| backend.authorize(request))).await;
    assert!(answers.iter().all(Result::is_ok), "{:?}", answers.iter().find(|a| a.is_err()));
    assert_eq!(seen.peak.load(Ordering::SeqCst), 4, "the backend never sees more than max_in_flight");
    assert_eq!(seen.requests.lock().expect("lock").len(), 40);
    assert!(seen.connections.load(Ordering::SeqCst) <= 8, "kept: {}", seen.connections.load(Ordering::SeqCst));
}

#[tokio::test]
async fn the_method_over_the_wire_takes_the_backend_s_user_and_its_no() {
    let (base, _) = stand_in().await;
    let transport: Arc<CallerTransport> = Arc::new(CallerTransport::new());
    let ip = std::net::IpAddr::from([127, 0, 0, 1]);
    let request = AuthRequest::new(Action::Read, "cam1", Protocol::Rtsp, ip)
        .with_credentials(Credentials::Password { user: "u".into(), pass: "p".into() });
    let allow = HttpBackend::new(HttpBackendConfig::new(format!("{base}/ok")), transport.clone());
    assert_eq!(&*allow.authorize(&request).await.expect("allow").user, "from-backend");
    let deny = HttpBackend::new(HttpBackendConfig::new(format!("{base}/deny")), transport);
    assert_eq!(deny.authorize(&request).await.expect_err("deny").kind, DenyKind::Credentials);
}
