//! The listeners of D62 through the application's own start: HTTPS and RTSPS
//! beside the plain ones, a bad certificate refused naming its key, the
//! prefix, and the proxies in front.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;

use oxrtc::{App, StartError};
use oxrtc_api::config::{Config, parse};
use oxrtc_net::testing::{Identity, connect, identity};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use common::{Reply, Request};

const ANY: &str = "127.0.0.1:0";

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

fn config(id: &Identity, api_extra: &str, rtsp_extra: &str) -> Config {
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\n  token: \"right\"\n  tls_listen: \"{ANY}\"\n  \
         tls_cert: {}\n  tls_key: {}\n{api_extra}rtsp:\n  listen: \"{ANY}\"\n  tls_listen: \"{ANY}\"\n  tls_cert: {}\n  \
         tls_key: {}\n{rtsp_extra}webrtc:\n  listen: \"{ANY}\"\n",
        quoted(&id.cert_pem),
        quoted(&id.key_pem),
        quoted(&id.cert_pem),
        quoted(&id.key_pem),
    );
    parse(&text).unwrap().0
}

async fn https(addr: SocketAddr, id: &Identity, request: &str) -> String {
    let mut tls = connect(addr, &id.cert_der, "localhost").await;
    tls.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw).await;
    String::from_utf8_lossy(&raw).into_owned()
}

#[tokio::test]
async fn https_and_rtsps_are_served_beside_the_plain_listeners() {
    let id = identity(&["localhost", "127.0.0.1"]);
    let app = App::start(&config(&id, "", ""), None).await.unwrap();
    let addresses = app.addresses();
    let tls = addresses.api_tls.expect("an HTTPS address");
    let rtsps = addresses.rtsp_tls.expect("an RTSPS address");
    assert_ne!(tls, addresses.api);
    // Basic over TLS, and no credential at all.
    let get = "GET /api HTTP/1.1\r\nHost: localhost\r\nAuthorization: Basic dTpw\r\nConnection: close\r\n\r\n";
    let answer = https(tls, &id, get).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("\"version\""), "{answer}");
    let anonymous = https(tls, &id, "GET /api HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
    assert!(anonymous.starts_with("HTTP/1.1 401"), "{anonymous}");
    // The plain listener answers the same.
    let plain = Request::new("GET", "/api").auth("u", "p").send(addresses.api).await;
    assert_eq!(plain.status, 200);
    // RTSPS answers an OPTIONS as the plain RTSP port does.
    let mut secure = connect(rtsps, &id.cert_der, "localhost").await;
    secure.write_all(b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n").await.unwrap();
    let mut chunk = [0u8; 512];
    let n = secure.read(&mut chunk).await.unwrap();
    assert!(String::from_utf8_lossy(&chunk[..n]).starts_with("RTSP/1.0 200"));
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn an_empty_api_listen_with_a_tls_listener_serves_https_alone() {
    let id = identity(&["localhost"]);
    let text = format!(
        "api:\n  listen: \"\"\n  username: \"u\"\n  password: \"p\"\n  tls_listen: \"{ANY}\"\n  tls_cert: {}\n  tls_key: {}\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n",
        quoted(&id.cert_pem),
        quoted(&id.key_pem)
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addresses = app.addresses();
    assert_eq!(Some(addresses.api), addresses.api_tls, "the one API address is the HTTPS one");
    let get = "GET /api HTTP/1.1\r\nHost: localhost\r\nAuthorization: Basic dTpw\r\nConnection: close\r\n\r\n";
    assert!(https(addresses.api, &id, get).await.starts_with("HTTP/1.1 200"));
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_bad_certificate_or_key_stops_the_start_and_names_the_key() {
    let id = identity(&["localhost"]);
    let other = identity(&["localhost"]);
    let secret = "SECRET-KEY-MATERIAL";
    let garbage = format!("-----BEGIN PRIVATE KEY-----\n{secret}\n-----END PRIVATE KEY-----\n");
    let broken = Identity { key_pem: garbage, ..id.clone() };
    let mismatched = Identity { key_pem: other.key_pem.clone(), ..id.clone() };
    let missing = Identity { cert_pem: "/nowhere/server.crt".into(), ..id.clone() };
    for (identity, section, key) in
        [(&broken, "api", "api.tls_key"), (&mismatched, "api", "api.tls_key"), (&missing, "api", "api.tls_cert")]
    {
        let config = config(identity, "", "");
        let error = App::start(&config, None).await.unwrap_err();
        assert!(matches!(error, StartError::Config(_)), "{section}: {error}");
        let text = error.to_string();
        assert!(text.contains(key), "{key} not named in {text}");
        assert!(!text.contains(secret) && !text.contains("/nowhere"), "a value was quoted: {text}");
    }
    // RTSPS: its own keys are named.
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\nrtsp:\n  listen: \"{ANY}\"\n  tls_listen: \"{ANY}\"\n  \
         tls_cert: {}\n  tls_key: {}\nwebrtc:\n  listen: \"{ANY}\"\n",
        quoted(&id.cert_pem),
        quoted(&broken.key_pem)
    );
    let error = App::start(&parse(&text).unwrap().0, None).await.unwrap_err();
    assert!(error.to_string().contains("rtsp.tls_key") && !error.to_string().contains(secret), "{error}");
    // A listener with no certificate at all.
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\n  tls_listen: \"{ANY}\"\nrtsp:\n  listen: \"{ANY}\"\n\
         webrtc:\n  listen: \"{ANY}\"\n"
    );
    let error = App::start(&parse(&text).unwrap().0, None).await.unwrap_err();
    assert!(error.to_string().contains("api.tls_cert"), "{error}");
}

async fn wrong_login(addr: SocketAddr, base: &str, forwarded: &str) -> u16 {
    let target = format!("{base}/api/login");
    let reply: Reply = Request::new("POST", &target)
        .header("Host", "localhost")
        .header("Sec-Fetch-Site", "same-origin")
        .header("X-Forwarded-For", forwarded)
        .body("application/json", br#"{"token":"wrong"}"#)
        .send(addr)
        .await;
    reply.status
}

#[tokio::test]
async fn trusted_proxies_count_each_client_on_its_own_and_an_unlisted_peer_is_not_believed() {
    let id = identity(&["localhost"]);
    // Listed: five wrong logins of one client end its minute, another client's is its own.
    let app = App::start(&config(&id, "  trusted_proxies: [\"127.0.0.0/8\"]\n", ""), None).await.unwrap();
    let api = app.addresses().api;
    for _ in 0..5 {
        assert_eq!(wrong_login(api, "", "203.0.113.1").await, 401);
    }
    assert_eq!(wrong_login(api, "", "203.0.113.1").await, 429, "the first client is at its limit");
    assert_eq!(wrong_login(api, "", "203.0.113.2").await, 401, "another client behind the proxy is not");
    assert!(app.shutdown().await);
    // Not listed: the header is not read, every caller is the peer.
    let app = App::start(&config(&id, "", ""), None).await.unwrap();
    let api = app.addresses().api;
    for n in 1..=5 {
        assert_eq!(wrong_login(api, "", &format!("203.0.113.{n}")).await, 401);
    }
    assert_eq!(wrong_login(api, "", "203.0.113.99").await, 429, "a forged header does not make a new client");
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn a_base_path_serves_the_routes_under_it_alone() {
    let id = identity(&["localhost"]);
    let app = App::start(&config(&id, "  base_path: \"/rtc/\"\n", ""), None).await.unwrap();
    let addresses = app.addresses();
    let under = Request::new("GET", "/rtc/api").auth("u", "p").send(addresses.api).await;
    assert_eq!(under.status, 200, "{}", under.text());
    let outside = Request::new("GET", "/api").auth("u", "p").send(addresses.api).await;
    assert_eq!(outside.status, 404);
    let get = "GET /rtc/api HTTP/1.1\r\nHost: localhost\r\nAuthorization: Basic dTpw\r\nConnection: close\r\n\r\n";
    assert!(https(addresses.api_tls.unwrap(), &id, get).await.starts_with("HTTP/1.1 200"));
    assert!(app.shutdown().await);
}
