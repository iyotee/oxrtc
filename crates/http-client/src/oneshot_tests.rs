#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

/// What a test sink does with a request.
#[derive(Clone)]
enum Act {
    /// Writes these bytes and keeps the connection.
    Say(Vec<u8>),
    /// Writes these bytes and closes.
    SayAndClose(Vec<u8>),
    /// Says nothing for ever.
    Hang,
    /// Closes with no answer.
    Drop,
    /// Writes the head of a 10 MiB answer, then the body for as long as it is read.
    Flood,
}

struct Sink {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn ok(body: &str) -> Vec<u8> {
    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

async fn read_request(socket: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..at]).to_string();
            let want = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while buf.len() < at + 4 + want {
                let n = socket.read(&mut chunk).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            return Some(format!("{head}\r\n\r\n{}", String::from_utf8_lossy(&buf[at + 4..at + 4 + want])));
        }
    }
}

async fn sink(act: impl Fn(usize) -> Act + Send + Sync + 'static) -> Sink {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, act) = (seen.clone(), Arc::new(act));
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let (log, act) = (log.clone(), act.clone());
            tokio::spawn(async move {
                while let Some(request) = read_request(&mut socket).await {
                    let n = {
                        let mut log = log.lock().unwrap();
                        log.push(request);
                        log.len()
                    };
                    match act(n) {
                        Act::Say(bytes) => socket.write_all(&bytes).await.unwrap(),
                        Act::SayAndClose(bytes) => {
                            let _ = socket.write_all(&bytes).await;
                            return;
                        }
                        Act::Hang => std::future::pending::<()>().await,
                        Act::Drop => return,
                        Act::Flood => {
                            let head = b"HTTP/1.1 200 OK\r\nContent-Length: 10485760\r\n\r\n";
                            if socket.write_all(head).await.is_err() {
                                return;
                            }
                            let block = vec![b'x'; 8192];
                            for _ in 0..1280 {
                                if socket.write_all(&block).await.is_err() {
                                    return;
                                }
                            }
                            return;
                        }
                    }
                }
            });
        }
    });
    Sink { port, seen }
}

fn call(port: u16, path: &str) -> Call {
    Call {
        method: "POST".into(),
        url: Url::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap(),
        headers: vec![("Content-Type".into(), "application/json".into()), ("X-Token".into(), "t0k3n".into())],
        body: Bytes::from_static(b"{\"a\":1}"),
        deadline: Duration::from_secs(5),
    }
}

#[tokio::test]
async fn a_post_carries_its_body_headers_and_path_and_the_answer_is_read() {
    let sink = sink(|_| Act::Say(ok("thanks"))).await;
    let caller = HttpCaller::new(CallerConfig::default());
    let reply = caller.call(&call(sink.port, "/hook/abc?x=1")).await.unwrap();
    assert_eq!((reply.status, reply.excerpt.as_slice(), reply.cut), (200, &b"thanks"[..], false));
    let seen = sink.seen.lock().unwrap()[0].to_ascii_lowercase();
    assert!(seen.starts_with("post /hook/abc?x=1 http/1.1"), "{seen}");
    assert!(seen.contains("content-type: application/json") && seen.contains("x-token: t0k3n"), "{seen}");
    assert!(seen.contains("user-agent: oxrtc/") && seen.ends_with("{\"a\":1}"), "{seen}");
}

#[tokio::test]
async fn a_connection_is_kept_and_reused() {
    let sink = sink(|_| Act::Say(ok("."))).await;
    let caller = HttpCaller::new(CallerConfig::default());
    for _ in 0..3 {
        assert_eq!(caller.call(&call(sink.port, "/")).await.unwrap().status, 200);
    }
    let stats = caller.stats();
    assert_eq!((stats.connects.load(Ordering::Relaxed), stats.reuses.load(Ordering::Relaxed)), (1, 2));
    assert_eq!(caller.idle_connections(), 1);
}

#[tokio::test]
async fn a_server_that_closed_a_kept_connection_is_replaced_once() {
    let sink = sink(|n| if n == 1 { Act::SayAndClose(ok(".")) } else { Act::Say(ok(".")) }).await;
    let caller = HttpCaller::new(CallerConfig::default());
    assert_eq!(caller.call(&call(sink.port, "/")).await.unwrap().status, 200);
    assert_eq!(caller.call(&call(sink.port, "/")).await.unwrap().status, 200);
}

#[tokio::test]
async fn statuses_are_answers_and_a_redirect_is_not_followed() {
    let sink = sink(|n| match n {
        1 => Act::Say(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/x\r\nContent-Length: 0\r\n\r\n".to_vec()),
        2 => Act::Say(b"HTTP/1.1 429 Too Many\r\nRetry-After: 7\r\nContent-Length: 0\r\n\r\n".to_vec()),
        _ => Act::Say(b"HTTP/1.1 503 No\r\nContent-Length: 4\r\n\r\nbusy".to_vec()),
    })
    .await;
    let caller = HttpCaller::new(CallerConfig::default());
    assert_eq!(caller.call(&call(sink.port, "/")).await.unwrap().status, 302);
    let second = caller.call(&call(sink.port, "/")).await.unwrap();
    assert_eq!((second.status, second.retry_after.as_deref()), (429, Some("7")));
    assert_eq!(caller.call(&call(sink.port, "/")).await.unwrap().excerpt, b"busy");
    assert_eq!(sink.seen.lock().unwrap().len(), 3, "a redirect was followed");
}

#[tokio::test]
async fn a_hang_is_cut_at_the_deadline() {
    let sink = sink(|_| Act::Hang).await;
    let caller = HttpCaller::new(CallerConfig::default());
    let mut request = call(sink.port, "/");
    request.deadline = Duration::from_millis(300);
    let started = Instant::now();
    assert_eq!(caller.call(&request).await.unwrap_err(), CallError::Timeout);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn an_answer_trickled_for_ever_is_cut_at_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        read_request(&mut socket).await;
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n").await.unwrap();
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if socket.write_all(b"x").await.is_err() {
                return;
            }
        }
    });
    let caller = HttpCaller::new(CallerConfig::default());
    let mut request = call(port, "/");
    request.deadline = Duration::from_millis(400);
    assert_eq!(caller.call(&request).await.unwrap_err(), CallError::Timeout);
}

#[tokio::test]
async fn a_reset_is_a_reset_and_a_closed_port_is_a_connect_error() {
    let sink = sink(|_| Act::Drop).await;
    let caller = HttpCaller::new(CallerConfig::default());
    assert_eq!(caller.call(&call(sink.port, "/")).await.unwrap_err(), CallError::Reset);
    let free = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    assert_eq!(caller.call(&call(free, "/")).await.unwrap_err(), CallError::Connect);
}

#[tokio::test]
async fn a_ten_mebibyte_answer_is_cut_and_its_connection_not_kept() {
    let sink = sink(|_| Act::Flood).await;
    let caller = HttpCaller::new(CallerConfig::default());
    let reply = caller.call(&call(sink.port, "/")).await.unwrap();
    assert_eq!((reply.status, reply.cut, reply.read), (200, true, MAX_ANSWER_BYTES));
    assert_eq!(reply.excerpt.len(), EXCERPT_BYTES);
    assert_eq!(caller.idle_connections(), 0);
}

#[tokio::test]
async fn a_request_that_is_not_one_is_refused_before_it_is_sent() {
    let caller = HttpCaller::new(CallerConfig::default());
    let base = call(1, "/");
    for (case, bad) in [
        ("scheme", Call { url: Url::parse("ftp://127.0.0.1/").unwrap(), ..base.clone() }),
        ("userinfo", Call { url: Url::parse("http://u:p@127.0.0.1:1/").unwrap(), ..base.clone() }),
        ("method", Call { method: "DELETE".into(), ..base.clone() }),
        ("crlf", Call { headers: vec![("X-A".into(), "a\r\nB: c".into())], ..base.clone() }),
        ("host", Call { headers: vec![("Host".into(), "evil".into())], ..base.clone() }),
        ("length", Call { headers: vec![("Content-Length".into(), "0".into())], ..base.clone() }),
    ] {
        assert!(matches!(caller.call(&bad).await, Err(CallError::Invalid(_))), "{case}");
    }
}

#[tokio::test]
async fn an_error_never_quotes_the_url_or_a_header() {
    let caller = HttpCaller::new(CallerConfig::default());
    let mut request = call(1, "/services/SECRET-TOKEN-123");
    request.url = Url::parse("http://secret-host.invalid:1/services/SECRET-TOKEN-123").unwrap();
    let text = format!("{} {:?}", caller.call(&request).await.unwrap_err(), caller);
    assert!(!text.contains("SECRET") && !text.contains("secret-host") && !text.contains("t0k3n"), "{text}");
}

#[tokio::test]
async fn fetch_returns_the_whole_body_and_the_etag_and_location() {
    let reply = b"HTTP/1.1 302 Found\r\nETag: \"a\"\r\nLocation: /next\r\nContent-Length: 4000\r\n\r\n";
    let mut bytes = reply.to_vec();
    bytes.extend_from_slice(&[b'x'; 4000]);
    let sink = sink(move |_| Act::Say(bytes.clone())).await;
    let caller = HttpCaller::new(CallerConfig::default());
    let got = caller.fetch(&call(sink.port, "/a"), 4000).await.unwrap();
    assert_eq!(got.status, 302);
    assert_eq!(got.etag.as_deref(), Some("\"a\""));
    assert_eq!(got.location.as_deref(), Some("/next"));
    assert_eq!(got.body.len(), 4000, "past the excerpt, and exactly the limit is not too long");
    assert!(!got.too_long);
}

#[tokio::test]
async fn fetch_says_when_a_body_is_longer_than_the_limit_and_keeps_no_more() {
    let sink = sink(|_| Act::Say(ok(&"y".repeat(101)))).await;
    let caller = HttpCaller::new(CallerConfig::default());
    let got = caller.fetch(&call(sink.port, "/a"), 100).await.unwrap();
    assert!(got.too_long);
    assert_eq!(got.body.len(), 100);
    assert_eq!(caller.idle_connections(), 0, "a cut answer's connection is not kept");
}
