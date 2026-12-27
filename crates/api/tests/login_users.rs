//! The web login for several principals (F20H3): a viewer of one stream, an
//! operator and an administrator log in with their own credential, and the
//! session they hold is asked what each of them may do. The users are a real
//! engine of `oxrtc-auth`, built from the text of a configuration file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use common::*;
use futures_util::future::BoxFuture;
use oxrtc_api::{ApiState, Auth, LoginLimits};
use oxrtc_auth::engine::Engine;
use oxrtc_core::auth::{AuthRequest, Authorizer, Challenge, Denied, Grant, Protocol};
use tower::ServiceExt;

const FILE: &str = "
auth:
  users:
    - {user: viewer, pass: viewpw, permissions: [{action: read, path: cam1}]}
    - {user: operator, pass: operatorpw, permissions: [{action: read, path: 'cam*'}, {action: streams, path: 'cam*'}]}
    - {user: admin, pass: adminpw, permissions: [{action: api}, {action: read}, {action: streams}, {action: config}]}
    - {user: nothing, pass: nopw}
    - {user: shadow, pass: shadowpw, ips: [192.0.2.0/24], permissions: [{action: api}]}
";

struct Sent {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Sent {
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {} {}", self.status, self.body))
    }

    fn session(&self) -> String {
        let set = self.headers.get(header::SET_COOKIE).unwrap_or_else(|| panic!("no cookie: {}", self.status));
        set.to_str().unwrap().split(';').next().unwrap().to_owned()
    }
}

fn engine() -> Arc<Engine> {
    let built = oxrtc_auth::assemble::from_text(FILE, None).expect("the users");
    Arc::new(Engine::new(built.users, oxrtc_auth::Verifier::standard(), oxrtc_auth::Options::default()))
}

fn router_over(authorizer: Arc<dyn Authorizer>, limits: LoginLimits) -> Router {
    let factory = Arc::new(FakeFactory::default());
    for name in ["cam1", "cam2", "lobby", "cam9", "lobby2"] {
        factory.add(name, Script::video(oxrtc_core::Codec::H264, 0));
    }
    let hub = hub(factory);
    for name in ["cam1", "cam2", "lobby"] {
        hub.upsert(name, &[format!("fake:{name}").as_str()]).unwrap();
    }
    oxrtc_api::router(ApiState::new(hub, "1.2.3-test", Auth::users(authorizer)).with_login_limits(limits))
}

fn router() -> Router {
    router_over(engine(), LoginLimits::default())
}

async fn send(router: &Router, method: Method, uri: &str, headers: &[(&str, &str)], body: &str, peer: &str) -> Sent {
    let mut request = Request::builder().method(method).uri(uri).header(header::HOST, "127.0.0.1:1984");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::from(body.to_owned())).unwrap();
    request.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    let response = router.clone().oneshot(request).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Sent { status, headers, body: String::from_utf8_lossy(&body).into_owned() }
}

const PAGE: (&str, &str) = ("sec-fetch-site", "same-origin");
const JSON: (&str, &str) = ("content-type", "application/json");
const HERE: &str = "10.0.0.5:4000";

async fn login(router: &Router, user: &str, pass: &str, peer: &str) -> Sent {
    let body = serde_json::json!({ "username": user, "password": pass }).to_string();
    send(router, Method::POST, "/api/login", &[PAGE, JSON], &body, peer).await
}

async fn get(router: &Router, uri: &str, cookie: &str) -> Sent {
    send(router, Method::GET, uri, &[("cookie", cookie), PAGE], "", HERE).await
}

async fn put_with(router: &Router, uri: &str, cookie: &str) -> Sent {
    send(router, Method::PUT, uri, &[("cookie", cookie), PAGE], "", HERE).await
}

fn basic(user: &str, pass: &str) -> String {
    use base64::Engine as _;
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")))
}

fn names(sent: &Sent) -> Vec<String> {
    sent.json().as_object().unwrap().keys().cloned().collect()
}

#[tokio::test]
async fn any_principal_logs_in_and_the_login_page_says_which_forms_the_users_take() {
    let api = router();
    let status = send(&api, Method::GET, "/api/login", &[PAGE], "", HERE).await;
    assert_eq!(status.json()["methods"], serde_json::json!(["password"]));
    assert_eq!(status.json()["session"], false);
    // A viewer of one stream, a principal with no permission at all and an administrator.
    for (user, pass) in [("viewer", "viewpw"), ("nothing", "nopw"), ("admin", "adminpw")] {
        assert_eq!(login(&api, user, pass, HERE).await.status, StatusCode::NO_CONTENT, "{user}");
    }
    let viewer = login(&api, "viewer", "viewpw", HERE).await.session();
    let who = get(&api, "/api/login", &viewer).await.json();
    assert_eq!((who["session"].clone(), who["user"].clone()), (true.into(), "viewer".into()));
    assert_eq!(who["actions"], serde_json::json!(["read"]));
    assert!(who["expires"].is_null());
    let answer = get(&api, "/api/auth/whoami", &viewer).await;
    assert_eq!((answer.status, answer.json()["user"].clone()), (StatusCode::OK, "viewer".into()));
}

#[tokio::test]
async fn a_wrong_password_an_unknown_name_and_an_address_out_of_the_list_are_one_refusal() {
    let api = router();
    for (user, pass, peer) in
        [("viewer", "nope", HERE), ("ghost", "viewpw", HERE), ("shadow", "shadowpw", HERE), ("", "", HERE)]
    {
        let sent = login(&api, user, pass, peer).await;
        assert_eq!((sent.status, sent.body.as_str()), (StatusCode::UNAUTHORIZED, "wrong credential"), "{user}");
        assert!(sent.headers.get(header::SET_COOKIE).is_none());
    }
    // From inside its network the same user is let in.
    assert_eq!(login(&api, "shadow", "shadowpw", "192.0.2.7:4000").await.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_viewer_sees_only_its_stream_and_is_refused_the_rest_with_403() {
    let api = router();
    let cookie = login(&api, "viewer", "viewpw", HERE).await.session();
    assert_eq!(names(&get(&api, "/api/streams", &cookie).await), ["cam1"]);
    assert_eq!(get(&api, "/api/streams?src=cam1", &cookie).await.status, StatusCode::OK);
    for uri in ["/api/streams?src=cam2", "/api/streams?src=lobby", "/api/log", "/api/config"] {
        assert_eq!(get(&api, uri, &cookie).await.status, StatusCode::FORBIDDEN, "{uri}");
    }
    // The add form: a change of a stream the viewer has no rule for.
    let add =
        send(&api, Method::PUT, "/api/streams?name=new&src=rtsp://x/y", &[("cookie", &cookie), PAGE], "", HERE).await;
    assert_eq!(add.status, StatusCode::FORBIDDEN);
    assert!(add.body.contains("forbidden"), "{}", add.body);
    // The page itself and whoami need only a grant.
    assert_eq!(get(&api, "/stream.html", &cookie).await.status, StatusCode::OK);
}

#[tokio::test]
async fn an_operator_adds_a_stream_and_an_administrator_reads_everything() {
    let api = router();
    let operator = login(&api, "operator", "operatorpw", HERE).await.session();
    assert_eq!(names(&get(&api, "/api/streams", &operator).await), ["cam1", "cam2"]);
    let put = |uri: &'static str| put_with(&api, uri, &operator);
    // Past the gate: the stream is made (whether the answer is 200 or 501 depends
    // on a configuration file to write it to, which this router has not).
    let made = put("/api/streams?name=cam9&src=fake:cam9").await.status;
    assert!(matches!(made, StatusCode::OK | StatusCode::NOT_IMPLEMENTED), "{made}");
    assert_eq!(put("/api/streams?name=lobby2&src=fake:lobby2").await.status, StatusCode::FORBIDDEN);
    let admin = login(&api, "admin", "adminpw", HERE).await.session();
    let all = names(&get(&api, "/api/streams", &admin).await);
    assert!(all.contains(&"lobby".to_owned()) && all.contains(&"cam9".to_owned()), "{all:?}");
    assert!(!all.contains(&"lobby2".to_owned()), "the refused change made nothing");
    // Past the gate (the log ring is not wired in this router).
    assert_ne!(get(&api, "/api/log", &admin).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_program_sends_its_own_credential_and_is_asked_what_it_may_do() {
    let api = router();
    let as_viewer = basic("viewer", "viewpw");
    let ask = |uri: &'static str, who: String| {
        let api = api.clone();
        async move { send(&api, Method::GET, uri, &[("authorization", &who)], "", HERE).await }
    };
    assert_eq!(names(&ask("/api/streams", as_viewer.clone()).await), ["cam1"]);
    // A credential that does not allow it is a 401 (the contract), not a 403.
    let denied = ask("/api/streams?src=cam2", as_viewer).await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    assert_eq!(ask("/api/streams", basic("viewer", "wrong")).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(ask("/api/auth/whoami", basic("admin", "adminpw")).await.json()["user"], "admin");
    // Nothing sent: asked for, with the challenge of the users' kind.
    let none = send(&api, Method::GET, "/api/streams", &[], "", HERE).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    assert_eq!(none.headers.get(header::WWW_AUTHENTICATE).unwrap(), "Basic realm=\"oxrtc\"");
}

#[tokio::test]
async fn failed_logins_are_counted_by_address_and_the_sixth_is_429() {
    let api = router();
    for _ in 0..5 {
        assert_eq!(login(&api, "viewer", "bad", "10.9.9.9:1").await.status, StatusCode::UNAUTHORIZED);
    }
    let sixth = login(&api, "viewer", "viewpw", "10.9.9.9:1").await;
    assert_eq!(sixth.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(sixth.headers.contains_key(header::RETRY_AFTER));
    assert_eq!(login(&api, "viewer", "viewpw", "10.9.9.8:1").await.status, StatusCode::NO_CONTENT, "another address");
}

/// An authorizer that can be told to forget a user and to end grants.
struct Switch {
    inner: Engine,
    current: std::sync::atomic::AtomicBool,
    ends: Option<SystemTime>,
    busy: std::sync::atomic::AtomicBool,
}

impl Authorizer for Switch {
    fn authorize<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        self.inner.authorize(request)
    }

    fn identify<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        use std::sync::atomic::Ordering::SeqCst;
        Box::pin(async move {
            if self.busy.load(SeqCst) {
                return Err(Denied::unavailable(Duration::from_secs(3), "backend down"));
            }
            let grant = self.inner.identify(request).await?;
            let scope = grant.clone();
            Ok(Grant::new(grant.user.clone(), self.ends, Protocol::Http, Arc::new(Through(scope)), grant.generation()))
        })
    }

    fn challenge(&self, protocol: Protocol) -> Challenge {
        self.inner.challenge(protocol)
    }

    fn is_current(&self, _: &Grant) -> bool {
        self.current.load(std::sync::atomic::Ordering::SeqCst)
    }
}

struct Through(Grant);

impl oxrtc_core::auth::Scope for Through {
    fn allows(&self, action: oxrtc_core::auth::Action, path: &str, protocol: Protocol) -> bool {
        self.0.allows_through(action, path, protocol)
    }

    fn actions(&self) -> Vec<oxrtc_core::auth::Action> {
        self.0.actions()
    }
}

fn switch(ends: Option<SystemTime>) -> Arc<Switch> {
    Arc::new(Switch {
        inner: Arc::try_unwrap(engine()).ok().expect("one owner"),
        current: true.into(),
        ends,
        busy: false.into(),
    })
}

#[tokio::test]
async fn a_session_ends_when_its_user_is_removed_or_its_grant_ends() {
    let removable = switch(None);
    let api = router_over(removable.clone(), LoginLimits::default());
    let cookie = login(&api, "viewer", "viewpw", HERE).await.session();
    assert_eq!(get(&api, "/api/streams", &cookie).await.status, StatusCode::OK);
    removable.current.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(get(&api, "/api/streams", &cookie).await.status, StatusCode::UNAUTHORIZED, "the user was removed");
    assert_eq!(get(&api, "/api/login", &cookie).await.json()["session"], false);

    // A grant that ends 300 ms from now (a token's `exp`): the session is gone after it.
    let ends = SystemTime::now() + Duration::from_millis(300);
    let api = router_over(switch(Some(ends)), LoginLimits::default());
    let cookie = login(&api, "viewer", "viewpw", HERE).await.session();
    let before = get(&api, "/api/login", &cookie).await.json();
    assert!(before["expires"].as_str().is_some_and(|text| text.ends_with('Z')), "{before}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(get(&api, "/api/streams", &cookie).await.status, StatusCode::UNAUTHORIZED, "the grant ended");
}

#[tokio::test]
async fn an_authorizer_that_cannot_decide_is_503_and_no_guess() {
    let down = switch(None);
    down.busy.store(true, std::sync::atomic::Ordering::SeqCst);
    let api = router_over(down, LoginLimits { max_failures_per_address: 1, ..LoginLimits::default() });
    for _ in 0..3 {
        let sent = login(&api, "viewer", "viewpw", HERE).await;
        assert_eq!(sent.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(sent.headers.get(header::RETRY_AFTER).unwrap(), "3");
    }
}

#[tokio::test]
async fn a_cookie_from_another_site_still_opens_nothing_and_the_credential_is_never_echoed() {
    let api = router();
    let cookie = login(&api, "admin", "adminpw", HERE).await.session();
    let cross =
        send(&api, Method::GET, "/api/streams", &[("cookie", &cookie), ("sec-fetch-site", "cross-site")], "", HERE)
            .await;
    assert_eq!(cross.status, StatusCode::UNAUTHORIZED);
    let bad = login(&api, "admin", "adminpw-but-wrong", HERE).await;
    assert!(!bad.body.contains("adminpw"));
}
