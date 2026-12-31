//! Hostile receivers against the real engine over real sockets (F23 HKD3): each
//! one costs its own queue and nothing else. `bench/hooks/hostile_sink.py` is
//! the same set of behaviours for the long runs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use oxrtc_hooks::config::{Endpoint, RawEndpoint};
use oxrtc_hooks::engine::Engine;
use oxrtc_hooks::kind::EventKind;
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::stats::Snapshot;
use oxrtc_hooks::transport::CallerTransport;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Ok,
    Hang,
    NeverAccept,
    Trickle,
    Late,
    HugeHead,
    ManyHeaders,
    HugeBody,
    Reset,
    Loop,
    Junk,
    TlsJunk,
    /// Five errors then one success, for ever.
    Flap,
}

const HOSTILE: [Mode; 11] = [
    Mode::Hang,
    Mode::NeverAccept,
    Mode::Trickle,
    Mode::Late,
    Mode::HugeHead,
    Mode::ManyHeaders,
    Mode::HugeBody,
    Mode::Reset,
    Mode::Loop,
    Mode::Junk,
    Mode::TlsJunk,
];

struct Sink {
    port: u16,
    requests: Arc<AtomicUsize>,
    /// Never accepted: the listener is only held.
    _held: Option<TcpListener>,
}

/// Reads until the head's blank line; `false` when the peer left first.
async fn read_head(socket: &mut TcpStream) -> bool {
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
        match socket.read(&mut chunk).await {
            Ok(n) if n > 0 => seen.extend_from_slice(&chunk[..n]),
            _ => return false,
        }
    }
    true
}

async fn behave(mode: Mode, mut socket: TcpStream, requests: Arc<AtomicUsize>, port: u16) {
    if matches!(mode, Mode::Junk | Mode::TlsJunk) {
        requests.fetch_add(1, Ordering::SeqCst);
        let _ = socket.write_all(&[0x15, 0x03, 0x09, 0xff, 0xff, 0x00, 0x7f, 0x0d, 0x0a, 0x0d, 0x0a]).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        return;
    }
    if mode == Mode::Reset {
        // Closing with the request unread makes the kernel send a reset.
        let mut one = [0u8; 1];
        let _ = socket.peek(&mut one).await;
        requests.fetch_add(1, Ordering::SeqCst);
        return;
    }
    while read_head(&mut socket).await {
        let n = requests.fetch_add(1, Ordering::SeqCst) + 1;
        let done = match mode {
            Mode::Hang => std::future::pending().await,
            Mode::Ok => socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await,
            Mode::Flap => {
                let status = if n.is_multiple_of(6) { "200 OK" } else { "503 No" };
                socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes()).await
            }
            Mode::Trickle => {
                for byte in b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n" {
                    if socket.write_all(&[*byte]).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                return;
            }
            Mode::Late => {
                tokio::time::sleep(Duration::from_millis(900)).await;
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await
            }
            Mode::HugeHead => {
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nX-Endless: ").await;
                let block = [b'a'; 8192];
                while socket.write_all(&block).await.is_ok() {}
                return;
            }
            Mode::ManyHeaders => {
                let mut head = String::from("HTTP/1.1 200 OK\r\n");
                for i in 0..5000 {
                    head.push_str(&format!("X-{i}: y\r\n"));
                }
                head.push_str("Content-Length: 0\r\n\r\n");
                socket.write_all(head.as_bytes()).await
            }
            Mode::HugeBody => {
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10737418240\r\n\r\n").await;
                let block = [b'x'; 8192];
                while socket.write_all(&block).await.is_ok() {}
                return;
            }
            Mode::Loop => {
                let answer = format!(
                    "HTTP/1.1 301 Moved\r\nLocation: http://127.0.0.1:{port}/again\r\nContent-Length: 0\r\n\r\n"
                );
                socket.write_all(answer.as_bytes()).await
            }
            Mode::Junk | Mode::TlsJunk | Mode::Reset | Mode::NeverAccept => return,
        };
        if done.is_err() {
            return;
        }
    }
}

async fn sink(mode: Mode) -> Sink {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(AtomicUsize::new(0));
    if mode == Mode::NeverAccept {
        return Sink { port, requests, _held: Some(listener) };
    }
    let count = requests.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(behave(mode, socket, count.clone(), port));
        }
    });
    Sink { port, requests, _held: None }
}

/// An endpoint of `mode` with short deadlines, a small queue and no rate in the way.
fn endpoint(name: &str, mode: Mode, sink: &Sink, tweak: impl FnOnce(&mut RawEndpoint)) -> Endpoint {
    let scheme = if mode == Mode::TlsJunk { "https" } else { "http" };
    let mut raw = RawEndpoint {
        url: Some(format!("{scheme}://127.0.0.1:{}/hook/TOKEN-IN-THE-PATH?token=QUERY-SECRET", sink.port)),
        timeout_ms: Some(500),
        connect_timeout_ms: Some(500),
        retries: Some(1),
        retry_max_ms: Some(200),
        queue: Some(16),
        rate_per_second: Some(10_000),
        ..RawEndpoint::default()
    };
    tweak(&mut raw);
    Endpoint::build(name, raw).unwrap()
}

fn engine(endpoints: Vec<Endpoint>, max_in_flight: Option<u32>) -> Engine {
    let mut config = HooksConfig { endpoints, ..HooksConfig::default() };
    if let Some(max) = max_in_flight {
        config.max_in_flight = max;
    }
    let env = config.resolve_env(&|_| None).unwrap();
    let transport = Arc::new(CallerTransport::build(&config.endpoints, "oxrtc-test").unwrap());
    Engine::start(&config, env, transport, "9.9.9").unwrap()
}

fn snapshot(engine: &Engine, name: &str) -> Snapshot {
    engine.status().into_iter().find(|e| e.name == name).unwrap().snapshot
}

async fn until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn emit(engine: &Engine, stream: &str) {
    engine.emit_kind(EventKind::ReaderStarted, Some(stream), json!({"reader_type": "rtspSession"}));
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// One log for the whole test binary: a subscriber set for one thread
    /// loses events whose call site another test's thread met first. A test
    /// reads its own lines by its endpoints' names.
    fn capture() -> Self {
        static LOG: OnceLock<Log> = OnceLock::new();
        LOG.get_or_init(|| {
            let log = Self::default();
            let writer = log.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish();
            tracing::subscriber::set_global_default(subscriber).unwrap();
            log
        })
        .clone()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// The warnings that name `endpoint`.
    fn warnings(&self, endpoint: &str) -> usize {
        let field = format!("endpoint={endpoint} ");
        let end = format!("endpoint={endpoint}");
        self.text().lines().filter(|l| l.contains("WARN") && (l.contains(&field) || l.ends_with(&end))).count()
    }
}

#[tokio::test]
async fn every_hostile_receiver_costs_its_own_queue_and_nothing_else() {
    let log = Log::capture();
    let healthy = sink(Mode::Ok).await;
    let mut sinks = Vec::new();
    let mut endpoints = vec![endpoint("healthy", Mode::Ok, &healthy, |r| r.queue = Some(1024))];
    for mode in HOSTILE {
        let hostile = sink(mode).await;
        endpoints.push(endpoint(&format!("{mode:?}"), mode, &hostile, |_| {}));
        sinks.push(hostile);
    }
    let engine = engine(endpoints, None);
    let mut slowest = Duration::ZERO;
    for i in 0..300 {
        let started = Instant::now();
        emit(&engine, &format!("cam{}", i % 8));
        slowest = slowest.max(started.elapsed());
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    until("the healthy receiver has all 300", Duration::from_secs(10), || {
        snapshot(&engine, "healthy").outcomes[0] == 300
    })
    .await;
    // The emitter never waits for a receiver.
    assert!(slowest < Duration::from_millis(100), "emit took {slowest:?}");
    for (mode, hostile) in HOSTILE.iter().zip(&sinks) {
        let name = format!("{mode:?}");
        until(&format!("{name} has an outcome"), Duration::from_secs(20), || {
            let s = snapshot(&engine, &name);
            s.outcomes.iter().sum::<u64>() > 0
        })
        .await;
        let s = snapshot(&engine, &name);
        assert!(s.queue_depth <= 16 && s.in_flight <= 4, "{name}: {s:?}");
        match mode {
            // A 200 with an endless body is a delivery: the body is cut at once,
            // so this receiver is slow at nothing.
            Mode::HugeBody => assert!(s.outcomes[0] > 0, "{name}: {s:?}"),
            // A redirect is a fast, final answer: each event is given up after
            // its one request, so the queue drains.
            Mode::Loop => assert!(s.outcomes[0] == 0 && s.outcomes[2] > 250, "{name}: {s:?}"),
            _ => assert!(s.outcomes[0] == 0 && s.drops[0] > 0, "{name}: a full queue is counted: {s:?}"),
        }
        if *mode != Mode::NeverAccept {
            assert!(hostile.requests.load(Ordering::SeqCst) > 0, "{name} was never called");
        }
        assert!(log.warnings(&name) <= 2, "{name}: {}", log.text());
    }
    // A redirect loop is never followed: at most one request per attempt.
    let loops = snapshot(&engine, "Loop");
    let asked = sinks[HOSTILE.iter().position(|m| *m == Mode::Loop).unwrap()].requests.load(Ordering::SeqCst);
    assert!(u64::try_from(asked).unwrap() <= loops.outcomes[1] + loops.outcomes[2] + 4, "{asked}: {loops:?}");
    let started = Instant::now();
    let dropped = engine.shutdown(Duration::from_millis(500)).await;
    // 500 ms of flush and at most a second for the tasks; the margin is a
    // loaded test machine (500 to 504 ms over six runs on this one).
    assert!(started.elapsed() < Duration::from_secs(10), "shutdown took {:?}", started.elapsed());
    assert!(dropped > 0);
    let log = log.text();
    assert!(!log.contains("TOKEN-IN-THE-PATH") && !log.contains("QUERY-SECRET"), "{log}");
    let ring = format!("{:?}{:?}", engine.deliveries(None, 200), engine.status());
    assert!(!ring.contains("TOKEN-IN-THE-PATH") && !ring.contains("QUERY-SECRET"), "{ring}");
}

#[tokio::test]
async fn hanging_receivers_cannot_take_every_request_slot_from_a_healthy_one() {
    Log::capture();
    let healthy = sink(Mode::Ok).await;
    let hung = [sink(Mode::Hang).await, sink(Mode::Hang).await, sink(Mode::Hang).await];
    let mut endpoints: Vec<Endpoint> = hung
        .iter()
        .enumerate()
        .map(|(i, s)| {
            endpoint(&format!("a-hung{i}"), Mode::Hang, s, |r| {
                r.timeout_ms = Some(20_000);
                r.ordered = Some(false);
            })
        })
        .collect();
    endpoints.push(endpoint("healthy", Mode::Ok, &healthy, |_| {}));
    let engine = engine(endpoints, Some(4));
    for i in 0..8 {
        emit(&engine, &format!("cam{i}"));
    }
    until("the healthy receiver has all 8", Duration::from_secs(5), || snapshot(&engine, "healthy").outcomes[0] == 8)
        .await;
    let started = Instant::now();
    engine.shutdown(Duration::ZERO).await;
    // Nothing waits for the hung requests and their 20 s.
    assert!(started.elapsed() < Duration::from_secs(10), "shutdown took {:?}", started.elapsed());
}

#[tokio::test]
async fn a_flapping_receiver_is_warned_about_once_a_minute() {
    let log = Log::capture();
    let flap = sink(Mode::Flap).await;
    let engine = engine(
        vec![endpoint("flap", Mode::Flap, &flap, |r| {
            r.retries = Some(10);
            r.retry_max_ms = Some(100);
            r.concurrency = Some(1);
            r.ordered = Some(false);
            r.queue = Some(256);
        })],
        None,
    );
    for i in 0..100 {
        emit(&engine, &format!("cam{i}"));
    }
    until("three recoveries", Duration::from_secs(40), || snapshot(&engine, "flap").suspect_transitions >= 3).await;
    let text = log.text();
    assert!(log.warnings("flap") <= 1, "{text}");
    let recovered = |l: &&str| l.contains("endpoint answers again") && l.ends_with("endpoint=flap");
    assert_eq!(text.lines().filter(recovered).count(), 1, "{text}");
    engine.shutdown(Duration::ZERO).await;
}
