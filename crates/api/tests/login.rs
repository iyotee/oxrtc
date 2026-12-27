//! The web interface's login (D58): a token-only server's pages reached
//! through `login.html`, the session cookie and its rules, the limits on
//! failed logins, the logout, and nothing changed for a program that sends
//! its credential.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use common::*;
use oxrtc_api::{ApiState, Auth, LoginLimits, OriginPolicy};
use tower::ServiceExt;

const PAGES: [&str; 11] = [
    "/",
    "/index.html",
    "/stream.html",
    "/links.html",
    "/add.html",
    "/config.html",
    "/log.html",
    "/net.html",
    "/hooks.html",
    "/paths.html",
    "/recordings.html",
];

fn token_only() -> Auth {
    Auth::Credentials { basic: None, bearer: Some(TOKEN.into()) }
}

fn router(auth: Auth, configure: impl FnOnce(ApiState) -> ApiState) -> Router {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(oxrtc_core::Codec::H264, 0));
    let hub = hub(factory);
    oxrtc_api::router(configure(ApiState::new(hub, "1.2.3-test", auth)))
}

struct Sent {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Sent {
    fn header(&self, name: &str) -> String {
        self.headers.get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default()
    }

    fn cookies(&self) -> Vec<String> {
        self.headers.get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap().to_owned()).collect()
    }

    /// `name=value` of the session cookie set.
    fn session(&self) -> String {
        let set = self.cookies();
        let first = set.first().unwrap_or_else(|| panic!("no cookie set: {} {}", self.status, self.body));
        first.split(';').next().unwrap().to_owned()
    }
}

async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
    peer: Option<&str>,
) -> Sent {
    let mut request = Request::builder().method(method).uri(uri).header(header::HOST, "127.0.0.1:1984");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::from(body.to_owned())).unwrap();
    if let Some(peer) = peer {
        request.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    }
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Sent { status, headers, body: String::from_utf8_lossy(&body).into_owned() }
}

const PAGE: (&str, &str) = ("sec-fetch-site", "same-origin");
const JSON: (&str, &str) = ("content-type", "application/json");

async fn login(router: &Router, body: &str) -> Sent {
    send(router, Method::POST, "/api/login", &[PAGE, JSON], body, None).await
}

fn token_body(token: &str) -> String {
    serde_json::json!({ "token": token }).to_string()
}

async fn with_cookie(router: &Router, uri: &str, cookie: &str, more: &[(&str, &str)]) -> Sent {
    let mut headers = vec![("cookie", cookie)];
    headers.extend_from_slice(more);
    send(router, Method::GET, uri, &headers, "", None).await
}

#[tokio::test]
async fn a_token_only_server_sends_a_browser_to_its_login_page_and_challenges_no_prompt() {
    let api = router(token_only(), |s| s);
    let navigate = [("sec-fetch-mode", "navigate"), ("sec-fetch-site", "none")];
    let sent = send(&api, Method::GET, "/stream.html?src=cam%201&mode=mse", &navigate, "", None).await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER);
    assert_eq!(sent.header("location"), "login.html?next=stream.html%3Fsrc%3Dcam%25201%26mode%3Dmse");
    // go2rtc's page, bookmarked with its query, comes back to itself after the login (the `+` of media=video+audio kept as it came).
    let magic = send(&api, Method::GET, "/webrtc.html?src=cam&media=video+audio", &navigate, "", None).await;
    assert_eq!(magic.status, StatusCode::SEE_OTHER);
    assert_eq!(magic.header("location"), "login.html?next=webrtc.html%3Fsrc%3Dcam%26media%3Dvideo%2Baudio");
    assert_eq!(sent.header("cache-control"), "no-store");
    let root = send(&api, Method::GET, "/", &navigate, "", None).await;
    assert_eq!(root.header("location"), "login.html?next=index.html");
    // An old browser without fetch metadata says so by its Accept.
    let old = send(&api, Method::GET, "/log.html", &[("accept", "text/html,*/*")], "", None).await;
    assert_eq!(old.header("location"), "login.html?next=log.html");
    // A script's request, a program's, an API path navigated to: 401, with
    // a challenge no browser prompts for (there is no Basic to give).
    for (uri, headers) in [
        ("/api/streams", &[("sec-fetch-mode", "cors")][..]),
        ("/stream.html", &[][..]),
        ("/api/streams", &navigate[..]),
        ("/ui/common.js", &[("sec-fetch-mode", "no-cors")][..]),
    ] {
        let sent = send(&api, Method::GET, uri, headers, "", None).await;
        assert_eq!(sent.status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(sent.header("www-authenticate"), "Bearer realm=\"oxrtc\"", "{uri}");
    }
    // The login page and what it needs, read without a credential.
    for path in
        ["/login.html", "/ui/login.js", "/ui/style.css", "/ui/icon.svg", "/ui/logo-light.svg", "/ui/logo-dark.svg"]
    {
        let sent = send(&api, Method::GET, path, &navigate, "", None).await;
        assert_eq!(sent.status, StatusCode::OK, "{path}");
        assert!(sent.header("content-security-policy").contains("default-src 'none'"), "{path}");
    }
}

#[tokio::test]
async fn with_basic_a_program_and_a_typed_api_address_are_still_challenged_with_basic() {
    let api = router(auth(), |s| s);
    // A page navigated to without any credential: the Basic prompt as before
    // (a kiosk's preset credential answers it), and the login page if the
    // operator cancels it.
    let navigate = [("sec-fetch-mode", "navigate"), ("sec-fetch-site", "none")];
    let page = send(&api, Method::GET, "/stream.html?src=cam", &navigate, "", None).await;
    assert_eq!(page.status, StatusCode::UNAUTHORIZED);
    assert_eq!(page.header("www-authenticate"), "Basic realm=\"oxrtc\"");
    assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
    assert!(page.header("content-security-policy").contains("default-src 'none'"));
    assert!(
        page.body.contains("<meta http-equiv=\"refresh\" content=\"0; url=login.html?next=stream.html%3Fsrc%3Dcam\">"),
        "{}",
        page.body
    );
    // A browser whose session ended goes to the login page, no prompt.
    let ended = send(
        &api,
        Method::GET,
        "/index.html",
        &[navigate[0], navigate[1], ("cookie", "oxrtc_session_1984=gone")],
        "",
        None,
    )
    .await;
    assert_eq!(ended.status, StatusCode::SEE_OTHER);
    assert_eq!(ended.header("location"), "login.html?next=index.html");
    for headers in [&[][..], &[("sec-fetch-mode", "navigate")][..]] {
        let sent = send(&api, Method::GET, "/api/streams", headers, "", None).await;
        assert_eq!(sent.header("www-authenticate"), "Basic realm=\"oxrtc\"");
    }
    let script = send(&api, Method::GET, "/api/streams", &[("sec-fetch-mode", "cors")], "", None).await;
    assert_eq!(script.header("www-authenticate"), "Bearer realm=\"oxrtc\"", "a page's script is not prompted");
    let ended = send(&api, Method::GET, "/api", &[("cookie", "oxrtc_session_1984=gone")], "", None).await;
    assert_eq!(ended.header("www-authenticate"), "Bearer realm=\"oxrtc\"", "a session that ended is not prompted");
    // Basic and the token still pass, the pages too.
    let basic_header = basic(USER, PASS);
    let bearer = format!("Bearer {TOKEN}");
    for credential in [basic_header.as_str(), bearer.as_str()] {
        let sent = send(&api, Method::GET, "/index.html", &[("authorization", credential)], "", None).await;
        assert_eq!(sent.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn the_token_typed_once_opens_a_session_every_page_and_route_takes() {
    let api = router(token_only(), |s| s);
    let sent = login(&api, &token_body(TOKEN)).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT, "{}", sent.body);
    let set = sent.cookies();
    assert_eq!(set.len(), 1);
    let attributes: Vec<&str> = set[0].split("; ").collect();
    assert!(
        attributes[0].starts_with("oxrtc_session_1984=") && attributes[0].len() == "oxrtc_session_1984=".len() + 43
    );
    for wanted in ["Path=/", "HttpOnly", "SameSite=Strict"] {
        assert!(attributes.contains(&wanted), "{wanted} not in {set:?}");
    }
    for unwanted in ["Max-Age", "Expires", "Domain", "Secure"] {
        assert!(!set[0].contains(unwanted), "{unwanted} in {set:?}: the cookie ends with the browser");
    }
    assert_eq!(sent.header("cache-control"), "no-store");
    let cookie = sent.session();
    for page in PAGES.iter().chain(&["/ui/common.js", "/ui/player.js", "/api", "/api/streams", "/api/streams.dot"]) {
        let sent = with_cookie(&api, page, &cookie, &[PAGE]).await;
        assert_eq!(sent.status, StatusCode::OK, "{page}");
    }
    let info = with_cookie(&api, "/api", &cookie, &[("sec-fetch-site", "none")]).await;
    let info: serde_json::Value = serde_json::from_str(&info.body).unwrap();
    assert_eq!(info["session"], true, "{info}");
    let by_token = send(&api, Method::GET, "/api", &[("authorization", &format!("Bearer {TOKEN}"))], "", None).await;
    let by_token: serde_json::Value = serde_json::from_str(&by_token.body).unwrap();
    assert_eq!(by_token["session"], false, "a program's credential is no session");
    // A change the pages make, under the cross-site rule as before.
    let put = send(
        &api,
        Method::PUT,
        "/api/streams?name=cam&src=fake:cam",
        &[("cookie", &cookie), PAGE, ("origin", "http://127.0.0.1:1984")],
        "",
        None,
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.body);
}

#[tokio::test]
async fn the_user_name_and_password_open_a_session_too() {
    let api = router(auth(), |s| s);
    let wrong = login(&api, r#"{"username": "admin", "password": "nope"}"#).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let body = serde_json::json!({ "username": USER, "password": PASS }).to_string();
    let sent = login(&api, &body).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT);
    assert_eq!(with_cookie(&api, "/config.html", &sent.session(), &[PAGE]).await.status, StatusCode::OK);
    assert_eq!(login(&api, &token_body(TOKEN)).await.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_cookie_is_taken_only_from_a_page_of_this_server_whatever_api_origin_says() {
    // A listed origin (D59) is not this server's page either.
    let listed = OriginPolicy::from_list(["http://127.0.0.1:7999"]).unwrap();
    for origin in [OriginPolicy::SameHost, OriginPolicy::Any, listed] {
        let api = router(token_only(), |s| s.with_ws_origin(origin.clone()));
        let cookie = login(&api, &token_body(TOKEN)).await.session();
        let refused: [&[(&str, &str)]; 4] = [
            &[("sec-fetch-site", "cross-site")],
            // Another port of this host: same site, another origin.
            &[("sec-fetch-site", "same-site")],
            &[("origin", "http://127.0.0.1:7999")],
            &[("sec-fetch-site", "same-origin-ish")],
        ];
        for headers in refused {
            let sent = with_cookie(&api, "/api/streams", &cookie, headers).await;
            assert_eq!(sent.status, StatusCode::UNAUTHORIZED, "{origin:?} {headers:?}");
        }
        let taken: [&[(&str, &str)]; 4] =
            [&[PAGE], &[("sec-fetch-site", "none")], &[("origin", "http://127.0.0.1:1984")], &[]];
        for headers in taken {
            let sent = with_cookie(&api, "/api/streams", &cookie, headers).await;
            assert_eq!(sent.status, StatusCode::OK, "{origin:?} {headers:?}");
        }
    }
}

#[tokio::test]
async fn a_login_or_a_logout_comes_from_a_page_of_this_server_in_a_json_body() {
    let api = router(token_only(), |s| s.with_ws_origin(OriginPolicy::Any));
    let body = token_body(TOKEN);
    for headers in [
        &[("sec-fetch-site", "cross-site"), JSON][..],
        &[("sec-fetch-site", "same-site"), JSON][..],
        &[("sec-fetch-site", "none"), JSON][..],
        &[("origin", "http://evil.example"), JSON][..],
    ] {
        let sent = send(&api, Method::POST, "/api/login", headers, &body, None).await;
        assert_eq!(sent.status, StatusCode::FORBIDDEN, "{headers:?}");
        assert!(sent.cookies().is_empty());
    }
    // A program (no fetch metadata, no Origin) may.
    assert_eq!(send(&api, Method::POST, "/api/login", &[JSON], &body, None).await.status, StatusCode::NO_CONTENT);
    let form = send(&api, Method::POST, "/api/login", &[PAGE], &format!("token={TOKEN}"), None).await;
    assert_eq!(form.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    for bad in ["", "{}", "[]", r#"{"token": ""}"#, r#"{"token": "a", "password": "b"}"#, r#"{"username": "a"}"#] {
        assert_eq!(login(&api, bad).await.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let long = token_body(&"t".repeat(2000));
    assert_eq!(login(&api, &long).await.status, StatusCode::BAD_REQUEST);
    let huge = token_body(&"t".repeat(5000));
    assert_eq!(login(&api, &huge).await.status, StatusCode::PAYLOAD_TOO_LARGE);
    let put = send(&api, Method::PUT, "/api/login?token=x", &[PAGE], "", None).await;
    assert_eq!(put.status, StatusCode::METHOD_NOT_ALLOWED);
    let cookie = login(&api, &body).await.session();
    let sent =
        send(&api, Method::POST, "/api/logout", &[("cookie", &cookie), ("sec-fetch-site", "cross-site")], "", None)
            .await;
    assert_eq!(sent.status, StatusCode::FORBIDDEN);
    assert_eq!(
        with_cookie(&api, "/api", &cookie, &[PAGE]).await.status,
        StatusCode::OK,
        "another site ends no session"
    );
}

#[tokio::test]
async fn failed_logins_are_limited_per_address_and_in_all_the_right_token_refused_meanwhile() {
    let limits = LoginLimits { max_failures_per_address: 3, max_failures: 5, ..LoginLimits::default() };
    let api = router(token_only(), |s| s.with_login_limits(limits));
    let attempt = |token: &'static str, peer: &'static str| {
        let api = api.clone();
        async move { send(&api, Method::POST, "/api/login", &[PAGE, JSON], &token_body(token), Some(peer)).await }
    };
    for _ in 0..3 {
        assert_eq!(attempt("wrong", "192.168.1.7:5000").await.status, StatusCode::UNAUTHORIZED);
    }
    let limited = attempt(TOKEN, "192.168.1.7:5001").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS, "the right token too, while limited");
    let wait: u64 = limited.header("retry-after").parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    assert!(limited.cookies().is_empty());
    // Another address is not concerned...
    assert_eq!(attempt(TOKEN, "192.168.1.8:5000").await.status, StatusCode::NO_CONTENT);
    // ...until the failures of every address fill the window.
    assert_eq!(attempt("wrong", "192.168.1.9:5000").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(attempt("wrong", "192.168.1.10:5000").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(attempt(TOKEN, "192.168.1.11:5000").await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_success_forgets_the_address_s_failures() {
    let limits = LoginLimits { max_failures_per_address: 2, ..LoginLimits::default() };
    let api = router(token_only(), |s| s.with_login_limits(limits));
    let peer = Some("10.0.0.5:4000");
    let wrong = token_body("wrong");
    assert_eq!(
        send(&api, Method::POST, "/api/login", &[PAGE, JSON], &wrong, peer).await.status,
        StatusCode::UNAUTHORIZED
    );
    let right = token_body(TOKEN);
    assert_eq!(
        send(&api, Method::POST, "/api/login", &[PAGE, JSON], &right, peer).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&api, Method::POST, "/api/login", &[PAGE, JSON], &wrong, peer).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&api, Method::POST, "/api/login", &[PAGE, JSON], &right, peer).await.status,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn logout_ends_the_session_and_removes_the_cookie() {
    let api = router(token_only(), |s| s);
    let cookie = login(&api, &token_body(TOKEN)).await.session();
    let other = login(&api, &token_body(TOKEN)).await.session();
    let sent = send(&api, Method::POST, "/api/logout", &[("cookie", &cookie), PAGE], "", None).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT);
    let set = sent.cookies();
    assert!(set.iter().any(|c| c.starts_with("oxrtc_session_1984=;") && c.contains("Max-Age=0")), "{set:?}");
    assert!(set.iter().any(|c| c.starts_with("__Host-oxrtc_session_1984=;") && c.contains("Secure")), "{set:?}");
    assert_eq!(with_cookie(&api, "/api", &cookie, &[PAGE]).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(with_cookie(&api, "/api", &other, &[PAGE]).await.status, StatusCode::OK, "another browser's session");
    let navigate = [("sec-fetch-mode", "navigate"), PAGE];
    let page = with_cookie(&api, "/index.html", &cookie, &navigate).await;
    assert_eq!(page.status, StatusCode::SEE_OTHER, "back to the login page");
    let again = send(&api, Method::POST, "/api/logout", &[("cookie", &cookie), PAGE], "", None).await;
    assert_eq!(again.status, StatusCode::NO_CONTENT, "a logout of no session still removes the cookie");
}

#[tokio::test]
async fn behind_a_tls_proxy_the_cookie_is_secure_and_named_for_its_host_only() {
    let api = router(token_only(), |s| s);
    for proxy in [("x-forwarded-proto", "https"), ("forwarded", "for=1.2.3.4;proto=https;host=cams.example")] {
        let sent = send(&api, Method::POST, "/api/login", &[PAGE, JSON, proxy], &token_body(TOKEN), None).await;
        let set = sent.cookies();
        assert!(set[0].starts_with("__Host-oxrtc_session_1984=") && set[0].ends_with("; Secure"), "{set:?}");
        assert_eq!(with_cookie(&api, "/api", &sent.session(), &[PAGE]).await.status, StatusCode::OK);
    }
    let plain =
        send(&api, Method::POST, "/api/login", &[PAGE, JSON, ("x-forwarded-proto", "http")], &token_body(TOKEN), None)
            .await;
    assert!(!plain.cookies()[0].contains("Secure"));
}

#[tokio::test]
async fn a_session_ends_when_idle_and_the_table_is_bounded() {
    let limits = LoginLimits { max_sessions: 2, session_idle: Duration::from_millis(300), ..LoginLimits::default() };
    let api = router(token_only(), |s| s.with_login_limits(limits));
    let first = login(&api, &token_body(TOKEN)).await.session();
    let second = login(&api, &token_body(TOKEN)).await.session();
    tokio::time::sleep(Duration::from_millis(20)).await;
    // The first is used again: the second is the least recently used.
    assert_eq!(with_cookie(&api, "/api", &first, &[PAGE]).await.status, StatusCode::OK);
    let third = login(&api, &token_body(TOKEN)).await.session();
    assert_eq!(with_cookie(&api, "/api", &second, &[PAGE]).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(with_cookie(&api, "/api", &third, &[PAGE]).await.status, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(400)).await;
    for cookie in [&first, &third] {
        assert_eq!(with_cookie(&api, "/api", cookie, &[PAGE]).await.status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn neither_the_token_nor_the_session_is_written_to_the_log() {
    let (logs, _guard) = Logs::capture();
    let api = router(token_only(), |s| s);
    login(&api, &token_body("wrong-guess-1234")).await;
    let sent = login(&api, &token_body(TOKEN)).await;
    let cookie = sent.session();
    let id = cookie.split('=').nth(1).unwrap().to_owned();
    with_cookie(&api, "/api", &cookie, &[PAGE]).await;
    send(&api, Method::POST, "/api/logout", &[("cookie", &cookie), PAGE], "", None).await;
    let text = logs.text();
    assert!(text.contains("login refused") && text.contains("web session opened"), "{text}");
    for secret in [TOKEN, "wrong-guess-1234", id.as_str()] {
        assert!(!text.contains(secret), "{secret} in the log: {text}");
    }
}

#[tokio::test]
async fn without_the_web_interface_no_login_page_and_without_credentials_nothing_to_log_in_to() {
    let api = router(token_only(), |s| s.with_web_ui(false));
    let navigate = [("sec-fetch-mode", "navigate")];
    assert_eq!(send(&api, Method::GET, "/login.html", &navigate, "", None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&api, Method::GET, "/index.html", &navigate, "", None).await.status, StatusCode::UNAUTHORIZED);
    let open = router(Auth::Unauthenticated, |s| s);
    let sent = login(&open, &token_body("anything")).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT);
    assert!(sent.cookies().is_empty());
    assert_eq!(send(&open, Method::GET, "/index.html", &navigate, "", None).await.status, StatusCode::OK);
}

#[tokio::test]
async fn get_login_says_whether_the_session_is_open_and_what_the_login_takes_never_401() {
    let api = router(token_only(), |s| s);
    let before = send(&api, Method::GET, "/api/login?token=tok-abcdef", &[PAGE], "", None).await;
    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(before.header("cache-control"), "no-store");
    let read: serde_json::Value = serde_json::from_str(&before.body).unwrap();
    assert_eq!(
        read,
        serde_json::json!({ "session": false, "methods": ["token"] }),
        "a token in a URL is no credential"
    );
    let cookie = login(&api, &token_body(TOKEN)).await.session();
    let after = with_cookie(&api, "/api/login", &cookie, &[PAGE]).await;
    let read: serde_json::Value = serde_json::from_str(&after.body).unwrap();
    assert_eq!(read["session"], true);
    let elsewhere = with_cookie(&api, "/api/login", &cookie, &[("sec-fetch-site", "same-site")]).await;
    assert_eq!(serde_json::from_str::<serde_json::Value>(&elsewhere.body).unwrap()["session"], false);
    let both = router(auth(), |s| s);
    let read: serde_json::Value =
        serde_json::from_str(&send(&both, Method::GET, "/api/login", &[PAGE], "", None).await.body).unwrap();
    assert_eq!(read["methods"], serde_json::json!(["token", "password"]));
    let open = router(Auth::Unauthenticated, |s| s);
    let read: serde_json::Value =
        serde_json::from_str(&send(&open, Method::GET, "/api/login", &[PAGE], "", None).await.body).unwrap();
    assert_eq!(read["methods"], serde_json::json!([]));
}

#[tokio::test]
async fn two_servers_of_one_host_name_keep_a_session_each() {
    // A cookie has no port: each server names its own by its port.
    let one = router(token_only(), |s| s);
    let two = router(token_only(), |s| s);
    let first = send(&one, Method::POST, "/api/login", &[PAGE, JSON], &token_body(TOKEN), None).await.session();
    let second_reply = {
        let mut request =
            Request::builder().method(Method::POST).uri("/api/login").header(header::HOST, "127.0.0.1:2984");
        for (name, value) in [PAGE, JSON] {
            request = request.header(name, value);
        }
        let response = two.clone().oneshot(request.body(Body::from(token_body(TOKEN))).unwrap()).await.unwrap();
        response.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_owned()
    };
    assert!(first.starts_with("oxrtc_session_1984="), "{first}");
    assert!(second_reply.starts_with("oxrtc_session_2984="), "{second_reply}");
    // The browser sends both to each; each reads its own.
    let second = second_reply.split(';').next().unwrap().to_owned();
    let both = format!("{first}; {second}");
    assert_eq!(with_cookie(&one, "/api", &both, &[PAGE]).await.status, StatusCode::OK);
    let cookie_of_two_only = with_cookie(&one, "/api", &second, &[PAGE]).await;
    assert_eq!(cookie_of_two_only.status, StatusCode::UNAUTHORIZED, "another server's session is not this one's");
}
