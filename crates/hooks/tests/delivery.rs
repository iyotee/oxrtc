//! The delivery engine over real sockets: `CallerTransport` (the HTTP caller of
//! `oxrtc-http-client`) against sinks that answer, fail, hang, redirect and
//! flood. A fake transport proves the engine's logic in `src/engine_tests.rs`;
//! this proves the path a server takes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxrtc_hooks::config::{Endpoint, RawEndpoint};
use oxrtc_hooks::engine::Engine;
use oxrtc_hooks::kind::EventKind;
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::transport::CallerTransport;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone)]
enum Act {
    Say(Vec<u8>),
    Hang,
    Flood,
}

/// A request the sink saw: its head and its body.
type Seen = (String, Vec<u8>);

struct Sink {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Sink {
    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn head_value(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|l| {
        let (key, value) = l.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_owned())
    })
}

async fn read_request(socket: &mut TcpStream) -> Option<(String, Vec<u8>)> {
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
            let want = head_value(&head, "content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            while buf.len() < at + 4 + want {
                let n = socket.read(&mut chunk).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            return Some((head, buf[at + 4..at + 4 + want].to_vec()));
        }
    }
}

async fn serve(act: impl Fn(usize) -> Act + Send + Sync + 'static) -> Sink {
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
                        Act::Hang => std::future::pending::<()>().await,
                        Act::Flood => {
                            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10485760\r\n\r\n").await;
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

fn ok() -> Act {
    Act::Say(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec())
}

fn status(line: &str) -> Act {
    Act::Say(format!("HTTP/1.1 {line}\r\nContent-Length: 0\r\n\r\n").into_bytes())
}

fn start(port: u16, tweak: impl FnOnce(&mut RawEndpoint)) -> Engine {
    let mut raw =
        RawEndpoint { url: Some(format!("http://127.0.0.1:{port}/hook/TOKEN-IN-THE-PATH")), ..RawEndpoint::default() };
    tweak(&mut raw);
    let config = HooksConfig { endpoints: vec![Endpoint::build("sink", raw).unwrap()], ..HooksConfig::default() };
    let env = config
        .resolve_env(&|name| (name == "SECRET").then(|| "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw".to_owned()))
        .unwrap();
    let transport = Arc::new(CallerTransport::build(&config.endpoints, "oxrtc-test").unwrap());
    Engine::start(&config, env, transport, "9.9.9").unwrap()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while Instant::now() < limit {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

fn emit(engine: &Engine, stream: &str) -> String {
    let event = engine.make(EventKind::ReaderStarted, Some(stream), json!({"reader_type": "rtspSession"}));
    let id = event.id.clone();
    engine.emit(event);
    id
}

fn delivered(engine: &Engine) -> u64 {
    engine.status()[0].snapshot.outcomes[0]
}

fn failed(engine: &Engine) -> u64 {
    engine.status()[0].snapshot.outcomes[2]
}

#[tokio::test]
async fn a_signed_event_arrives_with_its_body_headers_and_signature() {
    let sink = serve(|_| ok()).await;
    let engine = start(sink.port, |r| r.secret_env = Some("SECRET".into()));
    let id = emit(&engine, "cam1");
    until("delivered", || delivered(&engine) == 1).await;
    let (head, body) = sink.requests().remove(0);
    assert!(head.starts_with("POST /hook/TOKEN-IN-THE-PATH HTTP/1.1"), "{head}");
    let envelope: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((envelope["id"].as_str(), envelope["type"].as_str()), (Some(id.as_str()), Some("reader.started")));
    assert_eq!(head_value(&head, "webhook-id").as_deref(), Some(id.as_str()));
    let timestamp: u64 = head_value(&head, "webhook-timestamp").unwrap().parse().unwrap();
    let secret = oxrtc_hooks::secret::Secret::parse("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").unwrap();
    let expected = oxrtc_hooks::sign::sign(&secret, &id, timestamp, &body);
    assert_eq!(head_value(&head, "webhook-signature").as_deref(), Some(expected.as_str()));
    assert!(head_value(&head, "user-agent").unwrap().starts_with("oxrtc-test"));
}

#[tokio::test]
async fn a_500_then_a_200_is_the_same_event_on_its_second_attempt_over_one_kept_connection() {
    let sink = serve(|n| if n == 1 { status("500 Internal Server Error") } else { ok() }).await;
    let engine = start(sink.port, |_| {});
    let id = emit(&engine, "cam1");
    until("delivered", || delivered(&engine) == 1).await;
    let seen = sink.requests();
    let ids: Vec<String> = seen
        .iter()
        .map(|(_, b)| serde_json::from_slice::<Value>(b).unwrap()["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, [id.clone(), id]);
    assert_eq!(head_value(&seen[1].0, "x-oxrtc-attempt").as_deref(), Some("2"));
}

#[tokio::test]
async fn a_429_with_retry_after_is_waited_for_and_a_400_is_final() {
    let sink = serve(|n| {
        if n == 1 {
            Act::Say(b"HTTP/1.1 429 Slow\r\nRetry-After: 1\r\nContent-Length: 0\r\n\r\n".to_vec())
        } else {
            ok()
        }
    })
    .await;
    let engine = start(sink.port, |_| {});
    let started = Instant::now();
    emit(&engine, "cam1");
    until("delivered", || delivered(&engine) == 1).await;
    assert!(started.elapsed() >= Duration::from_millis(990), "{:?}", started.elapsed());

    let refusing = serve(|_| status("400 Bad Request")).await;
    let engine = start(refusing.port, |_| {});
    emit(&engine, "cam1");
    until("failed", || failed(&engine) == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(refusing.requests().len(), 1);
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let target = serve(|_| ok()).await;
    let location = format!("http://127.0.0.1:{}/elsewhere", target.port);
    let redirecting = serve(move |_| {
        Act::Say(format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n").into_bytes())
    })
    .await;
    let engine = start(redirecting.port, |_| {});
    emit(&engine, "cam1");
    until("failed", || failed(&engine) == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((redirecting.requests().len(), target.requests().len()), (1, 0));
    assert_eq!(engine.status()[0].snapshot.last_error_class.as_deref(), Some("status_302"));
}

#[tokio::test]
async fn a_hang_is_cut_at_the_endpoints_timeout_and_a_flood_is_cut_at_64_kib() {
    let hanging = serve(|_| Act::Hang).await;
    let engine1 =
        start(hanging.port, |r| (r.timeout_ms, r.connect_timeout_ms, r.retries) = (Some(300), Some(200), Some(0)));
    let started = Instant::now();
    emit(&engine1, "cam1");
    until("failed", || failed(&engine1) == 1).await;
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert_eq!(engine1.status()[0].snapshot.last_error_class.as_deref(), Some("timeout"));

    let flooding = serve(|_| Act::Flood).await;
    let engine2 = start(flooding.port, |_| {});
    emit(&engine2, "cam1");
    until("delivered", || delivered(&engine2) == 1).await;
    let record = engine2.deliveries(None, 1).unwrap().remove(0).1;
    assert!(record.excerpt.unwrap().len() <= 1024);
}

#[tokio::test]
async fn a_refused_connection_is_retried_and_a_dead_port_ends_as_failed_after_its_attempts() {
    let free = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let engine = start(free, |r| (r.retries, r.retry_max_ms) = (Some(2), Some(100)));
    emit(&engine, "cam1");
    until("failed", || failed(&engine) == 1).await;
    let snap = &engine.status()[0].snapshot;
    assert_eq!((snap.outcomes[1], snap.last_error_class.as_deref()), (2, Some("connect")));
}

#[tokio::test]
async fn the_log_and_the_stats_never_hold_the_url_token_a_header_or_the_secret() {
    use std::io::Write;
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Capture {
            self.clone()
        }
    }
    // Global, not per thread: a call site another test's thread met first
    // stays silent for a thread's own subscriber.
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt().with_writer(capture.clone()).with_ansi(false).finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let echo = "you called /hook/TOKEN-IN-THE-PATH with HEADER-VALUE-KEY. sorry";
    let answer = format!("HTTP/1.1 500 Oops\r\nContent-Length: {}\r\n\r\n{echo}", echo.len());
    let sink = serve(move |_| Act::Say(answer.clone().into_bytes())).await;
    let engine = start(sink.port, |r| {
        r.secret_env = Some("SECRET".into());
        r.headers = vec![("X-Api-Key".into(), "HEADER-VALUE-KEY".into())];
        r.retries = Some(1);
        r.retry_max_ms = Some(100);
    });
    emit(&engine, "cam1");
    until("failed", || failed(&engine) == 1).await;
    let shown = format!("{:?} {:?}", engine.status(), engine.deliveries(None, 10));
    let logged = String::from_utf8_lossy(&capture.0.lock().unwrap()).to_string();
    for secret in ["TOKEN-IN-THE-PATH", "HEADER-VALUE-KEY", "MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"] {
        assert!(!shown.contains(secret) && !logged.contains(secret), "{secret} leaked\n{shown}\n{logged}");
    }
    assert!(logged.contains("sink"), "something was logged: {logged}");
}
