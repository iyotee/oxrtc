//! MediaMTX's WebRTC URL layout (F11 WHIPR3, `api.mediamtx_routes`):
//! `/<name>/whip` and `/<name>/whep` with their session resources, the player
//! and publish pages, the redirect, the reserved names and the wording of
//! MediaMTX 1.21.3 (`{"status":"error","error":"..."}`, measured on the
//! reference binary by `mediamtx_reference`, which is ignored without it).
//! The backends are fakes: the engine's own proof is `apps/oxrtc`'s.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
#[path = "mediamtx_paths/deep.rs"]
mod deep;
#[path = "mediamtx_paths/go2rtc_whip.rs"]
mod go2rtc_whip;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::IceRestart;
use oxrtc_api::{AnswerError, Answered, ApiState, PublishError, PublishVia, PublisherAnswerer, ResourceError};
use oxrtc_core::{BoxFuture, Codec, Stream};
use serde_json::json;

const ANSWER: &str = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n";
const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\n";
const SDP: (header::HeaderName, &[u8]) = (header::CONTENT_TYPE, b"application/sdp");
const FRAGMENT: (header::HeaderName, &[u8]) = (header::CONTENT_TYPE, b"application/trickle-ice-sdpfrag");

/// One offer as the publisher backend was given it: stream, SDP, agent, route.
type Seen = (String, String, Option<String>, PublishVia);

/// A publisher backend that records what it is given.
struct FakePublisher {
    result: Result<String, PublishError>,
    seen: Mutex<Vec<Seen>>,
    patched: Mutex<Vec<(String, String)>>,
    closed: Mutex<Vec<String>>,
}

impl FakePublisher {
    fn new(result: Result<String, PublishError>) -> Arc<Self> {
        Arc::new(Self { result, seen: Mutex::default(), patched: Mutex::default(), closed: Mutex::default() })
    }
}

impl PublisherAnswerer for FakePublisher {
    fn accept(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        _remote: Option<SocketAddr>,
        user_agent: Option<String>,
        via: PublishVia,
    ) -> BoxFuture<'static, Result<Answered, PublishError>> {
        self.seen.lock().unwrap().push((stream.name().to_owned(), offer_sdp, user_agent, via));
        let result = self.result.clone();
        Box::pin(async move { result.map(|sdp| Answered { sdp, resource: RESOURCE.into(), mic: None }) })
    }

    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>> {
        self.patched.lock().unwrap().push((resource.clone(), fragment));
        Box::pin(async move { if resource == RESOURCE { Ok(None) } else { Err(ResourceError::NotFound) } })
    }

    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>> {
        self.closed.lock().unwrap().push(resource.clone());
        Box::pin(async move { if resource == RESOURCE { Ok(()) } else { Err(ResourceError::NotFound) } })
    }
}

fn api(viewers: &Arc<FakeAnswerer>, publisher: &Arc<FakePublisher>) -> Api {
    let (viewers, publisher) = (viewers.clone(), publisher.clone());
    let api = Api::build(move |s: ApiState| s.with_webrtc(viewers).with_publisher(publisher));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    api
}

fn fakes() -> (Arc<FakeAnswerer>, Arc<FakePublisher>) {
    (FakeAnswerer::new(Ok(ANSWER.into())), FakePublisher::new(Ok(ANSWER.into())))
}

async fn post(api: &Api, uri: &str, headers: &[(header::HeaderName, &[u8])], body: &str) -> Reply {
    api.send_with(Method::POST, uri, body.as_bytes().to_vec(), Some(&basic(USER, PASS)), headers).await
}

fn failed(reply: &Reply, status: StatusCode, message: &str) {
    assert_eq!(reply.status, status, "{}", reply.text());
    assert_eq!(reply.content_type(), "application/json; charset=utf-8");
    assert_eq!(reply.json(), json!({"status": "error", "error": message}));
}

#[tokio::test]
async fn a_whep_offer_is_answered_201_with_the_resource_under_the_layouts_name() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let reply = post(&api, "/cam/whep", &[SDP, (header::USER_AGENT, b"WHEPClient/1")], OFFER).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!(reply.text(), ANSWER);
    assert_eq!(reply.content_type(), "application/sdp");
    assert_eq!(reply.headers[header::ETAG], "*");
    assert_eq!(reply.headers[header::LOCATION], format!("/cam/whep/{RESOURCE}").as_str());
    assert_eq!(reply.headers["accept-patch"], "application/trickle-ice-sdpfrag");
    let seen = viewers.seen.lock().unwrap();
    assert_eq!((seen[0].0.as_str(), seen[0].1.as_str()), ("cam", OFFER));
    assert_eq!(viewers.agents.lock().unwrap()[0].as_deref(), Some("WHEPClient/1"));
    assert!(publisher.seen.lock().unwrap().is_empty(), "a viewer's offer never reaches the publisher backend");
}

#[tokio::test]
async fn a_whip_offer_goes_to_the_publisher_backend_over_http() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let reply = post(&api, "/cam/whip", &[SDP, (header::USER_AGENT, b"OBS-Studio/32")], OFFER).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!(reply.text(), ANSWER);
    assert_eq!(reply.headers[header::LOCATION], format!("/cam/whip/{RESOURCE}").as_str());
    assert_eq!(reply.headers[header::ETAG], "*");
    assert_eq!(reply.headers["accept-patch"], "application/trickle-ice-sdpfrag");
    let seen = publisher.seen.lock().unwrap();
    assert_eq!(seen[0], ("cam".into(), OFFER.into(), Some("OBS-Studio/32".into()), PublishVia::Http));
    assert!(viewers.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_content_type_is_application_sdp_with_or_without_parameters() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    for path in ["/cam/whip", "/cam/whep"] {
        for kind in [&b"text/plain"[..], b"application/json", b""] {
            let reply = post(&api, path, &[(header::CONTENT_TYPE, kind)], OFFER).await;
            failed(&reply, StatusCode::BAD_REQUEST, "invalid Content-Type");
        }
        let reply = post(&api, path, &[], OFFER).await;
        failed(&reply, StatusCode::BAD_REQUEST, "invalid Content-Type");
        for kind in [&b"application/sdp; charset=utf-8"[..], b"Application/SDP"] {
            let reply = post(&api, path, &[(header::CONTENT_TYPE, kind)], OFFER).await;
            assert_eq!(reply.status, StatusCode::CREATED, "{path} {kind:?}");
        }
    }
}

#[tokio::test]
async fn a_whep_offer_that_cannot_be_answered_says_why_in_the_layouts_json() {
    let (_, publisher) = fakes();
    for (error, status, message) in [
        (
            AnswerError::BadOffer("sdp: syntax error at pos 1".into()),
            StatusCode::BAD_REQUEST,
            "bad offer: sdp: syntax error at pos 1",
        ),
        (AnswerError::Busy, StatusCode::SERVICE_UNAVAILABLE, "too many sessions"),
        (AnswerError::Unavailable("no source".into()), StatusCode::INTERNAL_SERVER_ERROR, "streams: no source"),
    ] {
        let api = api(&FakeAnswerer::new(Err(error)), &publisher);
        let reply = post(&api, "/cam/whep", &[SDP], OFFER).await;
        failed(&reply, status, message);
        if status == StatusCode::SERVICE_UNAVAILABLE {
            assert_eq!(reply.headers[header::RETRY_AFTER], "1");
        }
    }
}

#[tokio::test]
async fn a_whip_offer_that_cannot_be_taken_is_answered_with_the_statuses_of_publishing() {
    let viewers = FakeAnswerer::new(Ok(ANSWER.into()));
    for (error, status, message) in [
        (
            PublishError::BadOffer("sdp: syntax error at pos 1".into()),
            StatusCode::BAD_REQUEST,
            "sdp: syntax error at pos 1",
        ),
        (
            PublishError::NoUsableTrack("no valid tracks found".into()),
            StatusCode::NOT_ACCEPTABLE,
            "no valid tracks found",
        ),
        (PublishError::AlreadyPublishing, StatusCode::CONFLICT, "stream already has a publisher"),
        (PublishError::Busy, StatusCode::SERVICE_UNAVAILABLE, "too many publishers"),
        (
            PublishError::Unsupported("publishing is not supported".into()),
            StatusCode::NOT_IMPLEMENTED,
            "publishing is not supported",
        ),
    ] {
        let api = api(&viewers, &FakePublisher::new(Err(error)));
        let reply = post(&api, "/cam/whip", &[SDP], OFFER).await;
        failed(&reply, status, message);
    }
}

#[tokio::test]
async fn an_endpoint_whose_backend_is_not_wired_answers_501() {
    let api = Api::build(|s| s);
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    failed(&post(&api, "/cam/whep", &[SDP], OFFER).await, StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled");
    failed(&post(&api, "/cam/whip", &[SDP], OFFER).await, StatusCode::NOT_IMPLEMENTED, "publishing is not enabled");
}

#[tokio::test]
async fn an_unknown_stream_is_404_and_no_backend_is_asked() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    for path in ["/nobody/whip", "/nobody/whep"] {
        failed(&post(&api, path, &[SDP], OFFER).await, StatusCode::NOT_FOUND, "stream not found");
    }
    assert!(viewers.seen.lock().unwrap().is_empty() && publisher.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn options_says_what_the_endpoint_takes_and_other_methods_are_405() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    for path in ["/cam/whip", "/cam/whep"] {
        let reply = api.send(Method::OPTIONS, path, vec![], Some(&basic(USER, PASS))).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{path}");
        assert_eq!(reply.headers["accept-post"], "application/sdp");
        assert!(reply.body.is_empty());
        for method in [Method::GET, Method::PUT, Method::HEAD, Method::DELETE, Method::PATCH] {
            let reply = api.send(method.clone(), path, vec![], Some(&basic(USER, PASS))).await;
            assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
            if method != Method::HEAD {
                failed(&reply, StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            }
            assert_eq!(reply.headers[header::ALLOW], "OPTIONS, POST");
        }
    }
    // The credential first, then the stream.
    let reply = api.send(Method::OPTIONS, "/cam/whip", vec![], None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let reply = api.send(Method::OPTIONS, "/nobody/whip", vec![], Some(&basic(USER, PASS))).await;
    failed(&reply, StatusCode::NOT_FOUND, "stream not found");
}

#[tokio::test]
async fn a_session_resource_takes_a_trickle_patch_and_a_delete_of_its_own_kind() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let auth = basic(USER, PASS);
    for (kind, id) in [("whip", RESOURCE), ("whep", RESOURCE)] {
        let uri = format!("/cam/{kind}/{id}");
        let reply = api.send_with(Method::PATCH, &uri, b"a=candidate:1".to_vec(), Some(&auth), &[FRAGMENT]).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{kind}");
        let reply = api.send(Method::DELETE, &uri, vec![], Some(&auth)).await;
        assert_eq!(reply.status, StatusCode::OK, "{kind}");
    }
    assert_eq!(publisher.patched.lock().unwrap()[0], (RESOURCE.into(), "a=candidate:1".into()));
    assert_eq!(publisher.closed.lock().unwrap().as_slice(), [RESOURCE]);
    assert_eq!(viewers.patched.lock().unwrap()[0], (RESOURCE.into(), "a=candidate:1".into()));
    assert_eq!(viewers.closed.lock().unwrap().as_slice(), [RESOURCE]);
}

#[tokio::test]
async fn a_resource_that_is_not_there_or_not_an_id_is_refused_in_the_layouts_words() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let auth = basic(USER, PASS);
    let unknown = "ffffffffffffffffffffffffffffffff";
    for kind in ["whip", "whep"] {
        let reply = api.send(Method::DELETE, &format!("/cam/{kind}/{unknown}"), vec![], Some(&auth)).await;
        failed(&reply, StatusCode::NOT_FOUND, "session not found");
        let uri = format!("/cam/{kind}/{unknown}");
        let reply = api.send_with(Method::PATCH, &uri, b"x".to_vec(), Some(&auth), &[FRAGMENT]).await;
        failed(&reply, StatusCode::NOT_FOUND, "session not found");
        for bad in ["xx", "0123", "0123456789abcdef0123456789abcdef0", "0123456789abcdef0123456789abcdeg"] {
            let reply = api.send(Method::DELETE, &format!("/cam/{kind}/{bad}"), vec![], Some(&auth)).await;
            failed(&reply, StatusCode::BAD_REQUEST, "invalid secret");
        }
        let uri = format!("/cam/{kind}/{RESOURCE}");
        let reply = api.send_with(Method::PATCH, &uri, b"x".to_vec(), Some(&auth), &[SDP]).await;
        assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let reply = api.send(Method::GET, &uri, vec![], Some(&auth)).await;
        assert_eq!(
            (reply.status, reply.text().as_str()),
            (StatusCode::NOT_FOUND, "not found"),
            "MediaMTX's 404 for a method there"
        );
    }
}

#[tokio::test]
async fn the_same_session_is_reached_by_either_spelling() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let auth = basic(USER, PASS);
    let reply = post(&api, "/api/webrtc?src=cam", &[SDP], OFFER).await;
    let location = reply.headers[header::LOCATION].to_str().unwrap().to_owned();
    assert_eq!(location, format!("/api/webrtc/{RESOURCE}"));
    let reply = api.send(Method::DELETE, &format!("/cam/whep/{RESOURCE}"), vec![], Some(&auth)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(viewers.closed.lock().unwrap().as_slice(), [RESOURCE]);
}

#[tokio::test]
async fn a_credential_is_required_and_never_read_from_the_query() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let query = format!("?user={USER}&pass={PASS}&token={TOKEN}");
    for (method, path) in [
        (Method::POST, format!("/cam/whep{query}")),
        (Method::POST, format!("/cam/whip{query}")),
        (Method::GET, format!("/cam/publish{query}")),
        (Method::GET, format!("/cam/{query}")),
        (Method::GET, format!("/cam{query}")),
        (Method::DELETE, format!("/cam/whip/{RESOURCE}{query}")),
    ] {
        let reply = api.send_with(method.clone(), &path, OFFER.into(), None, &[SDP]).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    assert!(viewers.seen.lock().unwrap().is_empty() && publisher.seen.lock().unwrap().is_empty());
    let bearer = format!("Bearer {TOKEN}");
    let reply = api.send_with(Method::POST, "/cam/whep", OFFER.into(), Some(&bearer), &[SDP]).await;
    assert_eq!(reply.status, StatusCode::CREATED, "OBS sends the token as a Bearer");
}

#[tokio::test]
async fn an_offer_over_the_body_limit_is_413() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let big = "a=x\r\n".repeat(20_000);
    let reply = post(&api, "/cam/whip", &[SDP], &big).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(publisher.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_layout_can_be_turned_off() {
    let (viewers, publisher) = fakes();
    let (v, p) = (viewers.clone(), publisher.clone());
    let api = Api::build(move |s: ApiState| s.with_webrtc(v).with_publisher(p).with_mediamtx_routes(false));
    api.factory.add("cam1", Script::video(Codec::H264, 0));
    api.hub.upsert("cam", &["fake:cam1"]).unwrap();
    for (method, path) in
        [(Method::POST, "/cam/whep"), (Method::POST, "/cam/whip"), (Method::GET, "/cam/"), (Method::GET, "/cam")]
    {
        let reply = api.send_with(method.clone(), path, OFFER.into(), Some(&basic(USER, PASS)), &[SDP]).await;
        assert_eq!((reply.status, reply.text().as_str()), (StatusCode::NOT_FOUND, "not found"), "{method} {path}");
    }
    // The API's own route is untouched.
    assert_eq!(post(&api, "/api/webrtc?src=cam", &[SDP], OFFER).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn the_first_segment_of_another_route_is_never_a_stream() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    for name in
        ["api", "ui", "stream", "streams", "static", "v3", "index.html", "stream.html", "login.html", "favicon.ico"]
    {
        // A stream by that name exists: the route still is not its own.
        api.hub.upsert(name, &["fake:cam1"]).unwrap();
        for path in [format!("/{name}/whip"), format!("/{name}/whep")] {
            let reply = post(&api, &path, &[SDP], OFFER).await;
            assert!(
                reply.status == StatusCode::NOT_FOUND || reply.status == StatusCode::METHOD_NOT_ALLOWED,
                "POST {path}: {} {}",
                reply.status,
                reply.text()
            );
            assert!(!reply.text().contains("status"), "{path}: not the layout's JSON");
        }
        assert!(viewers.seen.lock().unwrap().is_empty() && publisher.seen.lock().unwrap().is_empty(), "{name}");
    }
    // The pages of the interface and the login page's files are what they were.
    let auth = basic(USER, PASS);
    for page in ["/index.html", "/stream.html", "/ui/style.css"] {
        let reply = api.send(Method::GET, page, vec![], Some(&auth)).await;
        assert_eq!(reply.status, StatusCode::OK, "{page}");
        assert!(!reply.text().contains("oxrtc-query"), "{page} is served as it is");
    }
    assert_eq!(api.send(Method::GET, "/login.html", vec![], None).await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_player_and_the_publish_pages_name_the_root_and_their_stream() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let auth = basic(USER, PASS);
    for (path, query, link, title) in [
        ("/cam/", "src=cam", "href=\"cam/#main\"", "Player"),
        ("/cam/publish", "dst=cam", "href=\"cam/publish#main\"", "Publish"),
    ] {
        let reply = api.send(Method::GET, path, vec![], Some(&auth)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.content_type(), "text/html; charset=utf-8");
        let html = reply.text();
        assert!(html.contains("<base href=\"../\">"), "{path}");
        assert!(html.contains(&format!("<meta name=\"oxrtc-query\" content=\"{query}\">")), "{path}");
        assert!(html.contains(link), "{path}: the skip link stays on the page");
        assert!(html.contains(title), "{path}");
        assert!(html.contains("src=\"ui/common.js\""), "{path}: relative to the base, not under /cam/");
        let policy = reply.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(policy.contains("base-uri 'self'") && !policy.contains("base-uri 'none'"), "{policy}");
        assert!(policy.contains("script-src 'self'") && policy.contains("object-src 'none'"), "{policy}");
        assert_eq!(reply.headers[header::CACHE_CONTROL], "no-cache");
        assert_eq!(reply.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        let tag = reply.headers[header::ETAG].to_str().unwrap().to_owned();
        let again =
            api.send_with(Method::GET, path, vec![], Some(&auth), &[(header::IF_NONE_MATCH, tag.as_bytes())]).await;
        assert_eq!(again.status, StatusCode::NOT_MODIFIED, "{path}");
        let head = api.send(Method::HEAD, path, vec![], Some(&auth)).await;
        assert_eq!((head.status, head.body.len()), (StatusCode::OK, 0), "HEAD {path} is a GET with no body");
    }
    // Only the publish page may capture.
    let publish = api.send(Method::GET, "/cam/publish", vec![], Some(&auth)).await;
    assert!(publish.headers["permissions-policy"].to_str().unwrap().contains("camera=(self)"));
    let player = api.send(Method::GET, "/cam/", vec![], Some(&auth)).await;
    assert!(player.headers["permissions-policy"].to_str().unwrap().contains("camera=()"));
    // The same bytes as the page of the root, but for the three additions.
    let root = api.send(Method::GET, "/stream.html", vec![], Some(&auth)).await.text();
    assert!(player.text().contains("<title>Player - oxrtc</title>") && root.contains("<title>Player - oxrtc</title>"));
}

#[tokio::test]
async fn a_name_with_no_stream_has_no_page_and_a_bare_name_is_redirected_with_its_query() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let auth = basic(USER, PASS);
    for path in ["/nobody/", "/nobody/publish", "/nobody"] {
        let reply = api.send(Method::GET, path, vec![], Some(&auth)).await;
        assert_eq!((reply.status, reply.text().as_str()), (StatusCode::NOT_FOUND, "stream not found"), "{path}");
    }
    let reply = api.send(Method::GET, "/cam", vec![], Some(&auth)).await;
    assert_eq!(reply.status, StatusCode::FOUND);
    assert_eq!(reply.headers[header::LOCATION], "/cam/");
    let reply = api.send(Method::GET, "/cam?x=1&y=2", vec![], Some(&auth)).await;
    assert_eq!(reply.headers[header::LOCATION], "/cam/?x=1&y=2");
    let reply = api
        .send_with(
            Method::GET,
            "/cam",
            vec![],
            Some(&auth),
            &[(header::HeaderName::from_static("x-forwarded-prefix"), b"/oxrtc")],
        )
        .await;
    assert_eq!(reply.headers[header::LOCATION], "/oxrtc/cam/", "behind a proxy that serves it under a prefix");
    // A path that is not a name.
    let reply = api.send(Method::GET, "/a%20b/", vec![], Some(&auth)).await;
    assert_eq!((reply.status, reply.text().as_str()), (StatusCode::NOT_FOUND, "not found"));
}

#[tokio::test]
async fn a_browser_with_no_credential_is_sent_to_the_login_page_of_the_root() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let navigation =
        [(header::HeaderName::from_static("sec-fetch-mode"), &b"navigate"[..]), (header::ACCEPT, b"text/html")];
    let reply = api.send_with(Method::GET, "/cam/publish", vec![], None, &navigation).await;
    let shown = reply.text();
    assert!(shown.contains("../login.html?next=cam%2Fpublish"), "{} {shown}", reply.status);
    let reply = api.send_with(Method::GET, "/cam/?mode=mse", vec![], None, &navigation).await;
    assert!(reply.text().contains("../login.html?next=cam%2F%3Fmode%3Dmse"), "{}", reply.text());
    // A route that is not a page of the layout is a 401, as ever.
    let reply = api.send_with(Method::GET, "/cam/whip", vec![], None, &navigation).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(!reply.text().contains("login.html"));
}
