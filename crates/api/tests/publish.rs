//! Pushes over the API (D87), with a pusher that writes to a TCP peer. It is
//! registered under `rtmp` and `rtmps`, so that what hides those addresses is
//! what is tested. Only loopback is ever dialled: a destination elsewhere
//! fails at once, its error quoting the whole address, key and all.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_api::{ApiState, config};
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, Drivers, Event, Hub, Limits, PushDriver, PushError, PushLimits, PushSession,
    PushState, SourceSpec, SourceState, SpecError, Want,
};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct ToPeer;

impl PushDriver for ToPeer {
    fn schemes(&self) -> &[&'static str] {
        &["rtmp", "rtmps"]
    }

    fn check(&self, destination: &SourceSpec) -> Result<(), SpecError> {
        if destination.target().starts_with("//") {
            Ok(())
        } else {
            Err(SpecError::Invalid(format!("{} names no host", destination.expose())))
        }
    }

    fn run(self: Arc<Self>, session: PushSession) -> BoxFuture<'static, Result<(), PushError>> {
        Box::pin(async move {
            let url = session.destination().base().to_owned();
            let authority = url.split("//").nth(1).unwrap_or_default().split('/').next().unwrap_or_default();
            if !authority.starts_with("127.0.0.1:") {
                return Err(PushError::Unreachable(format!("cannot connect to {url}")));
            }
            let socket =
                TcpStream::connect(authority).await.map_err(|e| PushError::Unreachable(format!("{url}: {e}")))?;
            let (mut read, mut write) = socket.into_split();
            session.connected(Some(authority));
            let cancelled = session.cancelled();
            let mut subscription = session.subscribe(&Want::all()).await?;
            let mut said = [0u8; 16];
            loop {
                tokio::select! {
                    biased;
                    () = cancelled.cancelled() => {
                        let _ = write.write_all(b"bye").await;
                        return Ok(());
                    }
                    _ = read.read(&mut said) => return Err(PushError::Ended),
                    event = subscription.recv() => {
                        if let Event::Frame { frame, .. } = event? {
                            write.write_all(&frame.data).await.map_err(|_| PushError::Ended)?;
                            session.sent(frame.data.len() as u64);
                        }
                    }
                }
            }
        })
    }
}

/// The destination: takes every connection and counts what it is sent.
struct Peer {
    addr: SocketAddr,
    received: Arc<AtomicU64>,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Peer {
    async fn at(addr: SocketAddr) -> Self {
        // A port just left may take a moment to be bound again.
        let mut listener = TcpListener::bind(addr).await;
        for _ in 0..100 {
            if listener.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            listener = TcpListener::bind(addr).await;
        }
        let listener = listener.unwrap();
        let addr = listener.local_addr().unwrap();
        let received = Arc::new(AtomicU64::new(0));
        let stop = CancellationToken::new();
        let (count, stopped) = (received.clone(), stop.clone());
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    () = stopped.cancelled() => return,
                    accepted = listener.accept() => accepted,
                };
                let Ok((mut socket, _)) = accepted else { return };
                let (count, stopped) = (count.clone(), stopped.clone());
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    loop {
                        let read = tokio::select! {
                            () = stopped.cancelled() => return,
                            read = socket.read(&mut buffer) => read,
                        };
                        match read {
                            Ok(0) | Err(_) => return,
                            Ok(n) => count.fetch_add(n as u64, Ordering::SeqCst),
                        };
                    }
                });
            }
        });
        Self { addr, received, stop, task }
    }

    async fn new() -> Self {
        Self::at(SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    fn received(&self) -> u64 {
        self.received.load(Ordering::SeqCst)
    }

    /// Goes away: its listener and its connections close.
    async fn stop(self) {
        self.stop.cancel();
        self.task.await.unwrap();
    }
}

/// An API over a hub that can push, with the camera `cam`.
fn api(push: PushLimits, configure: impl FnOnce(ApiState) -> ApiState) -> Api {
    let factory = Arc::new(FakeFactory::default());
    factory.add("a", Script { interval: Duration::from_millis(10), ..Script::video(Codec::H264, 1_000_000) });
    let mut drivers = Drivers::new();
    drivers.register(factory.clone());
    drivers.register_push(Arc::new(ToPeer));
    let hub = Hub::new(drivers, Limits { push, ..limits() });
    hub.upsert("cam", &["fake:a"]).unwrap();
    let state = configure(ApiState::new(hub.clone(), "1.2.3-test", auth()));
    Api { router: oxrtc_api::router(state), hub, factory }
}

fn quick() -> PushLimits {
    PushLimits {
        retry_initial: Duration::from_millis(50),
        retry_max: Duration::from_millis(200),
        ..PushLimits::default()
    }
}

fn encoded(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

async fn post(api: &Api, src: &str, dst: &str) -> Reply {
    api.call(Method::POST, &format!("/api/streams?src={src}&dst={}", encoded(dst))).await
}

async fn stop(api: &Api, dst: &str) -> Reply {
    api.call(Method::DELETE, &format!("/api/publish?src=cam&dst={}", encoded(dst))).await
}

async fn listed(api: &Api) -> Vec<Value> {
    let reply = api.call(Method::GET, "/api/publish").await;
    assert_eq!(reply.status, StatusCode::OK);
    reply.json().as_array().unwrap().clone()
}

async fn cam(api: &Api) -> Value {
    api.call(Method::GET, "/api/streams?src=cam").await.json()
}

fn consumers(stream: &Value) -> Vec<Value> {
    stream["consumers"].as_array().cloned().unwrap_or_default()
}

async fn until(mut check: impl FnMut() -> bool) -> bool {
    eventually(Duration::from_secs(10), &mut check).await
}

#[tokio::test]
async fn a_push_holds_its_camera_survives_its_peer_restarting_and_is_stopped() {
    let api = api(quick(), |s| s);
    let peer = Peer::new().await;
    let addr = peer.addr;
    let dst = format!("rtmp://{addr}/live/k3y-0f-th3-st4tion");
    let shown = format!("rtmp://{addr}/live/***");
    assert_eq!(cam(&api).await["sources"][0]["state"], "idle", "an on-demand camera nobody reads");

    assert_eq!(post(&api, "cam", &dst).await.status, StatusCode::OK);
    assert_eq!(post(&api, "cam", &dst).await.status, StatusCode::OK, "the same push again");
    assert!(until(|| peer.received() > 0).await, "nothing reached the destination");
    let pushes = listed(&api).await;
    assert_eq!(pushes.len(), 1);
    let push = &pushes[0];
    assert_eq!(
        (&push["stream"], &push["url"], &push["protocol"], &push["state"], &push["configured"]),
        (&"cam".into(), &shown.as_str().into(), &"rtmp".into(), &"sending".into(), &false.into())
    );
    assert_eq!(push["remote_addr"], addr.to_string());
    assert!(push["bytes"].as_u64().unwrap() > 0 && push["uptime_seconds"].is_u64(), "{push}");
    let stream = cam(&api).await;
    let readers = consumers(&stream);
    assert_eq!(readers.len(), 1, "{stream}");
    assert_eq!(
        (&readers[0]["format_name"], &readers[0]["protocol"], &readers[0]["url"]),
        (&"rtmp".into(), &"rtmp".into(), &shown.as_str().into())
    );
    // The camera is `running` a tick after its first frames.
    assert!(until(|| api.hub.get("cam").unwrap().snapshot().sources[0].state == SourceState::Running).await);

    // The destination goes: the push retries, and holds nothing meanwhile.
    peer.stop().await;
    assert!(until(|| api.hub.pushes()[0].state == PushState::Retrying && api.hub.pushes()[0].restarts > 1).await);
    let push = listed(&api).await.remove(0);
    assert!(push["error"].is_string(), "{push}");
    assert!(!push.to_string().contains("k3y"), "{push}");
    assert!(consumers(&cam(&api).await).is_empty(), "a destination that is down holds nothing");

    // It comes back, at the same address: the push goes on.
    let peer = Peer::at(addr).await;
    assert!(until(|| peer.received() > 0 && api.hub.pushes()[0].state == PushState::Sending).await);

    assert_eq!(stop(&api, &shown).await.status, StatusCode::OK, "named as the listing shows it");
    assert!(listed(&api).await.is_empty());
    // It leaves the stream once its goodbye is said.
    assert!(until(|| api.hub.get("cam").unwrap().snapshot().consumers.is_empty()).await);
    assert_eq!(stop(&api, &shown).await.status, StatusCode::NOT_FOUND);
    assert_eq!(stop(&api, &dst).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn removing_the_stream_ends_the_pushes_added_by_the_api() {
    let api = api(quick(), |s| s);
    let peer = Peer::new().await;
    assert_eq!(post(&api, "cam", &format!("rtmp://{}/live/abcde", peer.addr)).await.status, StatusCode::OK);
    assert!(until(|| peer.received() > 0).await);
    assert_eq!(api.call(Method::DELETE, "/api/streams?src=cam").await.status, StatusCode::OK);
    assert!(until(|| api.hub.pushes().is_empty()).await);
}

#[tokio::test]
async fn what_cannot_be_pushed_is_refused_with_its_reason() {
    let api = api(PushLimits { max_per_stream: 2, max_total: 3, ..quick() }, |s| s);
    api.hub.upsert("yard", &["fake:a"]).unwrap();
    // No such stream: go2rtc's 404, whatever the destination.
    assert_eq!(post(&api, "nope", "srt://h/app").await.status, StatusCode::NOT_FOUND);
    // A sound played into a camera is not a push.
    assert_eq!(post(&api, "yard", "cam").await.status, StatusCode::NOT_IMPLEMENTED);
    for (dst, reason) in [
        ("srt://h:1/app", "cannot push to srt:"),
        ("rtmp:s3cr3t-key-without-host", "names no host"),
        ("no-scheme-at-all", "scheme"),
    ] {
        let reply = post(&api, "cam", dst).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{dst}");
        assert!(reply.text().contains(reason), "{dst}: {}", reply.text());
        assert!(!reply.text().contains("s3cr3t-key"), "{}", reply.text());
    }
    for (stream, key) in [("cam", "one"), ("cam", "two")] {
        assert_eq!(post(&api, stream, &format!("rtmp://h.invalid/app/{key}")).await.status, StatusCode::OK);
    }
    let ninth = post(&api, "cam", "rtmp://h.invalid/app/three").await;
    assert_eq!(ninth.status, StatusCode::BAD_REQUEST);
    assert!(ninth.text().contains("publish.max_per_stream"), "{}", ninth.text());
    assert_eq!(post(&api, "yard", "rtmp://h.invalid/app/four").await.status, StatusCode::OK);
    let over = post(&api, "yard", "rtmp://h.invalid/app/five").await;
    assert!(over.text().contains("publish.max_total"), "{}", over.text());
    assert_eq!(listed(&api).await.len(), 3);
}

#[tokio::test]
async fn two_pushes_listed_alike_are_stopped_by_their_ids() {
    let api = api(quick(), |s| s);
    for key in ["first-key", "second-key"] {
        assert_eq!(post(&api, "cam", &format!("rtmp://h.invalid/app/{key}")).await.status, StatusCode::OK);
    }
    assert_eq!(stop(&api, "rtmp://h.invalid/app/***").await.status, StatusCode::CONFLICT);
    for uri in ["/api/publish", "/api/publish?src=cam", "/api/publish?dst=x", "/api/publish?id=one"] {
        assert_eq!(api.call(Method::DELETE, uri).await.status, StatusCode::BAD_REQUEST, "{uri}");
    }
    // Written as it was given, it is the one meant.
    assert_eq!(stop(&api, "rtmp://h.invalid/app/second-key").await.status, StatusCode::OK);
    let left = listed(&api).await;
    assert_eq!(left.len(), 1);
    let id = left[0]["id"].as_u64().unwrap();
    assert_eq!(api.call(Method::DELETE, &format!("/api/publish?id={id}")).await.status, StatusCode::OK);
    assert_eq!(api.call(Method::DELETE, &format!("/api/publish?id={id}")).await.status, StatusCode::NOT_FOUND);
    assert!(listed(&api).await.is_empty());
}

#[tokio::test]
async fn adding_and_stopping_need_the_permission_and_listing_does_not() {
    let (parsed, _) = config::parse("api:\n  token: t\n  allow_stream_changes: false\n").unwrap();
    let api = api(quick(), |s| s.with_permissions(parsed.api.permissions));
    for reply in [post(&api, "cam", "rtmp://h.invalid/app/key").await, stop(&api, "rtmp://h.invalid/app/key").await] {
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert!(reply.text().contains("api.allow_stream_changes"), "{}", reply.text());
    }
    assert!(listed(&api).await.is_empty());
    // And an unauthenticated caller reads nothing.
    let anonymous = api.send(Method::GET, "/api/publish", Vec::new(), None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn no_key_of_any_service_is_in_a_response_or_a_log_line() {
    let (logs, _guard) = Logs::capture();
    let api = api(quick(), |s| s);
    // YouTube, Twitch, Telegram (a colon in the key), Facebook (the key and
    // its parameters), a Reolink camera (the password in the query).
    let corpus = [
        ("rtmp://a.rtmp.youtube.com/live2/abcd-efgh-ijkl-mnop", &["abcd-efgh", "ijkl-mnop"][..]),
        ("rtmps://live.twitch.tv/app/live_123456789_AbCdEfGhIjKlMnOp", &["123456789", "AbCdEfGh"]),
        ("rtmps://dc4-1.rtmp.t.me/s/1357924680:AAHdqTcvCH1vGWJxfSeofSAs0K", &["1357924680", "AAHdqTcvCH1"]),
        (
            "rtmps://live-api-s.facebook.com:443/rtmp/FB-2468013579?s_bl=1&s_sc=Wq9zLm4Kx&a=AbxT7yPq2n",
            &["2468013579", "Wq9zLm4Kx", "AbxT7yPq2n"],
        ),
        (
            "rtmp://192.0.2.60/bcs/channel0_main.bcs?channel=0&stream=0&user=admin&password=Sup3rS3cretPw",
            &["Sup3rS3cretPw"],
        ),
    ];
    let mut seen = String::new();
    for (url, _) in corpus {
        let reply = post(&api, "cam", url).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
        seen += &reply.text();
    }
    assert!(until(|| api.hub.pushes().iter().all(|p| p.error.is_some())).await);
    for uri in ["/api/publish", "/api/streams", "/api/streams?src=cam", "/api/streams.dot", "/api/log"] {
        seen += &api.call(Method::GET, uri).await.text();
    }
    for (url, _) in corpus {
        seen += &post(&api, "nope", url).await.text();
        seen += &post(&api, "cam", &url.replace("rtmp", "srt")).await.text();
        seen += &stop(&api, &format!("{url}x")).await.text();
        assert_eq!(stop(&api, url).await.status, StatusCode::OK);
    }
    assert!(listed(&api).await.is_empty());
    let logged = logs.text();
    assert!(logged.contains("push: added") && logged.contains("cannot connect to"), "{logged}");
    for (url, secrets) in corpus {
        for secret in secrets {
            assert!(!seen.contains(secret), "{url}: {secret} in a response: {seen}");
            assert!(!logged.contains(secret), "{url}: {secret} in the log: {logged}");
        }
    }
}
