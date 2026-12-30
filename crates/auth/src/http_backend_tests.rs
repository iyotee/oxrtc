#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::net::IpAddr;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use futures_util::future::join_all;
use oxrtc_core::auth::{DenyKind, REFUSAL_PAUSE};
use serde_json::Value;

use super::*;
use crate::transport::{HttpGet, HttpReply};

type Answer = Result<(u16, String), TransportError>;

/// A backend that answers from a script and records what it was asked.
struct Fake {
    answer: Mutex<Answer>,
    asked: Mutex<Vec<Value>>,
    delay: Mutex<Duration>,
    busy: AtomicUsize,
    peak: AtomicUsize,
}

impl HttpTransport for Fake {
    fn get<'a>(&'a self, _: &'a HttpGet) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async { Err(TransportError::Protocol) })
    }

    fn post_json<'a>(&'a self, post: &'a HttpPost) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async move {
            self.asked.lock().expect("lock").push(serde_json::from_slice(&post.body).expect("json"));
            let now = self.busy.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            let delay = *self.delay.lock().expect("lock");
            tokio::time::sleep(delay).await;
            self.busy.fetch_sub(1, Ordering::SeqCst);
            let answer = self.answer.lock().expect("lock").clone();
            answer.map(|(status, body)| HttpReply { status, etag: None, body: body.into_bytes() })
        })
    }
}

impl Fake {
    fn new(status: u16, body: &str) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(Ok((status, body.to_owned()))),
            asked: Mutex::new(Vec::new()),
            delay: Mutex::new(Duration::ZERO),
            busy: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        })
    }

    fn says(&self, answer: Answer) {
        *self.answer.lock().expect("lock") = answer;
    }

    fn calls(&self) -> usize {
        self.asked.lock().expect("lock").len()
    }
}

fn config() -> HttpBackendConfig {
    HttpBackendConfig::new("http://127.0.0.1:9/auth")
}

/// 2026-01-01T00:00:00Z.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_225_600)
}

fn backend(config: HttpBackendConfig, fake: &Arc<Fake>) -> HttpBackend {
    let transport: Arc<dyn HttpTransport> = fake.clone();
    HttpBackend::with_clock(config, transport, Arc::new(now))
}

fn read<'a>(path: &'a str, user: &str, pass: &str) -> AuthRequest<'a> {
    let ip: IpAddr = "192.0.2.7".parse().expect("address");
    let credentials = if user.is_empty() && pass.is_empty() {
        Credentials::None
    } else {
        Credentials::Password { user: user.into(), pass: pass.into() }
    };
    AuthRequest::new(Action::Read, path, Protocol::Rtsp, ip).with_credentials(credentials)
}

#[tokio::test(start_paused = true)]
async fn a_2xx_grants_what_was_asked_and_nothing_else() {
    let fake = Fake::new(200, "");
    let backend = backend(config(), &fake);
    let grant = backend.authorize(&read("cam1", "alice", "pw")).await.expect("allow");
    assert_eq!(&*grant.user, "alice");
    assert_eq!(grant.expires_at, None);
    assert!(grant.allows_through(Action::Read, "cam1", Protocol::Rtsp));
    assert!(!grant.allows_through(Action::Read, "cam2", Protocol::Rtsp));
    assert!(!grant.allows_through(Action::Publish, "cam1", Protocol::Rtsp));
    assert!(!grant.allows_through(Action::Read, "cam1", Protocol::Hls));
    assert_eq!(grant.actions(), vec![Action::Read]);
    assert!(backend.is_current(&grant));

    let ip: IpAddr = "192.0.2.7".parse().expect("address");
    let api = AuthRequest::new(Action::Api, "", Protocol::Http, ip);
    let grant = backend.authorize(&api).await.expect("allow");
    assert_eq!(&*grant.user, "anonymous");
    assert!(grant.allows_through(Action::Streams, "cam9", Protocol::Http));
    assert!(!grant.allows_through(Action::Read, "cam9", Protocol::Http));
}

#[tokio::test(start_paused = true)]
async fn the_answer_names_the_user_and_the_end() {
    let fake = Fake::new(200, r#"{"expireAt":"2026-01-01T00:00:06Z","user":"door"}"#);
    let grant = backend(config(), &fake).authorize(&read("cam1", "alice", "pw")).await.expect("allow");
    assert_eq!(&*grant.user, "door");
    assert_eq!(grant.expires_at, Some(now() + Duration::from_secs(6)));
}

#[tokio::test(start_paused = true)]
async fn a_no_is_a_challenge_without_a_credential_and_a_refusal_with_one() {
    let fake = Fake::new(401, "no");
    let backend = backend(config(), &fake);
    let denied = backend.authorize(&read("cam1", "", "")).await.expect_err("deny");
    assert!(denied.ask_credentials && denied.pause.is_zero(), "{denied:?}");
    assert_eq!(fake.asked.lock().expect("lock")[0]["user"], "", "MediaMTX asks with empty strings");
    let denied = backend.authorize(&read("cam1", "alice", "pw")).await.expect_err("deny");
    assert_eq!((denied.kind, denied.ask_credentials, denied.pause), (DenyKind::Credentials, false, REFUSAL_PAUSE));
    fake.says(Ok((200, r#"{"expireAt":"2020-01-01T00:00:00Z"}"#.into())));
    let denied = backend.authorize(&read("cam1", "alice", "pw")).await.expect_err("past");
    assert_eq!(denied.kind, DenyKind::Expired);
    fake.says(Ok((200, "OK".into())));
    let denied = backend.authorize(&read("cam1", "alice", "pw")).await.expect_err("not JSON");
    assert_eq!(denied.kind, DenyKind::Credentials);
    assert!(denied.detail.contains("not JSON"), "{}", denied.detail);
    fake.says(Err(TransportError::TooLarge));
    assert_eq!(backend.authorize(&read("cam1", "alice", "pw")).await.expect_err("long").kind, DenyKind::Credentials);
}

#[tokio::test(start_paused = true)]
async fn a_backend_that_cannot_answer_is_unavailable_not_a_wrong_password() {
    let fake = Fake::new(500, "");
    let backend = backend(config(), &fake);
    for answer in [
        Ok((500, String::new())),
        Ok((503, "later".into())),
        Err(TransportError::Connect),
        Err(TransportError::Tls),
        Err(TransportError::Protocol),
    ] {
        fake.says(answer.clone());
        let denied = backend.authorize(&read("cam1", "alice", "pw")).await.expect_err("down");
        assert_eq!(denied.kind, DenyKind::Unavailable, "{answer:?}");
        assert!(denied.retry_after.is_some());
    }
    // a transport that does not keep its timeout
    *fake.delay.lock().expect("lock") = Duration::from_secs(3600);
    let started = Instant::now();
    let denied = backend.authorize(&read("cam1", "alice", "pw")).await.expect_err("stall");
    assert_eq!(denied.kind, DenyKind::Unavailable);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    assert_eq!(backend.stats().unavailable, 6);
}

#[tokio::test(start_paused = true)]
async fn the_log_line_never_repeats_what_the_backend_echoes() {
    let fake = Fake::new(403, r#"{"password":"s3cret","token":"s3cret"}"#);
    let mut configured = config();
    configured.headers.push(("Authorization".into(), "Bearer backend-key".into()));
    let backend = backend(configured, &fake);
    let denied = backend.authorize(&read("cam1", "alice", "s3cret")).await.expect_err("deny");
    assert!(!denied.detail.contains("s3cret"), "{}", denied.detail);
    assert!(denied.detail.contains("403"));
    fake.says(Ok((403, "bad key backend-key".into())));
    let denied = backend.authorize(&read("cam1", "alice", "pw9")).await.expect_err("deny");
    assert!(!denied.detail.contains("backend-key"), "{}", denied.detail);
    fake.says(Ok((403, "refused token t0k".into())));
    let mut request = read("cam1", "", "");
    request.protocol = Protocol::Hls;
    request.query = "token=t0k";
    let denied = backend.authorize(&request).await.expect_err("deny");
    assert!(!denied.detail.contains("t0k"), "{}", denied.detail);
    fake.says(Ok((403, "no such stream".into())));
    let denied = backend.authorize(&read("cam1", "alice", "pw8")).await.expect_err("deny");
    assert!(denied.detail.ends_with("no such stream"), "{}", denied.detail);
}

#[tokio::test(start_paused = true)]
async fn excluded_unsendable_and_bare_requests_never_reach_the_backend() {
    let fake = Fake::new(403, "");
    let mut configured = config();
    let section = crate::config::AuthSection::parse(
        &serde_norway::from_str("{method: http, http: {url: 'http://h/a', exclude: [{action: metrics}]}}")
            .expect("yaml"),
    )
    .expect("section");
    configured.exclude = HttpBackendConfig::from_section(&section).expect("http").exclude;
    configured.ask_without_credentials = false;
    let backend = backend(configured, &fake);
    let ip: IpAddr = "192.0.2.7".parse().expect("address");
    let metrics = AuthRequest::new(Action::Metrics, "", Protocol::Http, ip);
    assert!(backend.authorize(&metrics).await.is_ok());
    let proxy = read("cam1", "", "").with_credentials(Credentials::ProxyUser("alice".into()));
    assert_eq!(backend.authorize(&proxy).await.expect_err("proxy").kind, DenyKind::Credentials);
    assert!(backend.authorize(&read("cam1", "", "")).await.expect_err("bare").ask_credentials);
    assert_eq!(fake.calls(), 0);
    let challenge = backend.challenge(Protocol::Rtsp);
    assert!(challenge.basic && challenge.bearer && !challenge.digest);
}

#[tokio::test(start_paused = true)]
async fn every_request_asks_unless_a_cache_time_is_set() {
    let fake = Fake::new(200, "");
    let without = backend(config(), &fake);
    for _ in 0..3 {
        without.authorize(&read("cam1", "alice", "pw")).await.expect("allow");
    }
    assert_eq!(fake.calls(), 3);

    let fake = Fake::new(200, "");
    let mut configured = config();
    configured.cache_ttl = Duration::from_secs(30);
    configured.deny_cache_ttl = Duration::from_secs(2);
    let cached = backend(configured, &fake);
    for session in ["a", "b", "c"] {
        let mut request = read("cam1", "alice", "pw");
        request.session = Some(session);
        cached.authorize(&request).await.expect("allow");
    }
    assert_eq!(fake.calls(), 1, "the session id is not part of the question");
    cached.authorize(&read("cam2", "alice", "pw")).await.expect("allow");
    cached.authorize(&read("cam1", "alice", "pw2")).await.expect("allow");
    assert_eq!(fake.calls(), 3, "another stream and another password ask again");
    tokio::time::advance(Duration::from_secs(31)).await;
    cached.authorize(&read("cam1", "alice", "pw")).await.expect("allow");
    assert_eq!(fake.calls(), 4);

    fake.says(Ok((401, String::new())));
    for _ in 0..3 {
        assert_eq!(cached.authorize(&read("cam3", "eve", "x")).await.expect_err("deny").pause, REFUSAL_PAUSE);
    }
    assert_eq!(fake.calls(), 5);
    tokio::time::advance(Duration::from_secs(3)).await;
    let _ = cached.authorize(&read("cam3", "eve", "x")).await;
    assert_eq!(fake.calls(), 6);
    assert_eq!(cached.stats().cache_hits, 4);
}

#[tokio::test(start_paused = true)]
async fn an_outage_is_not_cached_and_an_answer_is_not_kept_past_its_end() {
    let fake = Fake::new(500, "");
    let mut configured = config();
    configured.cache_ttl = Duration::from_secs(30);
    configured.deny_cache_ttl = Duration::from_secs(30);
    let backend = backend(configured, &fake);
    assert!(backend.authorize(&read("cam1", "alice", "pw")).await.is_err());
    fake.says(Ok((200, r#"{"expireAt":"2026-01-01T00:00:05Z"}"#.into())));
    backend.authorize(&read("cam1", "alice", "pw")).await.expect("back");
    backend.authorize(&read("cam1", "alice", "pw")).await.expect("held");
    assert_eq!(fake.calls(), 2);
    tokio::time::advance(Duration::from_secs(6)).await;
    backend.authorize(&read("cam1", "alice", "pw")).await.expect("asked again");
    assert_eq!(fake.calls(), 3, "the answer ended at its expireAt, before cache_ttl_ms");
}

#[tokio::test(start_paused = true)]
async fn the_backend_never_sees_more_than_max_in_flight_and_the_queue_is_bounded() {
    let fake = Fake::new(200, "");
    *fake.delay.lock().expect("lock") = Duration::from_millis(200);
    let mut configured = config();
    configured.max_in_flight = 4;
    let backend = backend(configured, &fake);
    let requests: Vec<_> = (0..80).map(|_| read("cam1", "alice", "pw")).collect();
    let answers = join_all(requests.iter().map(|request| backend.authorize(request))).await;
    assert_eq!(fake.peak.load(Ordering::SeqCst), 4);
    assert_eq!(answers.iter().filter(|a| a.is_ok()).count(), 4 + MAX_WAITING);
    for denied in answers.iter().filter_map(|a| a.as_ref().err()) {
        assert_eq!(denied.kind, DenyKind::Unavailable);
    }
    // the places of the queue were all given back
    assert_eq!(backend.waiting.load(Ordering::SeqCst), 0);
    backend.authorize(&read("cam1", "alice", "pw")).await.expect("free again");
}

#[tokio::test(start_paused = true)]
async fn a_client_that_hangs_up_while_it_waits_gives_its_place_back() {
    let fake = Fake::new(200, "");
    *fake.delay.lock().expect("lock") = Duration::from_secs(5);
    let mut configured = config();
    configured.max_in_flight = 1;
    let backend = backend(configured, &fake);
    let (first, second) = (read("cam1", "a", "a"), read("cam1", "b", "b"));
    let held = backend.authorize(&first);
    let gone = tokio::time::timeout(Duration::from_secs(1), backend.authorize(&second));
    let (held, gone) = tokio::join!(held, gone);
    assert!(held.is_ok() && gone.is_err());
    assert_eq!(backend.waiting.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn the_cache_never_holds_more_than_its_bound() {
    let cache = Cache::new();
    let held = Held::Allow { user: String::new(), expires_at: None };
    for n in 0..crate::http_cache::MAX_ENTRIES + 100 {
        cache.put(cache.tag(&n.to_le_bytes()), held.clone(), Duration::from_secs(60));
    }
    assert_eq!(cache.len(), crate::http_cache::MAX_ENTRIES);
    cache.put(cache.tag(b"never"), held, Duration::ZERO);
    assert_eq!(cache.get(&cache.tag(b"never"), now()), None);
}
