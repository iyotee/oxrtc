//! Proof of `OVB1`'s transport on a fixture device: the answer cap, the
//! redirect policy (one same-host `http`-to-`https` upgrade and nothing
//! else), the admission limit, and the status-to-`SourceError` mapping this
//! step already owns.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::{Reply, Server, chunked, http10_close_delimited, ok, status};
use oxrtc_core::SourceError;
use oxrtc_net::Tls;
use oxrtc_onvif_client::SoapTransport;
use url::Url;

fn tls() -> Arc<Tls> {
    Arc::new(Tls::new(Vec::new()))
}

fn envelope() -> Bytes {
    Bytes::from_static(b"<Envelope><Body><GetSystemDateAndTime/></Body></Envelope>")
}

#[tokio::test]
async fn a_normal_soap_answer_comes_back_whole() {
    let server = Server::start(|_req| Reply::Raw(ok(b"<Envelope><Body><DateTime/></Body></Envelope>"))).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let answer =
        transport.post("", "http://www.onvif.org/ver10/device/wsdl/GetSystemDateAndTime", envelope()).await.unwrap();
    assert_eq!(answer, Bytes::from_static(b"<Envelope><Body><DateTime/></Body></Envelope>"));
    let sent = &server.requests()[0];
    assert_eq!(sent.path, "/onvif/device_service");
    assert_eq!(sent.header("SOAPAction"), Some("http://www.onvif.org/ver10/device/wsdl/GetSystemDateAndTime"));
}

#[tokio::test]
async fn a_chunked_answer_is_reassembled() {
    let server = Server::start(|_req| Reply::Raw(chunked(&[b"<Envelope>", b"<Body/></Envelope>"]))).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let answer = transport.post("", "x", envelope()).await.unwrap();
    assert_eq!(answer, Bytes::from_static(b"<Envelope><Body/></Envelope>"));
}

#[tokio::test]
async fn an_http_1_0_close_delimited_answer_is_read_to_the_end() {
    let server =
        Server::start(|_req| Reply::CloseDelimited(http10_close_delimited(b"<Envelope><Body/></Envelope>"))).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let answer = transport.post("", "x", envelope()).await.unwrap();
    assert_eq!(answer, Bytes::from_static(b"<Envelope><Body/></Envelope>"));
}

#[tokio::test]
async fn an_answer_past_the_cap_is_refused_not_buffered_without_bound() {
    let server = Server::start(|_req| Reply::Oversized {
        head: b"HTTP/1.1 200 OK\r\nContent-Type: application/soap+xml\r\n\r\n".to_vec(),
        extra_mib: 2,
    })
    .await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let error = transport.post("", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_device_that_never_answers_is_given_up_on_within_the_total_timeout() {
    let server = Server::start(|_req| Reply::Hangs).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let started = std::time::Instant::now();
    let error = transport.post("", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Unreachable(_)), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(20), "the total timeout bounds the wait");
}

#[tokio::test]
async fn a_not_found_is_declined_a_server_error_is_busy() {
    let server =
        Server::start(
            |req| {
                if req.path == "/missing" { Reply::Raw(status(404, &[])) } else { Reply::Raw(status(503, &[])) }
            },
        )
        .await;
    let base = Url::parse(&server.url("/missing")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let error = transport.post("", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Declined(_)), "{error:?}");

    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let error = transport.post("", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Busy(_)), "{error:?}");
}

#[tokio::test]
async fn a_redirect_to_another_host_is_refused_not_followed() {
    let server =
        Server::start(|_req| Reply::Raw(status(302, &["Location: https://attacker.example/onvif/device_service"])))
            .await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let error = transport.post("", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_redirect_loop_is_bounded_to_one_upgrade() {
    // Same-host redirect that is not an http-to-https upgrade (both http):
    // refused at once rather than looped on.
    let server = Server::start(|_req| Reply::Raw(status(302, &["Location: /other_service"]))).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    let error = transport.post("", "x", envelope()).await.unwrap_err();
    assert!(matches!(error, SourceError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_fifth_concurrent_caller_is_told_busy_at_once() {
    let server = Server::start(|_req| Reply::Hangs).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = Arc::new(SoapTransport::new(base, tls(), false));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let transport = transport.clone();
        handles.push(tokio::spawn(async move { transport.post("", "x", envelope()).await }));
    }
    // Give the four admitted callers time to be on the wire (or queued on
    // the one connection) before the fifth is asked for.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let fifth = transport.post("", "x", envelope()).await;
    assert!(matches!(fifth, Err(SourceError::Busy(_))), "{fifth:?}");
    for handle in handles {
        handle.abort();
    }
}

#[tokio::test]
async fn consecutive_exchanges_reuse_one_connection() {
    let server = Server::start(|_req| Reply::Raw(ok(b"<Envelope/>"))).await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    for _ in 0..3 {
        transport.post("", "x", envelope()).await.unwrap();
    }
    assert_eq!(server.requests().len(), 3);
    assert_eq!(server.connections.load(std::sync::atomic::Ordering::SeqCst), 1, "one connection per device");
}

#[tokio::test]
async fn a_connection_the_device_closed_is_replaced_by_a_new_one() {
    // The device answers the first request, then closes; the second exchange
    // dials a new connection.
    let server = Server::start(|req| {
        if req.connection == 0 {
            Reply::CloseDelimited(http10_close_delimited(b"<Envelope/>"))
        } else {
            Reply::Raw(ok(b"<Envelope/>"))
        }
    })
    .await;
    let base = Url::parse(&server.url("/onvif/device_service")).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    transport.post("", "x", envelope()).await.unwrap();
    transport.post("", "x", envelope()).await.unwrap();
    assert_eq!(server.connections.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_ipv6_literal_device_is_reached_and_named_in_the_host_header() {
    let Some(server) = Server::start_on("[::1]:0", |_req| Reply::Raw(ok(b"<Envelope/>"))).await else {
        eprintln!("no IPv6 loopback on this host: the IPv6 literal is not exercised");
        return;
    };
    let base = Url::parse(&format!("http://[::1]:{}/onvif/device_service", server.port)).unwrap();
    let transport = SoapTransport::new(base, tls(), false);
    transport.post("", "x", envelope()).await.unwrap();
    let sent = &server.requests()[0];
    assert_eq!(sent.header("Host"), Some(format!("[::1]:{}", server.port).as_str()));
}
