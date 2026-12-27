use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;

fn tls() -> Tls {
    Tls::new(Vec::new())
}

async fn listener() -> (TcpListener, u16) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    (l, port)
}

#[test]
fn urls_parse_with_their_defaults() {
    let u = WsUrl::parse("ws://ha.local/api/websocket").unwrap();
    assert_eq!((u.tls, u.host.as_str(), u.port, u.target.as_str()), (false, "ha.local", 80, "/api/websocket"));
    let u = WsUrl::parse("WSS://ha.local:8123?x=1#frag").unwrap();
    assert_eq!((u.tls, u.port, u.target.as_str()), (true, 8123, "/?x=1"));
    let u = WsUrl::parse("wss://[::1]/a").unwrap();
    assert_eq!((u.host.as_str(), u.port, u.host_header().as_str()), ("::1", 443, "[::1]"));
}

#[test]
fn urls_refuse_what_is_not_theirs() {
    for bad in [
        "http://a/",
        "ws://",
        "ws://:80/",
        "ws://a:0/",
        "ws://a:99999/",
        "ws://u:p@a/",
        "ws://a b/",
        "ws://a/\u{7f}",
        "ws://::1/",
        "ws://[::1/",
        "",
    ] {
        assert!(matches!(WsUrl::parse(bad), Err(WsError::Url(_))), "{bad:?}");
    }
    let long = format!("ws://a/{}", "x".repeat(MAX_URL_BYTES));
    assert!(matches!(WsUrl::parse(&long), Err(WsError::Url(_))));
}

#[test]
fn an_error_never_shows_the_url_or_a_header() {
    let e = WsUrl::parse("ws://u:secret-pass@a/").unwrap_err().to_string();
    assert!(!e.contains("secret-pass"), "{e}");
}

#[tokio::test]
#[allow(clippy::result_large_err)]
async fn text_and_binary_round_trip_and_a_header_is_sent() {
    let (l, port) = listener().await;
    let server = tokio::spawn(async move {
        let (tcp, _) = l.accept().await.unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let cb_seen = seen.clone();
        let mut ws = tokio_tungstenite::accept_hdr_async(
            tcp,
            move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                  resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                if let Some(v) = req.headers().get("authorization") {
                    *cb_seen.lock().unwrap() = v.to_str().unwrap().to_owned();
                }
                Ok(resp)
            },
        )
        .await
        .unwrap();
        while let Some(Ok(m)) = ws.next().await {
            if m.is_text() || m.is_binary() {
                ws.send(m).await.unwrap();
            }
        }
        std::mem::take(&mut *seen.lock().unwrap())
    });
    let options = WsOptions { headers: vec![("Authorization".into(), "Bearer t".into())], ..WsOptions::default() };
    let mut ws = connect(&format!("ws://127.0.0.1:{port}/api/websocket"), &options, &tls()).await.unwrap();
    ws.send_text("hello".into()).await.unwrap();
    assert_eq!(ws.recv().await.unwrap(), Some(WsMessage::Text("hello".into())));
    ws.send_binary(vec![1, 2, 3]).await.unwrap();
    assert_eq!(ws.recv().await.unwrap(), Some(WsMessage::Binary(vec![1, 2, 3])));
    ws.close(Duration::from_secs(2)).await;
    assert_eq!(server.await.unwrap(), "Bearer t");
}

#[tokio::test]
async fn a_message_over_the_cap_ends_the_connection() {
    let (l, port) = listener().await;
    tokio::spawn(async move {
        let (tcp, _) = l.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.send(Message::text("x".repeat(5000))).await.unwrap();
        let _ = ws.next().await;
    });
    let options = WsOptions { max_message: 1024, ..WsOptions::default() };
    let mut ws = connect(&format!("ws://127.0.0.1:{port}/"), &options, &tls()).await.unwrap();
    assert_eq!(ws.recv().await.unwrap_err(), WsError::TooLarge(1024));
}

#[tokio::test]
async fn a_pong_and_a_close_are_handled() {
    let (l, port) = listener().await;
    tokio::spawn(async move {
        let (tcp, _) = l.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.send(Message::Pong(Vec::new().into())).await.unwrap();
        ws.send(Message::text("after")).await.unwrap();
        ws.close(None).await.unwrap();
    });
    let mut ws = connect(&format!("ws://127.0.0.1:{port}/"), &WsOptions::default(), &tls()).await.unwrap();
    assert_eq!(ws.recv().await.unwrap(), Some(WsMessage::Text("after".into())));
    assert_eq!(ws.recv().await.unwrap(), None);
    assert_eq!(ws.close_code(), None, "a close with no frame has no code");
}

#[tokio::test]
async fn the_close_code_of_a_going_away_is_kept() {
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    let (l, port) = listener().await;
    tokio::spawn(async move {
        let (tcp, _) = l.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.close(Some(CloseFrame { code: CloseCode::Away, reason: "stopping".into() })).await.unwrap();
    });
    let mut ws = connect(&format!("ws://127.0.0.1:{port}/"), &WsOptions::default(), &tls()).await.unwrap();
    assert_eq!(ws.close_code(), None, "nothing is closed yet");
    assert_eq!(ws.recv().await.unwrap(), None);
    assert_eq!(ws.close_code(), Some(1001));
}

async fn raw_server(answer: &'static [u8]) -> u16 {
    let (l, port) = listener().await;
    tokio::spawn(async move {
        let (mut tcp, _) = l.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = tcp.read(&mut buf).await;
        let _ = tcp.write_all(answer).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    });
    port
}

#[tokio::test]
async fn a_refusal_and_a_redirect_are_statuses_and_are_not_followed() {
    let port = raw_server(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n").await;
    let e = connect(&format!("ws://127.0.0.1:{port}/"), &WsOptions::default(), &tls()).await.unwrap_err();
    assert_eq!(e, WsError::Status(401));
    let port =
        raw_server(b"HTTP/1.1 302 Found\r\nlocation: ws://elsewhere.invalid/\r\ncontent-length: 0\r\n\r\n").await;
    let e = connect(&format!("ws://127.0.0.1:{port}/"), &WsOptions::default(), &tls()).await.unwrap_err();
    assert_eq!(e, WsError::Status(302));
}

#[tokio::test]
async fn an_endless_upgrade_answer_is_cut() {
    let (l, port) = listener().await;
    tokio::spawn(async move {
        let (mut tcp, _) = l.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = tcp.read(&mut buf).await;
        let _ = tcp.write_all(b"HTTP/1.1 101 Switching Protocols\r\n").await;
        let chunk = vec![b'a'; 4096];
        for _ in 0..64 {
            if tcp.write_all(&chunk).await.is_err() {
                break;
            }
        }
    });
    let e = connect(&format!("ws://127.0.0.1:{port}/"), &WsOptions::default(), &tls()).await.unwrap_err();
    assert!(matches!(e, WsError::Handshake(_)), "{e:?}");
}

#[tokio::test]
async fn a_silent_server_times_out_and_a_closed_port_is_a_connect_error() {
    let (l, port) = listener().await;
    let _keep = l;
    let options = WsOptions { connect_timeout: Duration::from_millis(300), ..WsOptions::default() };
    let e = connect(&format!("ws://127.0.0.1:{port}/"), &options, &tls()).await.unwrap_err();
    assert!(matches!(e, WsError::Timeout(_)), "{e:?}");
    let (l, port) = listener().await;
    drop(l);
    let e = connect(&format!("ws://127.0.0.1:{port}/"), &WsOptions::default(), &tls()).await.unwrap_err();
    assert!(matches!(e, WsError::Connect(_)), "{e:?}");
}

#[tokio::test]
async fn too_many_headers_are_refused_before_any_connection() {
    let options = WsOptions {
        headers: (0..=MAX_EXTRA_HEADERS).map(|i| (format!("x-{i}"), "v".to_owned())).collect(),
        ..WsOptions::default()
    };
    let e = connect("ws://127.0.0.1:1/", &options, &tls()).await.unwrap_err();
    assert!(matches!(e, WsError::Url(_)), "{e:?}");
}

#[tokio::test]
async fn wss_checks_the_certificate_and_an_unverified_one_is_a_choice() {
    let identity = crate::testing::identity(&["localhost"]);
    let server = crate::ServerTls::from_pem(identity.cert_pem.as_bytes(), identity.key_pem.as_bytes(), &[]).unwrap();
    let (l, port) = listener().await;
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = l.accept().await else { return };
            let acceptor = server.acceptor();
            tokio::spawn(async move {
                let Ok(secured) = acceptor.accept(tcp).await else { return };
                let Ok(mut ws) = tokio_tungstenite::accept_async(secured).await else { return };
                while let Some(Ok(m)) = ws.next().await {
                    if m.is_text() {
                        let _ = ws.send(m).await;
                    }
                }
            });
        }
    });
    let url = format!("wss://localhost:{port}/api/websocket");
    // Trusted through the extra roots: works, and echoes.
    let trusted = Tls::new(vec![identity.cert_der.clone()]);
    let mut ws = connect(&url, &WsOptions::default(), &trusted).await.unwrap();
    ws.send_text("over tls".into()).await.unwrap();
    assert_eq!(ws.recv().await.unwrap(), Some(WsMessage::Text("over tls".into())));
    // Not trusted: refused, with a sentence about the certificate.
    let e = connect(&url, &WsOptions::default(), &Tls::new(Vec::new())).await.unwrap_err();
    assert!(matches!(e, WsError::Tls(_)), "{e:?}");
    // Not verified: the caller's choice (`#insecure`), and it works.
    let options = WsOptions { verify: false, ..WsOptions::default() };
    assert!(connect(&url, &options, &Tls::new(Vec::new())).await.is_ok());
}

#[tokio::test]
async fn a_pinned_certificate_opens_the_socket_whoever_signed_it_and_another_is_refused() {
    let identity = crate::testing::identity(&["localhost"]);
    let server = crate::ServerTls::from_pem(identity.cert_pem.as_bytes(), identity.key_pem.as_bytes(), &[]).unwrap();
    let (l, port) = listener().await;
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = l.accept().await else { return };
            let acceptor = server.acceptor();
            tokio::spawn(async move {
                let Ok(secured) = acceptor.accept(tcp).await else { return };
                let Ok(mut ws) = tokio_tungstenite::accept_async(secured).await else { return };
                while let Some(Ok(m)) = ws.next().await {
                    if m.is_text() {
                        let _ = ws.send(m).await;
                    }
                }
            });
        }
    });
    let url = format!("wss://localhost:{port}/api/ws");
    let pin = crate::pin::digest(&identity.cert_der).unwrap();
    // No root trusts it, and the pin is enough.
    let mut ws = connect_pinned(&url, &WsOptions::default(), pin, &Tls::new(Vec::new())).await.unwrap();
    ws.send_text("pinned".into()).await.unwrap();
    assert_eq!(ws.recv().await.unwrap(), Some(WsMessage::Text("pinned".into())));
    // Another digest: refused, naming the one the server presented.
    let e = connect_pinned(&url, &WsOptions::default(), [7; 32], &Tls::new(Vec::new())).await.unwrap_err();
    let WsError::Tls(why) = e else { panic!("{e:?}") };
    assert!(why.contains("#fingerprint"), "{why}");
}
