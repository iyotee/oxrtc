//! `/api/ws?dst=<stream>`, go2rtc's WebSocket dialect for publishers (WHIPR2):
//! the role comes from the query alone, both offer dialects are answered
//! without waiting for candidates, candidates go both ways, the session
//! outlives its socket, a caller's `ice_servers` are never used, a `dst` socket
//! never subscribes and a `src` socket never publishes. The backend is a fake
//! (the engine is WHIPE2's); `apps/oxrtc/tests/ws_publish.rs` runs the real one.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::ws::{Next, error_of, open, open_ok, serve};
use common::*;
use oxrtc_api::IceRestart;
use oxrtc_api::{
    AnswerError, Answered, ApiState, PublishError, PublishVia, PublisherAnswerer, ResourceError, ServeLimits, WsLimits,
};
use oxrtc_core::{BoxFuture, Codec, Stream};
use serde_json::json;

const ANSWER: &str = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n\
                      a=candidate:1 1 udp 2130706431 127.0.0.1 40000 typ host\r\n\
                      a=end-of-candidates\r\n";
const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\n";
const CANDIDATE: &str = "candidate:7 1 udp 2130706431 192.168.1.9 50000 typ host";
const PUBLISHER_RESOURCE: &str = "fedcba9876543210fedcba9876543210";

/// One offer as the backend was given it: stream, SDP, address, agent, route.
type Seen = (String, String, Option<SocketAddr>, Option<String>, PublishVia);

/// A publisher backend that records what it is given.
struct FakePublisher {
    result: Result<String, PublishError>,
    delay: Duration,
    seen: Mutex<Vec<Seen>>,
    patched: Mutex<Vec<(String, String)>>,
    closed: Mutex<Vec<String>>,
}

impl FakePublisher {
    fn new(result: Result<String, PublishError>) -> Arc<Self> {
        Self::slow(result, Duration::ZERO)
    }

    fn slow(result: Result<String, PublishError>, delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            result,
            delay,
            seen: Mutex::new(Vec::new()),
            patched: Mutex::new(Vec::new()),
            closed: Mutex::new(Vec::new()),
        })
    }
}

impl PublisherAnswerer for FakePublisher {
    fn accept(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        remote: Option<SocketAddr>,
        user_agent: Option<String>,
        via: PublishVia,
    ) -> BoxFuture<'static, Result<Answered, PublishError>> {
        self.seen.lock().unwrap().push((stream.name().to_owned(), offer_sdp, remote, user_agent, via));
        let (result, delay) = (self.result.clone(), self.delay);
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            result.map(|sdp| Answered { sdp, resource: PUBLISHER_RESOURCE.into(), mic: None })
        })
    }

    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>> {
        self.patched.lock().unwrap().push((resource, fragment));
        Box::pin(async { Ok(None) })
    }

    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>> {
        self.closed.lock().unwrap().push(resource);
        Box::pin(async { Ok(()) })
    }
}

fn base(answerer: &Arc<FakeAnswerer>) -> ApiState {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam1"]).unwrap();
    ApiState::new(hub, "1.9.15", auth()).with_webrtc(answerer.clone())
}

fn state(answerer: &Arc<FakeAnswerer>, publisher: &Arc<FakePublisher>) -> ApiState {
    base(answerer).with_publisher(publisher.clone())
}

fn untouched(answerer: &Arc<FakeAnswerer>) -> bool {
    answerer.seen.lock().unwrap().is_empty() && answerer.patched.lock().unwrap().is_empty()
}

#[tokio::test]
async fn a_dst_socket_is_a_publishers_and_its_offer_goes_to_the_publisher_backend() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let auth = basic(USER, PASS);
    let handshake = common::ws::Handshake {
        authorization: Some(&auth),
        user_agent: Some("Mozilla/5.0 Edg/158"),
        ..Default::default()
    };
    let mut client = open(server.addr, "?dst=cam", handshake).await.unwrap();
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    assert_eq!(client.json().await, json!({"type": "webrtc/answer", "value": ANSWER}), "go2rtc's dialect 1");
    assert_eq!(
        client.json().await,
        json!({"type": "webrtc/candidate", "value": "candidate:1 1 udp 2130706431 127.0.0.1 40000 typ host"}),
        "the answer's own candidates follow it as messages (go2rtc's asyncCandidates)"
    );
    assert_eq!(client.next(Duration::from_millis(200)).await, Next::Nothing);
    let seen = publisher.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![(
            "cam".to_owned(),
            OFFER.to_owned(),
            Some(client.local),
            Some("Mozilla/5.0 Edg/158".to_owned()),
            PublishVia::WebSocket
        )],
        "from the socket's address, listed by the page's agent, as a websocket publisher"
    );
    assert!(untouched(&viewers), "a publisher is never a viewer");
}

#[tokio::test]
async fn home_assistants_dialect_is_answered_in_kind_and_its_ice_servers_are_not_used() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    let relay = json!([{"urls": ["turn:10.0.0.9:3478"], "username": "u", "credential": "p"}]);
    client.send(json!({"type": "webrtc", "value": {"type": "offer", "sdp": OFFER, "ice_servers": relay}})).await;
    assert_eq!(client.json().await, json!({"type": "webrtc", "value": {"type": "answer", "sdp": ANSWER}}));
    assert_eq!(client.json().await["type"], "webrtc/candidate");
    // The backend is given the offer and nothing of the caller's servers:
    // the trait has no place for one (a caller's TURN server is a relay).
    assert_eq!(publisher.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn candidates_go_both_ways_to_the_publishers_session() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::slow(Ok(ANSWER.into()), Duration::from_millis(300));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    // The page trickles candidates as soon as its offer is made, before the answer.
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    client.send(json!({"type": "webrtc/candidate", "value": CANDIDATE})).await;
    assert!(publisher.patched.lock().unwrap().is_empty(), "nothing before the session exists");
    assert_eq!(client.json().await["type"], "webrtc/answer");
    client.send(json!({"type": "webrtc/candidate", "value": format!("{CANDIDATE}y")})).await;
    assert!(eventually(Duration::from_secs(2), || publisher.patched.lock().unwrap().len() == 2).await);
    let fragment = |line: String| (PUBLISHER_RESOURCE.to_owned(), format!("a={line}\r\n"));
    assert_eq!(
        publisher.patched.lock().unwrap().clone(),
        vec![fragment(CANDIDATE.into()), fragment(format!("{CANDIDATE}y"))],
        "as PATCH bodies, in order, to the publisher's own session"
    );
    assert!(untouched(&viewers), "and none to the viewers' sessions");
}

#[tokio::test]
async fn the_publisher_outlives_its_socket_unless_its_answer_was_never_sent() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    assert_eq!(client.json().await["type"], "webrtc/answer");
    client.ws.close(None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(publisher.closed.lock().unwrap().is_empty(), "go2rtc's producer ends with its connection, not its socket");
    // A socket gone before its answer: nobody could use the session, which
    // is ended at once, through the publisher backend and not the viewers'.
    let slow = FakePublisher::slow(Ok(ANSWER.into()), Duration::from_millis(200));
    let server = serve(state(&viewers, &slow), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    drop(client);
    assert!(
        eventually(Duration::from_secs(3), || slow.closed.lock().unwrap().as_slice()
            == [PUBLISHER_RESOURCE.to_owned()])
        .await
    );
    assert!(viewers.closed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_publishers_failures_are_said_in_go2rtcs_error_form_and_keep_the_socket() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let cases = [
        (PublishError::BadOffer("no ice-ufrag".into()), "webrtc/offer: bad offer: no ice-ufrag"),
        (PublishError::NoUsableTrack("no valid tracks found".into()), "webrtc/offer: no valid tracks found"),
        (PublishError::AlreadyPublishing, "webrtc/offer: stream already has a publisher"),
        (PublishError::Busy, "webrtc/offer: too many publishers"),
        (PublishError::Unsupported("not yet".into()), "webrtc/offer: not yet"),
        (PublishError::Internal("boom".into()), "webrtc/offer: internal error: boom"),
    ];
    for (error, said) in cases {
        let publisher = FakePublisher::new(Err(error));
        let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
        let mut client = open_ok(server.addr, "?dst=cam").await;
        client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
        assert_eq!(error_of(&client.json().await), said);
        // The socket stays and may offer again.
        client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
        assert_eq!(error_of(&client.json().await), said);
    }
    // A dialect 2 failure is said as `webrtc`.
    let publisher = FakePublisher::new(Err(PublishError::AlreadyPublishing));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    client.send(json!({"type": "webrtc", "value": {"type": "offer", "sdp": OFFER}})).await;
    assert_eq!(error_of(&client.json().await), "webrtc: stream already has a publisher");
}

#[tokio::test]
async fn dst_must_name_an_existing_stream_and_src_wins_when_both_are_given() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    // go2rtc's `streams.Get`: a publisher never creates a stream here.
    for query in ["?dst=nope", "?dst=", "?dst=rtsp://10.0.0.1/live"] {
        let mut client = open_ok(server.addr, query).await;
        client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
        assert_eq!(error_of(&client.json().await), "webrtc/offer: stream not found", "{query}");
    }
    assert!(publisher.seen.lock().unwrap().is_empty());
    // `src` is read first, as go2rtc does: the socket is a viewer's.
    let mut client = open_ok(server.addr, "?src=cam&dst=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    assert_eq!(client.json().await["type"], "webrtc/answer");
    assert!(publisher.seen.lock().unwrap().is_empty());
    assert_eq!(viewers.seen.lock().unwrap().len(), 1);
    // An empty `src` is no `src`.
    let mut client = open_ok(server.addr, "?src=&dst=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    assert_eq!(client.json().await["type"], "webrtc/answer");
    assert_eq!(publisher.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_server_without_a_publisher_backend_says_so() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let server = serve(base(&viewers), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    assert_eq!(error_of(&client.json().await), "webrtc/offer: publishing is not enabled");
    assert!(untouched(&viewers));
}

#[tokio::test]
async fn a_dst_socket_never_subscribes_and_a_src_socket_never_publishes() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    for kind in ["mse", "mjpeg", "hls", "mp4"] {
        client.send(json!({"type": kind, "value": "avc1.640029"})).await;
        let reply = client.json().await;
        assert!(error_of(&reply).starts_with(kind), "{kind}: {reply}");
        assert!(error_of(&reply).contains("not found"), "{kind}: no stream is read from a dst socket: {reply}");
    }
    assert_eq!(client.next(Duration::from_millis(200)).await, Next::Nothing, "and no media follows");
    // A viewer socket whose offer only sends is answered by the viewer
    // backend, which refuses it: the socket reads it as a viewer's error.
    let refusing = FakeAnswerer::new(Err(AnswerError::BadOffer("the offer only sends".into())));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&refusing, &publisher), ServeLimits::default()).await;
    let mut viewer = open_ok(server.addr, "?src=cam").await;
    let sendonly = format!("{OFFER}m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=sendonly\r\n");
    viewer.send(json!({"type": "webrtc/offer", "value": sendonly})).await;
    assert_eq!(error_of(&viewer.json().await), "webrtc/offer: bad offer: the offer only sends");
    assert!(publisher.seen.lock().unwrap().is_empty(), "a src socket's offer is never a publisher's");
}

#[tokio::test]
async fn a_publishers_socket_is_bounded_like_every_socket() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let limits = WsLimits {
        max_offers: 2,
        idle_timeout: Duration::from_millis(500),
        max_sockets_per_ip: 2,
        ..WsLimits::default()
    };
    let server = serve(state(&viewers, &publisher).with_ws_limits(limits), ServeLimits::default()).await;
    // Offers one socket may make, then the answer says so.
    let mut client = open_ok(server.addr, "?dst=cam").await;
    for _ in 0..2 {
        client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
        assert_eq!(client.json().await["type"], "webrtc/answer");
        assert_eq!(client.json().await["type"], "webrtc/candidate");
    }
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    assert_eq!(error_of(&client.json().await), "webrtc/offer: too many offers on one socket");
    assert_eq!(publisher.seen.lock().unwrap().len(), 2);
    // A socket that never sends an offer is closed once it has been silent.
    let mut silent = open_ok(server.addr, "?dst=cam").await;
    assert_eq!(silent.closed().await, (1000, "idle".to_owned()));
}

#[tokio::test]
async fn a_publishers_sockets_count_against_the_address_like_a_viewers() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let limits = WsLimits { max_sockets_per_ip: 2, ..WsLimits::default() };
    let server = serve(state(&viewers, &publisher).with_ws_limits(limits), ServeLimits::default()).await;
    let _viewer = open_ok(server.addr, "?src=cam").await;
    let _publisher = open_ok(server.addr, "?dst=cam").await;
    let auth = basic(USER, PASS);
    let handshake = common::ws::Handshake { authorization: Some(&auth), ..Default::default() };
    assert_eq!(open(server.addr, "?dst=cam", handshake).await.err(), Some(503), "one count for both roles");
}

#[tokio::test]
async fn the_handshake_of_a_dst_socket_is_authenticated_and_its_origin_checked() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    assert_eq!(open(server.addr, "?dst=cam", Default::default()).await.err(), Some(401));
    let query = format!("?dst=cam&token={TOKEN}");
    assert_eq!(open(server.addr, &query, Default::default()).await.err(), Some(401), "no credential in the URL");
    let auth = basic(USER, PASS);
    let from =
        common::ws::Handshake { authorization: Some(&auth), origin: Some("http://evil.example"), ..Default::default() };
    assert_eq!(open(server.addr, "?dst=cam", from).await.err(), Some(403), "a page of another host may not publish");
}

#[tokio::test]
async fn the_servers_stop_closes_a_publishers_socket() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    let publisher = FakePublisher::new(Ok(ANSWER.into()));
    let server = serve(state(&viewers, &publisher), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?dst=cam").await;
    server.cancel.cancel();
    assert_eq!(client.closed().await.0, 1001);
}
