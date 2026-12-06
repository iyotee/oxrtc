//! HTTPS (`api.tls_listen`, D62): the API, the login and `/api/ws` served over
//! TLS by the listener's own bounds; a handshake that stalls is cut and holds
//! nobody else up.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_api::{ALPN, ApiState, Binding, Edge, ServeLimits, serve_on};
use oxrtc_core::{CancellationToken, Codec};
use oxrtc_net::testing::{Identity, client, identity};
use oxrtc_net::{ServerTls, TrustedProxies};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

struct Https {
    addr: SocketAddr,
    id: Identity,
    cancel: CancellationToken,
    task: JoinHandle<std::io::Result<()>>,
}

async fn serve_tls(state: ApiState, limits: ServeLimits) -> Https {
    let id = identity(&["localhost", "127.0.0.1"]);
    let tls = ServerTls::load(&id.cert_pem, &id.key_pem, ALPN).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let edge = Edge { tls: Some(tls), trusted_proxies: TrustedProxies::default() };
    let task = tokio::spawn(serve_on(Binding::Tcp(listener), oxrtc_api::router(state), cancel.clone(), limits, edge));
    Https { addr, id, cancel, task }
}

fn state() -> ApiState {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam1"]).unwrap();
    ApiState::new(hub, "1.2.3-test", auth())
}

async fn secure(server: &Https) -> tokio_rustls::client::TlsStream<TcpStream> {
    let socket = TcpStream::connect(server.addr).await.unwrap();
    client(&server.id.cert_der).connect(ServerName::try_from("localhost").unwrap(), socket).await.unwrap()
}

/// One request and its whole answer (`Connection: close`).
async fn https(server: &Https, request: &str) -> String {
    let mut tls = secure(server).await;
    tls.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), tls.read_to_end(&mut answer)).await;
    String::from_utf8_lossy(&answer).into_owned()
}

fn get(path: &str, authorization: Option<&str>) -> String {
    let auth = authorization.map(|a| format!("Authorization: {a}\r\n")).unwrap_or_default();
    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Connection: close\r\n\r\n")
}

#[tokio::test]
async fn the_api_is_served_over_https_behind_its_credential() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let bearer = format!("Bearer {TOKEN}");
    let answer = https(&server, &get("/api", Some(&bearer))).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("\"version\""), "{answer}");
    let refused = https(&server, &get("/api", None)).await;
    assert!(refused.starts_with("HTTP/1.1 401"), "{refused}");
    let streams = https(&server, &get("/api/streams", Some(&bearer))).await;
    assert!(streams.contains("\"cam\""), "{streams}");
    server.cancel.cancel();
}

#[tokio::test]
async fn http_requests_keep_alive_over_one_tls_connection() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let mut tls = secure(&server).await;
    let bearer = format!("Bearer {TOKEN}");
    for _ in 0..3 {
        let request = format!("GET /api HTTP/1.1\r\nHost: localhost\r\nAuthorization: {bearer}\r\n\r\n");
        tls.write_all(request.as_bytes()).await.unwrap();
        let mut seen = Vec::new();
        let mut chunk = [0u8; 4096];
        // The head, then as many body bytes as it says.
        let (head_len, body_len) = loop {
            let text = String::from_utf8_lossy(&seen).into_owned();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                break (end + 4, length);
            }
            let n = tokio::time::timeout(Duration::from_secs(5), tls.read(&mut chunk)).await.unwrap().unwrap();
            assert!(n > 0, "closed after {text}");
            seen.extend_from_slice(&chunk[..n]);
        };
        while seen.len() < head_len + body_len {
            let n = tokio::time::timeout(Duration::from_secs(5), tls.read(&mut chunk)).await.unwrap().unwrap();
            assert!(n > 0);
            seen.extend_from_slice(&chunk[..n]);
        }
        assert!(String::from_utf8_lossy(&seen).starts_with("HTTP/1.1 200"));
    }
    server.cancel.cancel();
}

#[tokio::test]
async fn a_login_over_https_sets_a_secure_cookie_without_any_proxy_header() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let body = serde_json::json!({ "token": TOKEN }).to_string();
    let request = format!(
        "POST /api/login HTTP/1.1\r\nHost: localhost:{}\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        server.addr.port(),
        body.len()
    );
    let answer = https(&server, &request).await;
    assert!(answer.starts_with("HTTP/1.1 200") || answer.starts_with("HTTP/1.1 204"), "{answer}");
    let cookie = answer.lines().find(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).expect("a cookie");
    assert!(cookie.contains("Secure") && cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("__Host-"), "{cookie}");
    server.cancel.cancel();
}

#[tokio::test]
async fn a_websocket_opens_over_tls() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let tls = secure(&server).await;
    let mut request = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!(
        "wss://localhost:{}/api/ws?src=cam",
        server.addr.port()
    ))
    .unwrap();
    request.headers_mut().insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    let (mut ws, response) = tokio_tungstenite::client_async(request, tls).await.unwrap();
    assert_eq!(response.status().as_u16(), 101);
    use futures_util::SinkExt;
    ws.send(tokio_tungstenite::tungstenite::Message::Close(None)).await.unwrap();
    server.cancel.cancel();
}

#[tokio::test]
async fn a_client_that_does_not_trust_the_certificate_gets_nothing() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let stranger = identity(&["localhost"]);
    let socket = TcpStream::connect(server.addr).await.unwrap();
    let outcome = client(&stranger.cert_der).connect(ServerName::try_from("localhost").unwrap(), socket).await;
    assert!(outcome.is_err());
    // And the server is still there for the one that does.
    let bearer = format!("Bearer {TOKEN}");
    assert!(https(&server, &get("/api", Some(&bearer))).await.starts_with("HTTP/1.1 200"));
    server.cancel.cancel();
}

#[tokio::test]
async fn plain_http_on_the_https_port_is_not_served() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let mut socket = TcpStream::connect(server.addr).await.unwrap();
    let bearer = format!("Bearer {TOKEN}");
    socket.write_all(get("/api", Some(&bearer)).as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut answer)).await;
    let text = String::from_utf8_lossy(&answer);
    assert!(!text.contains("HTTP/1.1 200") && !text.contains("version"), "{text}");
    server.cancel.cancel();
}

#[tokio::test]
async fn plain_http_on_the_https_port_is_told_so_as_go_servers_do() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let mut socket = TcpStream::connect(server.addr).await.unwrap();
    socket.write_all(get("/api", None).as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut answer)).await.unwrap().unwrap();
    let text = String::from_utf8_lossy(&answer);
    assert!(text.starts_with("HTTP/1.1 400"), "{text}");
    assert!(text.ends_with("Client sent an HTTP request to an HTTPS server.\n"), "{text}");
    // Every method, and a request that arrives in pieces.
    for start in ["POST /api/webrtc?src=cam HTTP/1.1\r\n\r\n", "OPTIONS * HTTP/1.1\r\n\r\n"] {
        let mut socket = TcpStream::connect(server.addr).await.unwrap();
        socket.write_all(start.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut answer)).await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 400"), "{start}");
    }
    let mut slow = TcpStream::connect(server.addr).await.unwrap();
    slow.write_all(b"GE").await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    slow.write_all(b"T /api HTTP/1.1\r\n\r\n").await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), slow.read_to_end(&mut answer)).await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 400"));
    // TLS is still served on the same port.
    let bearer = format!("Bearer {TOKEN}");
    assert!(https(&server, &get("/api", Some(&bearer))).await.starts_with("HTTP/1.1 200"));
    server.cancel.cancel();
}

#[tokio::test]
async fn bytes_that_are_neither_tls_nor_http_get_no_http_answer() {
    let server = serve_tls(state(), ServeLimits::default()).await;
    let mut socket = TcpStream::connect(server.addr).await.unwrap();
    socket.write_all(b"SSH-2.0-test\r\n").await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut answer)).await.unwrap();
    assert!(!String::from_utf8_lossy(&answer).contains("HTTP/1.1"), "{answer:?}");
    server.cancel.cancel();
}

#[tokio::test]
async fn a_request_started_and_never_finished_on_the_https_port_is_cut_at_the_handshake_timeout() {
    let limits = ServeLimits { handshake_timeout: Duration::from_millis(300), ..ServeLimits::default() };
    let server = serve_tls(state(), limits).await;
    let mut half = TcpStream::connect(server.addr).await.unwrap();
    half.write_all(b"GE").await.unwrap();
    let mut buf = [0u8; 64];
    let started = tokio::time::Instant::now();
    let read = tokio::time::timeout(Duration::from_secs(3), half.read(&mut buf)).await.expect("never cut");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    assert!(started.elapsed() >= Duration::from_millis(250), "{:?}", started.elapsed());
    server.cancel.cancel();
}

#[tokio::test]
async fn a_handshake_that_stalls_is_cut_and_holds_nobody_else_up() {
    let limits = ServeLimits { handshake_timeout: Duration::from_millis(400), ..ServeLimits::default() };
    let server = serve_tls(state(), limits).await;
    // One that never says anything, one that starts a hello and stops.
    let mut silent = TcpStream::connect(server.addr).await.unwrap();
    let mut half = TcpStream::connect(server.addr).await.unwrap();
    half.write_all(&[0x16, 0x03, 0x01, 0x02, 0x00, 0x01]).await.unwrap();
    // Meanwhile a real client is served at once.
    let bearer = format!("Bearer {TOKEN}");
    let started = tokio::time::Instant::now();
    assert!(https(&server, &get("/api", Some(&bearer))).await.starts_with("HTTP/1.1 200"));
    assert!(
        started.elapsed() < Duration::from_millis(350),
        "a stalled handshake held the listener: {:?}",
        started.elapsed()
    );
    // The stalled ones are closed soon after the timeout, not at the idle timeout (75 s).
    for socket in [&mut silent, &mut half] {
        let mut buf = [0u8; 64];
        let outcome = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match socket.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .await;
        assert!(outcome.is_ok(), "a stalled handshake was never cut");
    }
    assert!(started.elapsed() >= Duration::from_millis(350), "cut before its timeout: {:?}", started.elapsed());
    server.cancel.cancel();
}

#[tokio::test]
async fn tls_connections_are_held_to_the_listener_s_per_address_bound() {
    let limits = ServeLimits { max_connections_per_ip: 2, ..ServeLimits::default() };
    let server = serve_tls(state(), limits).await;
    let first = secure(&server).await;
    let second = secure(&server).await;
    // The third is closed as it is accepted, before any handshake.
    let mut third = TcpStream::connect(server.addr).await.unwrap();
    let mut buf = [0u8; 8];
    let read = tokio::time::timeout(Duration::from_secs(3), third.read(&mut buf)).await.unwrap();
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    drop((first, second));
    server.cancel.cancel();
}

#[tokio::test]
async fn the_server_stops_with_its_tls_connections_open() {
    let server =
        serve_tls(state(), ServeLimits { shutdown_grace: Duration::from_millis(300), ..ServeLimits::default() }).await;
    let _open = secure(&server).await;
    server.cancel.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(5), server.task).await;
    assert!(stopped.is_ok(), "the HTTPS listener did not stop");
}
