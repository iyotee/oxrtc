#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::*;
use crate::config::RawEndpoint;
use crate::transport::{HookReply, HookRequest, Sending, TransportError};

#[derive(Clone)]
enum Step {
    Status(u16),
    RetryAfter(u16, &'static str),
    Fail(TransportError),
    Hang,
}

#[derive(Clone, Debug)]
struct Seen {
    at: Instant,
    body: Value,
    headers: Vec<(String, String)>,
    url: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn ids(&self) -> Vec<String> {
        match &self.body {
            Value::Array(all) => all.iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect(),
            one => vec![one["id"].as_str().unwrap().to_owned()],
        }
    }
}

struct Fake {
    script: Mutex<VecDeque<Step>>,
    default: Mutex<Step>,
    seen: Mutex<Vec<Seen>>,
    now: AtomicUsize,
    peak: AtomicUsize,
    delay: Duration,
}

impl Fake {
    fn new(default: Step) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(VecDeque::new()),
            default: Mutex::new(default),
            seen: Mutex::new(Vec::new()),
            now: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            delay: Duration::from_millis(1),
        })
    }
    fn script(&self, steps: &[Step]) {
        self.script.lock().unwrap().extend(steps.iter().cloned());
    }
    fn set_default(&self, step: Step) {
        *self.default.lock().unwrap() = step;
    }
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

impl Transport for Fake {
    fn send<'a>(&'a self, _endpoint: &'a str, request: HookRequest) -> Sending<'a> {
        Box::pin(async move {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            self.seen.lock().unwrap().push(Seen {
                at: Instant::now(),
                body,
                headers: request.headers.clone(),
                url: request.url.expose().to_owned(),
            });
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            let step = self.script.lock().unwrap().pop_front().unwrap_or_else(|| self.default.lock().unwrap().clone());
            let result = match step {
                Step::Status(status) => Ok(HookReply { status, retry_after: None, excerpt: b"body".to_vec() }),
                Step::RetryAfter(status, text) => {
                    Ok(HookReply { status, retry_after: Some(text.to_owned()), excerpt: Vec::new() })
                }
                Step::Fail(error) => Err(error),
                Step::Hang => std::future::pending().await,
            };
            self.now.fetch_sub(1, Ordering::SeqCst);
            result
        })
    }
}

fn endpoint(name: &str, tweak: impl FnOnce(&mut RawEndpoint)) -> Endpoint {
    let mut raw =
        RawEndpoint { url: Some("http://127.0.0.1:9/hook/SECRET-PATH-TOKEN".into()), ..RawEndpoint::default() };
    tweak(&mut raw);
    Endpoint::build(name, raw).unwrap()
}

fn engine(endpoints: Vec<Endpoint>, fake: &Arc<Fake>, tweak: impl FnOnce(&mut HooksConfig)) -> Engine {
    let mut config = HooksConfig { endpoints, ..HooksConfig::default() };
    tweak(&mut config);
    let env = config.resolve_env(&|name| (name == "SECRET").then(|| "0123456789abcdef".to_owned())).unwrap();
    Engine::start(&config, env, fake.clone(), "9.9.9").unwrap()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..20_000 {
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

fn snapshot(engine: &Engine) -> Snapshot {
    engine.status()[0].snapshot.clone()
}

#[tokio::test(start_paused = true)]
async fn an_event_is_delivered_once_and_the_ring_and_counters_say_so() {
    let fake = Fake::new(Step::Status(200));
    let engine = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    let id = emit(&engine, "cam");
    until("delivered", || snapshot(&engine).outcomes[0] == 1).await;
    assert_eq!(fake.seen().len(), 1);
    assert_eq!(fake.seen()[0].ids(), std::slice::from_ref(&id));
    let ring = engine.deliveries(None, 10).unwrap();
    assert_eq!(
        (ring[0].0.as_str(), ring[0].1.outcome, ring[0].1.status, ring[0].1.attempts),
        ("a", "delivered", Some(200), 1)
    );
    assert_eq!(ring[0].1.excerpt.as_deref(), Some("body"));
    assert_eq!(engine.status()[0].url, "http://127.0.0.1:9/...");
}

#[tokio::test(start_paused = true)]
async fn a_500_then_a_200_is_the_same_id_on_the_second_attempt() {
    let fake = Fake::new(Step::Status(200));
    fake.script(&[Step::Status(500)]);
    let engine = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    let id = emit(&engine, "cam");
    until("delivered", || snapshot(&engine).outcomes[0] == 1).await;
    let seen = fake.seen();
    assert_eq!((seen.len(), seen[0].ids(), seen[1].ids()), (2, vec![id.clone()], vec![id]));
    assert_eq!((seen[0].header("x-oxrtc-attempt"), seen[1].header("x-oxrtc-attempt")), (Some("1"), Some("2")));
    assert_eq!(snapshot(&engine).outcomes, [1, 1, 0]);
    let wait = seen[1].at - seen[0].at;
    assert!((Duration::from_millis(300)..Duration::from_millis(900)).contains(&wait), "{wait:?}");
}

#[tokio::test(start_paused = true)]
async fn retry_after_in_seconds_is_waited_for() {
    let fake = Fake::new(Step::Status(200));
    fake.script(&[Step::RetryAfter(429, "7")]);
    let engine = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    emit(&engine, "cam");
    until("delivered", || snapshot(&engine).outcomes[0] == 1).await;
    let seen = fake.seen();
    assert!(seen[1].at - seen[0].at >= Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn a_400_is_final_and_a_redirect_is_not_followed() {
    let fake = Fake::new(Step::Status(400));
    fake.script(&[Step::Status(302)]);
    let engine = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    emit(&engine, "cam");
    emit(&engine, "cam");
    until("both failed", || snapshot(&engine).outcomes[2] == 2).await;
    assert_eq!(fake.seen().len(), 2, "no retry of a final answer");
    assert_eq!(snapshot(&engine).last_error_class.as_deref(), Some("status_400"));
}

#[tokio::test(start_paused = true)]
async fn the_attempts_are_never_more_than_retries_plus_one() {
    let fake = Fake::new(Step::Fail(TransportError::Connect));
    let engine = engine(vec![endpoint("a", |r| r.retries = Some(2))], &fake, |_| {});
    emit(&engine, "cam");
    until("given up", || snapshot(&engine).outcomes[2] == 1).await;
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(fake.seen().len(), 3);
    assert_eq!(snapshot(&engine).outcomes, [0, 2, 1]);
    assert_eq!(engine.deliveries(Some("a"), 1).unwrap()[0].1.outcome, "failed");
}

#[tokio::test(start_paused = true)]
async fn five_failures_make_the_endpoint_suspect_then_one_probe_recovers_it() {
    let fake = Fake::new(Step::Fail(TransportError::Timeout));
    let engine = engine(vec![endpoint("a", |r| (r.concurrency, r.retries) = (Some(8), Some(10)))], &fake, |_| {});
    for n in 0..8 {
        emit(&engine, &format!("cam{n}"));
    }
    until("suspect", || snapshot(&engine).suspect).await;
    let before = fake.seen().len();
    assert!(before >= 5);
    fake.set_default(Step::Status(200));
    until("recovered", || !snapshot(&engine).suspect).await;
    assert_eq!(snapshot(&engine).suspect_transitions, 1);
    until("all delivered", || snapshot(&engine).outcomes[0] == 8).await;
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_the_oldest_and_counts_it() {
    let fake = Fake::new(Step::Hang);
    let engine = engine(
        vec![endpoint("a", |r| (r.queue, r.concurrency, r.rate_per_second) = (Some(256), Some(1), Some(10_000)))],
        &fake,
        |_| {},
    );
    for n in 0..257 {
        emit(&engine, &format!("s{n}"));
    }
    let snap = snapshot(&engine);
    assert_eq!(snap.drops[DropReasonIndex::FULL], 1);
    assert_eq!(snap.events, 257);
}

struct DropReasonIndex;
impl DropReasonIndex {
    const FULL: usize = 0;
    const EXPIRED: usize = 1;
    const RATE: usize = 3;
    const FLUSHED: usize = 4;
}

#[tokio::test(start_paused = true)]
async fn an_event_older_than_the_window_expires_with_the_paused_clock() {
    let fake = Fake::new(Step::Fail(TransportError::Connect));
    let engine =
        engine(vec![endpoint("a", |r| (r.retry_window_seconds, r.retries) = (Some(10), Some(10)))], &fake, |_| {});
    emit(&engine, "cam");
    until("first attempt", || !fake.seen().is_empty()).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    until("expired", || snapshot(&engine).drops[DropReasonIndex::EXPIRED] == 1).await;
    assert_eq!(engine.deliveries(None, 1).unwrap()[0].1.outcome, "expired");
}

#[tokio::test(start_paused = true)]
async fn one_stream_stays_in_order_across_a_retry_while_another_goes_on() {
    let fake = Fake::new(Step::Status(200));
    fake.script(&[Step::Status(503)]);
    let engine = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    let mut a = Vec::new();
    let mut b = Vec::new();
    for _ in 0..3 {
        a.push(emit(&engine, "a"));
        b.push(emit(&engine, "b"));
    }
    until("all delivered", || snapshot(&engine).outcomes[0] == 6).await;
    let order: Vec<String> = fake.seen().iter().flat_map(Seen::ids).collect();
    let of = |ids: &Vec<String>| -> Vec<String> {
        let mut delivered: Vec<String> = Vec::new();
        for id in &order {
            if ids.contains(id) && !delivered.contains(id) {
                delivered.push(id.clone());
            }
        }
        delivered
    };
    assert_eq!(of(&a), a, "stream a was reordered by its retry");
    assert_eq!(of(&b), b);
    // The first attempt of b's first event did not wait for a's retry.
    assert!(order.iter().position(|id| *id == b[0]).unwrap() < order.iter().rposition(|id| *id == a[0]).unwrap());
}

#[tokio::test(start_paused = true)]
async fn concurrency_and_the_global_bound_are_respected() {
    let fake = Fake::new(Step::Status(200));
    let engine =
        engine(vec![endpoint("a", |r| (r.concurrency, r.rate_per_second) = (Some(3), Some(10_000)))], &fake, |c| {
            c.max_in_flight = 2
        });
    for n in 0..30 {
        emit(&engine, &format!("s{n}"));
    }
    until("all", || snapshot(&engine).outcomes[0] == 30).await;
    assert!(fake.peak.load(Ordering::SeqCst) <= 2, "{}", fake.peak.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn the_rate_limit_drops_what_the_bucket_cannot_pay_for() {
    let fake = Fake::new(Step::Status(200));
    let engine = engine(vec![endpoint("a", |r| r.rate_per_second = Some(5))], &fake, |_| {});
    for n in 0..30 {
        emit(&engine, &format!("s{n}"));
    }
    assert_eq!(snapshot(&engine).drops[DropReasonIndex::RATE], 20);
}

#[tokio::test(start_paused = true)]
async fn a_batch_goes_when_full_or_when_its_wait_is_over() {
    let fake = Fake::new(Step::Status(200));
    let engine = engine(vec![endpoint("a", |r| (r.batch_max, r.batch_wait_ms) = (Some(3), Some(200)))], &fake, |_| {});
    for n in 0..3 {
        emit(&engine, &format!("s{n}"));
    }
    until("full batch", || fake.seen().len() == 1).await;
    assert_eq!(fake.seen()[0].ids().len(), 3);
    let started = Instant::now();
    emit(&engine, "lonely");
    until("partial batch", || fake.seen().len() == 2).await;
    assert!(fake.seen()[1].at - started >= Duration::from_millis(200));
    assert_eq!(fake.seen()[1].ids().len(), 1);
    assert_eq!(fake.seen()[0].header("x-oxrtc-event"), Some("batch"));
    assert_eq!(fake.seen()[1].header("x-oxrtc-event"), Some("reader.started"));
}

#[tokio::test(start_paused = true)]
async fn a_rule_takes_its_streams_and_its_events_only() {
    let fake = Fake::new(Step::Status(200));
    let engine = engine(
        vec![endpoint("a", |r| {
            (r.streams, r.events) = (Some(vec!["cam*".into()]), Some(vec!["reader.started".into()]))
        })],
        &fake,
        |_| {},
    );
    emit(&engine, "cam1");
    emit(&engine, "door");
    engine.emit_kind(EventKind::ReaderStopped, Some("cam1"), json!({}));
    engine.emit_kind(EventKind::ServerStopping, None, json!({}));
    until("one", || snapshot(&engine).outcomes[0] == 1).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(fake.seen().len(), 1);
    assert_eq!(snapshot(&engine).events, 1);
}

#[tokio::test(start_paused = true)]
async fn the_keepalive_and_the_unwatched_event_come_from_the_engine() {
    let fake = Fake::new(Step::Status(200));
    let all = endpoint("a", |r| r.events = Some(vec!["server.keepalive".into(), "stream.unwatched".into()]));
    let engine = engine(vec![all], &fake, |c| (c.keepalive_seconds, c.unwatched_seconds) = (5, 8));
    engine.emit_kind(EventKind::StreamCreated, Some("cam"), json!({}));
    until("keepalive and unwatched", || snapshot(&engine).outcomes[0] >= 2).await;
    let kinds: Vec<String> = fake.seen().iter().map(|s| s.body["type"].as_str().unwrap().to_owned()).collect();
    assert!(
        kinds.contains(&"server.keepalive".to_owned()) && kinds.contains(&"stream.unwatched".to_owned()),
        "{kinds:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_signed_endpoint_sends_the_standard_webhooks_headers() {
    let fake = Fake::new(Step::Status(200));
    let engine = engine(vec![endpoint("a", |r| r.secret_env = Some("SECRET".into()))], &fake, |_| {});
    emit(&engine, "cam");
    until("delivered", || snapshot(&engine).outcomes[0] == 1).await;
    let seen = fake.seen();
    assert!(seen[0].header("webhook-signature").unwrap().starts_with("v1,"));
    assert_eq!(seen[0].header("webhook-id"), Some(seen[0].ids()[0].as_str()));
}

#[tokio::test(start_paused = true)]
async fn a_flush_drops_the_waiting_events_and_counts_them() {
    let fake = Fake::new(Step::Hang);
    let engine = engine(vec![endpoint("a", |r| (r.concurrency, r.ordered) = (Some(1), Some(false)))], &fake, |_| {});
    for n in 0..5 {
        emit(&engine, &format!("s{n}"));
    }
    until("one in flight", || fake.seen().len() == 1).await;
    assert_eq!(engine.flush(Some("a")), Some(4));
    assert_eq!(snapshot(&engine).drops[DropReasonIndex::FLUSHED], 4);
    assert_eq!(engine.flush(Some("nobody")), None);
}

#[tokio::test(start_paused = true)]
async fn shutdown_delivers_what_it_can_inside_its_bound_and_counts_the_rest() {
    let fake = Fake::new(Step::Status(200));
    let eng = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    for n in 0..5 {
        emit(&eng, &format!("s{n}"));
    }
    assert_eq!(eng.shutdown(Duration::from_secs(2)).await, 0);
    assert_eq!(fake.seen().len(), 5);
    emit(&eng, "late");
    assert_eq!(fake.seen().len(), 5, "nothing after shutdown");

    let hang = Fake::new(Step::Hang);
    let eng = engine(vec![endpoint("a", |_| {})], &hang, |_| {});
    for n in 0..5 {
        emit(&eng, &format!("s{n}"));
    }
    let started = Instant::now();
    assert_eq!(eng.shutdown(Duration::from_secs(2)).await, 5);
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[tokio::test(start_paused = true)]
async fn a_test_delivery_goes_outside_the_queue_and_says_how_it_ended() {
    let fake = Fake::new(Step::Status(204));
    let engine = engine(vec![endpoint("a", |_| {})], &fake, |_| {});
    let event = engine.make(EventKind::ReaderStarted, Some("cam"), json!({"test": true}));
    let result = engine.test("a", event).await.unwrap();
    assert_eq!((result.outcome, result.status, result.error_class), (Outcome::Delivered, Some(204), None));
    fake.set_default(Step::Status(400));
    let event = engine.make(EventKind::ReaderStarted, Some("cam"), json!({"test": true}));
    let result = engine.test("a", event).await.unwrap();
    assert_eq!((result.outcome, result.error_class.as_deref()), (Outcome::Failed, Some("status_400")));
    assert!(engine.test("nobody", engine.make(EventKind::ServerStarted, None, json!({}))).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn nothing_the_engine_shows_holds_the_url_a_header_value_or_the_secret() {
    let fake = Fake::new(Step::Status(200));
    let engine = engine(
        vec![endpoint("a", |r| {
            r.secret_env = Some("SECRET".into());
            r.headers = vec![("X-Token".into(), "HEADER-VALUE-TOKEN".into())];
        })],
        &fake,
        |_| {},
    );
    emit(&engine, "cam");
    until("delivered", || snapshot(&engine).outcomes[0] == 1).await;
    let shown = format!("{:?} {:?} {:?}", engine.status(), engine.deliveries(None, 10), engine);
    for secret in ["SECRET-PATH-TOKEN", "HEADER-VALUE-TOKEN", "0123456789abcdef"] {
        assert!(!shown.contains(secret), "{secret} leaked: {shown}");
    }
    assert!(fake.seen()[0].url.contains("SECRET-PATH-TOKEN"), "the transport does get the address");
}

#[tokio::test(start_paused = true)]
async fn an_endpoint_whose_environment_was_not_read_is_refused_at_start() {
    let fake = Fake::new(Step::Status(200));
    let config = HooksConfig {
        endpoints: vec![endpoint("a", |r| r.secret_env = Some("SECRET".into()))],
        ..HooksConfig::default()
    };
    let error = Engine::start(&config, Vec::new(), fake, "9.9.9").unwrap_err();
    assert_eq!(error.key, "endpoints.a");
}
