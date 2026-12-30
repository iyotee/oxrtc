//! `/onvif/` on the API's router and on a listener of its own (F18 OVC3, D199):
//! outside the API's credential, with the device's own limits.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::{OnvifContext, OnvifDevice, OnvifRequest, OnvifResponse, ServeLimits};
use oxrtc_core::CancellationToken;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A device that says what it was given.
#[derive(Debug, Default)]
struct Echo {
    seen: Mutex<Vec<(String, String, usize, OnvifContext)>>,
}

impl OnvifDevice for Echo {
    fn handle(&self, request: OnvifRequest) -> OnvifResponse {
        let OnvifRequest { method, target, prefix, headers, body, context } = request;
        self.seen.lock().unwrap().push((method, target.clone(), body.len(), context));
        let has_api_credential = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let under = if prefix.is_empty() { String::new() } else { format!(" under {prefix}") };
        OnvifResponse {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "application/soap+xml".to_owned())],
            body: Bytes::from(format!("device {target} {} {has_api_credential}{under}", body.len())),
        }
    }
}

fn api(device: Arc<Echo>) -> Api {
    Api::build(|s| s.with_onvif(device))
}

#[tokio::test]
async fn the_device_answers_without_the_apis_credential_while_the_api_still_wants_it() {
    let device = Arc::new(Echo::default());
    let api = api(device.clone());
    let reply = api.send(Method::POST, "/onvif/device_service", b"<x/>".to_vec(), None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.text(), "device /onvif/device_service 4 false");
    assert_eq!(api.send(Method::GET, "/api/streams", Vec::new(), None).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn every_path_under_onvif_reaches_the_device_for_every_method() {
    let device = Arc::new(Echo::default());
    let api = api(device.clone());
    for (method, path) in [
        (Method::POST, "/onvif"),
        (Method::POST, "/onvif/"),
        (Method::POST, "/onvif/x/y/z"),
        (Method::GET, "/onvif/"),
        (Method::DELETE, "/onvif/media_service"),
        (Method::POST, "/onvif/snapshot/cam.jpg?a=1"),
    ] {
        let reply = api.send(method.clone(), path, Vec::new(), None).await;
        assert_eq!(reply.status, StatusCode::OK, "{method} {path}");
    }
    assert_eq!(device.seen.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn a_device_credential_in_authorization_is_handed_to_the_device_not_checked_by_the_api() {
    let device = Arc::new(Echo::default());
    let api = api(device);
    let wrong_for_the_api = basic("nobody", "nothing");
    let reply = api.send(Method::POST, "/onvif/device_service", Vec::new(), Some(&wrong_for_the_api)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.text(), "device /onvif/device_service 0 true");
}

/// A browser names the page that sends a request: another site's page does
/// not get to write to the device with the credential the browser keeps, or
/// to an open one. No ONVIF client sends `Origin`.
#[tokio::test]
async fn another_sites_page_may_not_post_to_the_device() {
    let device = Arc::new(Echo::default());
    let api = api(device.clone());
    let cached = basic(USER, PASS);
    let host = (header::HOST, b"cam.lan:1984".as_slice());
    let evil = [host.clone(), (header::ORIGIN, b"http://evil.example".as_slice())];
    let reply = api.send_with(Method::POST, "/onvif/device_service", Vec::new(), Some(&cached), &evil).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(device.seen.lock().unwrap().is_empty(), "the device is not told");
    let own = [host, (header::ORIGIN, b"http://cam.lan:1984".as_slice())];
    let reply = api.send_with(Method::POST, "/onvif/device_service", Vec::new(), None, &own).await;
    assert_eq!(reply.status, StatusCode::OK);

    let (addr, cancel, device) = standalone(oxrtc_api::onvif::listener_limits()).await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = post("/onvif/device_service", "<x/>").replacen("\r\n", "\r\nOrigin: http://evil.example\r\n", 1);
    stream.write_all(request.as_bytes()).await.unwrap();
    let answer = read_some(&mut stream).await;
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    assert!(device.seen.lock().unwrap().is_empty());
    cancel.cancel();
}

/// HTTP Digest signs the request target as the client wrote it: under
/// `api.base_path` the device is told the whole of it, not what is left after
/// the base path is taken off (a right password was then refused, and counted
/// as a guess).
#[tokio::test]
async fn under_a_base_path_the_device_is_told_the_target_the_client_wrote() {
    let device = Arc::new(Echo::default());
    let api = Api::build({
        let device = device.clone();
        |s| s.with_base_path("/oxrtc").with_onvif(device)
    });
    let reply = api.send(Method::POST, "/oxrtc/onvif/device_service?a=1", b"<x/>".to_vec(), None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.text(), "device /oxrtc/onvif/device_service?a=1 4 false under /oxrtc");
}

#[tokio::test]
async fn a_body_over_64_kib_is_refused_before_the_device_sees_it() {
    let device = Arc::new(Echo::default());
    let api = api(device.clone());
    let reply = api.send(Method::POST, "/onvif/device_service", vec![b' '; 64 * 1024 + 1], None).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(device.seen.lock().unwrap().is_empty());
    let exact = api.send(Method::POST, "/onvif/device_service", vec![b' '; 64 * 1024], None).await;
    assert_eq!(exact.status, StatusCode::OK);
}

#[tokio::test]
async fn the_answers_are_never_cached_or_sniffed() {
    let api = api(Arc::new(Echo::default()));
    let reply = api.send(Method::POST, "/onvif/device_service", Vec::new(), None).await;
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert_eq!(reply.headers.get("x-content-type-options").unwrap(), "nosniff");
}

#[tokio::test]
async fn without_a_device_there_is_no_onvif_route() {
    let api = Api::new();
    let reply = api.send(Method::POST, "/onvif/device_service", Vec::new(), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "the API's own credential guards what is not the device's");
}

async fn standalone(limits: ServeLimits) -> (SocketAddr, CancellationToken, Arc<Echo>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let device = Arc::new(Echo::default());
    tokio::spawn(oxrtc_api::onvif::serve_with_limits_of(listener, device.clone(), cancel.clone(), limits));
    (addr, cancel, device)
}

fn post(path: &str, body: &str) -> String {
    format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}", body.len())
}

async fn read_some(stream: &mut TcpStream) -> String {
    let mut buf = [0u8; 2048];
    let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buf)).await.unwrap().unwrap();
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[tokio::test]
async fn the_own_listener_serves_the_device_and_knows_its_own_address() {
    let (addr, cancel, device) = standalone(oxrtc_api::onvif::listener_limits()).await;
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(post("/onvif/device_service", "<x/>").as_bytes()).await.unwrap();
    let text = read_some(&mut c).await;
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(text.contains("device /onvif/device_service 4 false"), "{text}");
    c.write_all(b"GET /api/streams HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    assert!(read_some(&mut c).await.starts_with("HTTP/1.1 404"), "the API is not on this listener");
    let seen = device.seen.lock().unwrap().clone();
    let context = seen[0].3;
    assert_eq!(context.local, Some(addr));
    assert_eq!(context.peer.map(|p| p.ip()), Some(addr.ip()));
    assert!(!context.secure);
    cancel.cancel();
}

#[tokio::test]
async fn the_own_listener_closes_a_head_that_trickles() {
    let limits = ServeLimits {
        head_timeout: Duration::from_millis(400),
        first_byte_timeout: Duration::from_millis(400),
        ..oxrtc_api::onvif::listener_limits()
    };
    let (addr, cancel, _) = standalone(limits).await;
    let mut slow = TcpStream::connect(addr).await.unwrap();
    slow.write_all(b"POST /onvif/device_service HTTP/1.1\r\nHost: x\r\n").await.unwrap();
    let mut buf = [0u8; 256];
    let closed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if slow.write_all(b"X-Slow: 1\r\n").await.is_err() {
                return true;
            }
            if matches!(
                tokio::time::timeout(Duration::from_millis(1), slow.read(&mut buf)).await,
                Ok(Ok(0)) | Ok(Err(_))
            ) {
                return true;
            }
        }
    })
    .await;
    assert_eq!(closed, Ok(true), "a head that trickles is closed");
    cancel.cancel();
}

#[tokio::test]
async fn the_own_listener_lets_go_of_a_connection_past_its_per_address_limit() {
    let limits = ServeLimits { max_connections: 8, max_connections_per_ip: 2, ..oxrtc_api::onvif::listener_limits() };
    let (addr, cancel, _) = standalone(limits).await;
    let mut buf = [0u8; 256];
    let mut first = TcpStream::connect(addr).await.unwrap();
    first.write_all(post("/onvif/", "").as_bytes()).await.unwrap();
    assert!(read_some(&mut first).await.starts_with("HTTP/1.1 200"));
    let mut second = TcpStream::connect(addr).await.unwrap();
    second.write_all(post("/onvif/", "").as_bytes()).await.unwrap();
    assert!(read_some(&mut second).await.starts_with("HTTP/1.1 200"));
    let mut third = TcpStream::connect(addr).await.unwrap();
    let _ = third.write_all(post("/onvif/", "").as_bytes()).await;
    let closed = tokio::time::timeout(Duration::from_secs(3), third.read(&mut buf)).await;
    assert!(matches!(closed, Ok(Ok(0)) | Ok(Err(_))), "a third connection from one address is let go: {closed:?}");
    cancel.cancel();
}

#[test]
fn the_own_listeners_bounds_are_the_plans() {
    let l = oxrtc_api::onvif::listener_limits();
    assert_eq!((l.max_connections, l.max_connections_per_ip), (64, 16));
    assert_eq!(l.head_timeout, Duration::from_secs(5));
    assert_eq!(l.idle_timeout, Duration::from_secs(60));
    assert_eq!(oxrtc_api::onvif::REQUEST_TIMEOUT, Duration::from_secs(20));
    assert_eq!(oxrtc_api::MAX_ONVIF_BODY, 64 * 1024);
}
