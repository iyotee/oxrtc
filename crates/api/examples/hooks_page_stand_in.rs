//! A server for looking at the hooks page in a browser before the engine is
//! wired into the binary (F23 HKB2): the real API router and the real web
//! interface on a real listener, over a stand-in engine that makes a REAL
//! HTTP request to each endpoint it is given when `POST /api/hooks/test` asks
//! (a refused connection is a `connect` failure, an answer is its status).
//! `scripts/hooks_page_proof.mjs` drives it from headless Edge.
//!
//! `cargo run -p oxrtc-api --example hooks_page_stand_in -- <token> <name>=<http url>...`
//! prints `listening 127.0.0.1:<port>` and serves until its input closes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic, clippy::print_stdout)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use oxrtc_api::{
    ApiState, Auth, CatalogEntry, DeliveryView, EndpointState, EndpointStatus, FlushOutcome, HooksBackend, HooksError,
    HooksStatus, HooksTotals, TestOutcome, TestRequest,
};
use oxrtc_core::{CancellationToken, Drivers, Hub, Limits};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// What the page shows of an endpoint's last attempts.
#[derive(Default, Clone)]
struct Last {
    success: Option<u64>,
    failure: Option<u64>,
    status: Option<u16>,
    class: Option<String>,
    took: u64,
}

#[derive(Default)]
struct Book {
    ring: Vec<DeliveryView>,
    failures_in_a_row: BTreeMap<String, u32>,
    outcomes: BTreeMap<String, BTreeMap<String, u64>>,
    last: BTreeMap<String, Last>,
    seq: u64,
}

struct Engine {
    endpoints: Vec<(String, String)>,
    book: Arc<Mutex<Book>>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// `POST`s a small JSON body to `url` and returns the status, or the class of the failure.
async fn deliver(url: &str, event: &str) -> Result<(u16, String), &'static str> {
    let rest = url.strip_prefix("http://").ok_or("scheme")?;
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let body = format!("{{\"type\":\"{event}\",\"data\":{{\"test\":true}}}}");
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let attempt = async {
        let mut stream = TcpStream::connect(authority).await.map_err(|_| "connect")?;
        stream.write_all(request.as_bytes()).await.map_err(|_| "write")?;
        let mut head = Vec::new();
        stream.read_to_end(&mut head).await.map_err(|_| "read")?;
        let text = String::from_utf8_lossy(&head);
        let status = text.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or("protocol")?;
        let excerpt = text.split_once("\r\n\r\n").map(|(_, b)| b.chars().take(200).collect()).unwrap_or_default();
        Ok((status, excerpt))
    };
    tokio::time::timeout(Duration::from_secs(3), attempt).await.map_err(|_| "timeout")?
}

impl HooksBackend for Engine {
    fn status(&self) -> HooksStatus {
        let book = self.book.lock().unwrap();
        let mut totals = HooksTotals::default();
        let endpoints = self
            .endpoints
            .iter()
            .map(|(name, url)| {
                let outcomes = book.outcomes.get(name).cloned().unwrap_or_default();
                for (word, n) in &outcomes {
                    *totals.outcomes.entry(word.clone()).or_default() += n;
                    totals.events += n;
                }
                let Last { success, failure, status, class, took: p50 } =
                    book.last.get(name).cloned().unwrap_or_default();
                EndpointStatus {
                    name: name.clone(),
                    url: url.clone(),
                    events: vec!["*".to_owned()],
                    streams: Vec::new(),
                    state: if book.failures_in_a_row.get(name).copied().unwrap_or(0) >= 3 {
                        EndpointState::Suspect
                    } else {
                        EndpointState::Ok
                    },
                    queue_depth: 0,
                    outcomes,
                    drops: BTreeMap::new(),
                    last_success_ms: success,
                    last_failure_ms: failure,
                    last_status: status,
                    last_error_class: class,
                    latency_p50_ms: success.or(failure).map(|_| p50),
                    latency_p99_ms: success.or(failure).map(|_| p50),
                }
            })
            .collect();
        HooksStatus { endpoints, totals }
    }

    fn deliveries(&self, endpoint: Option<&str>, limit: usize) -> Result<Vec<DeliveryView>, HooksError> {
        let book = self.book.lock().unwrap();
        Ok(book.ring.iter().rev().filter(|d| endpoint.is_none_or(|e| d.endpoint == e)).take(limit).cloned().collect())
    }

    fn catalog(&self) -> Vec<CatalogEntry> {
        let entry = |name: &str, mtx: Option<&str>, vars: &[&str], by: &str, fired| CatalogEntry {
            name: name.to_owned(),
            mediamtx: mtx.map(str::to_owned),
            variables: vars.iter().map(|v| (*v).to_owned()).collect(),
            fired_by: by.to_owned(),
            fired,
        };
        vec![
            entry(
                "stream.available",
                Some("runOnAvailable"),
                &["stream", "source"],
                "a source that reached running",
                true,
            ),
            entry(
                "reader.started",
                Some("runOnRead"),
                &["stream", "reader_kind", "reader_id"],
                "a viewer or consumer starting",
                true,
            ),
            entry(
                "record.segment.complete",
                Some("runOnRecordSegmentComplete"),
                &["stream", "path"],
                "a recording segment closing",
                false,
            ),
        ]
    }

    fn test(&self, request: TestRequest) -> BoxFuture<'static, Result<TestOutcome, HooksError>> {
        let found = self.endpoints.iter().find(|(n, _)| *n == request.endpoint).cloned();
        let book = Arc::clone(&self.book);
        Box::pin(async move {
            let (name, url) = found.ok_or(HooksError::UnknownEndpoint)?;
            let event = request.event.unwrap_or_else(|| "external.test".to_owned());
            let started = Instant::now();
            let result = deliver(&url, &event).await;
            let took = started.elapsed().as_millis() as u64;
            let (outcome, status, class, excerpt) = match result {
                Ok((s, e)) if (200..300).contains(&s) => ("delivered", Some(s), None, Some(e)),
                Ok((s, e)) => ("failed", Some(s), Some("status"), Some(e)),
                Err(class) => ("failed", None, Some(class), None),
            };
            let mut book = book.lock().unwrap();
            book.seq += 1;
            let id = format!("{:032x}", book.seq);
            let at = now_ms();
            *book.outcomes.entry(name.clone()).or_default().entry(outcome.to_owned()).or_default() += 1;
            let failures = book.failures_in_a_row.entry(name.clone()).or_default();
            *failures = if outcome == "delivered" { 0 } else { *failures + 1 };
            let last = book.last.entry(name.clone()).or_default();
            if outcome == "delivered" {
                last.success = Some(at);
            } else {
                last.failure = Some(at);
            }
            last.status = status;
            last.class = class.map(str::to_owned);
            last.took = took;
            let seq = book.seq;
            book.ring.push(DeliveryView {
                id: id.clone(),
                endpoint: name,
                event,
                stream: request.stream,
                seq,
                time_ms: at,
                attempts: 1,
                outcome: outcome.to_owned(),
                status,
                error_class: class.map(str::to_owned),
                latency_ms: Some(took),
                excerpt: excerpt.filter(|e| !e.is_empty()),
            });
            Ok(TestOutcome {
                id,
                outcome: outcome.to_owned(),
                status,
                error_class: class.map(str::to_owned),
                latency_ms: Some(took),
            })
        })
    }

    fn flush(&self, endpoint: Option<&str>) -> Result<FlushOutcome, HooksError> {
        if endpoint.is_some_and(|e| !self.endpoints.iter().any(|(n, _)| n == e)) {
            return Err(HooksError::UnknownEndpoint);
        }
        Ok(FlushOutcome { dropped: 0 })
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let token = args.next().expect("a token");
    let endpoints: Vec<(String, String)> = args
        .map(|a| {
            let (name, url) = a.split_once('=').expect("name=url");
            (name.to_owned(), url.to_owned())
        })
        .collect();
    let engine = Arc::new(Engine { endpoints, book: Arc::default() });
    let hub = Hub::new(Drivers::new(), Limits::default());
    let state = ApiState::new(hub, "stand-in", Auth::Credentials { basic: None, bearer: Some(token) })
        .with_permissions(oxrtc_api::config::Permissions { hooks_test: true, ..Default::default() })
        .with_hooks(engine);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("listening {}", listener.local_addr().unwrap());
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        stop.cancel();
    });
    oxrtc_api::serve(listener, oxrtc_api::router(state), cancel).await.unwrap();
}
