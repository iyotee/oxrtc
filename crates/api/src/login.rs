//! The web interface's login (D58): `POST /api/login` turns the API's
//! credential, typed once on `login.html`, into a session cookie the pages'
//! requests carry; `POST /api/logout` ends it. A page the browser navigates
//! to without a credential is sent to the login page.
//!
//! The cookie is `HttpOnly` (no script reads it), `SameSite=Strict` (no
//! other site's page makes the browser send it), `Path=/`, without
//! `Max-Age` (it ends with the browser), `Secure` and named `__Host-` when
//! a TLS proxy says the browser came over HTTPS. It is taken only from a
//! request of a page of this server (`Sec-Fetch-Site: same-origin`, or
//! `none` for what the operator typed; without fetch metadata an `Origin`, if
//! any, of exactly the request's `Host`), whatever `api.origin` lets in:
//! another origin's page reads with a credential of its own (D54), never
//! with the operator's session. Both routes take only a page of this server
//! (or a program, which sends neither header), and the credential only in
//! a JSON body: never in a URL, never in the log.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oxrtc_core::auth::{Action, AuthRequest, Authorizer, Credentials, Denied, DenyKind, Grant, Protocol};

use crate::ApiState;
use crate::auth::{Auth, Login};
use crate::live::Settings;
use crate::ws::OriginPolicy;

/// Largest login body.
pub(crate) const MAX_LOGIN_BODY: usize = 4 * 1024;
/// Longest token, user name or password a login carries.
const MAX_FIELD: usize = 1024;

/// Set on a request the session cookie authenticated (`GET /api` says
/// `session: true`, so that the pages show *Log out*).
#[derive(Debug, Clone, Copy)]
pub(crate) struct BySession;

/// Whether the request comes from a page of this server, as its fetch
/// metadata says (`none`: typed by the operator, a bookmark), or without
/// any, as an `Origin` of exactly its `Host` says (no `Origin`: a program).
fn from_this_server(headers: &HeaderMap, typed: bool) -> bool {
    match headers.get("sec-fetch-site").map(HeaderValue::to_str) {
        Some(Ok("same-origin")) => true,
        Some(Ok("none")) => typed,
        Some(_) => false,
        None => OriginPolicy::SameHostAndPort.allows(headers),
    }
}

/// The session the request's cookie names, when it comes from a page of this
/// server: what its principal may do (`None` for one the API's own
/// credential opened). A session whose principal was removed or changed
/// since (`Authorizer::is_current`) is closed and not found.
pub(crate) fn session_grant(state: &ApiState, settings: &Settings, headers: &HeaderMap) -> Option<Option<Grant>> {
    if !from_this_server(headers, true) {
        return None;
    }
    let now = Instant::now();
    for value in crate::session::presented(headers) {
        let Some(grant) = state.sessions.lookup(value, now) else { continue };
        if let (Some(held), Some(users)) = (&grant, settings.auth.authorizer())
            && !users.is_current(held)
        {
            state.sessions.close(value);
            tracing::info!(user = &*held.user, "api: web session ended: its user was removed or changed");
            continue;
        }
        return Some(grant);
    }
    None
}

/// Whether the request's session cookie names an open session and comes
/// from a page of this server.
pub(crate) fn session_of(state: &ApiState, headers: &HeaderMap) -> bool {
    session_grant(state, &state.settings(), headers).is_some()
}

/// Whether the browser asked for a page to show it (a navigation), as its
/// fetch metadata says, or its `Accept` without any.
fn navigates(headers: &HeaderMap) -> bool {
    match headers.get("sec-fetch-mode").map(HeaderValue::to_str) {
        Some(Ok(mode)) => mode == "navigate",
        Some(Err(_)) => false,
        None => headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("text/html")),
    }
}

/// For a navigation to a page of the interface that has no credential:
/// `303` to `login.html?next=<the page>` - or, where HTTP Basic is set and
/// the browser shows no ended session, `401` with the Basic challenge (the
/// browser's own prompt, a kiosk's preset credential, as before D58) and a
/// page that goes to the login page when the prompt is cancelled. `None`
/// for anything else.
pub(crate) fn login_page_for(settings: &crate::live::Settings, request: &Request) -> Option<Response> {
    let reads = matches!(*request.method(), Method::GET | Method::HEAD);
    let path = request.uri().path();
    // The pages under `/<name>/` (MediaMTX's layout) are one level down: the
    // login page is the root's.
    let under_name = crate::mediamtx_pages::page_of(path).is_some();
    if !settings.web_ui || !reads || !(crate::web::is_page(path) || under_name) || !navigates(request.headers()) {
        return None;
    }
    let page = path.trim_start_matches('/');
    let mut next = if page.is_empty() { "index.html".to_owned() } else { page.to_owned() };
    if let Some(query) = request.uri().query() {
        next.push('?');
        next.push_str(query);
    }
    let next: String = form_urlencoded::byte_serialize(next.as_bytes()).collect();
    // Relative: the same directory under a reverse proxy's path too.
    let target = format!("{}login.html?next={next}", if under_name { "../" } else { "" });
    let ended = !crate::session::presented(request.headers()).is_empty();
    let mut response = if settings.auth.has_basic() && !ended {
        // `byte_serialize` leaves no quote, `<` or `&` in `target`.
        let body = format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" \
             content=\"0; url={target}\"><title>Sign in - oxrtc</title></head><body><p><a href=\"{target}\">Sign \
             in</a></p></body></html>"
        );
        let mut response = (StatusCode::UNAUTHORIZED, body).into_response();
        let headers = response.headers_mut();
        headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(crate::auth::BASIC_CHALLENGE));
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        if let Ok(policy) = HeaderValue::from_str(&crate::web::content_security_policy(
            request.headers(),
            &settings.framing.directive(),
        )) {
            headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        }
        response
    } else {
        let mut response = StatusCode::SEE_OTHER.into_response();
        response.headers_mut().insert(header::LOCATION, HeaderValue::from_str(&target).ok()?);
        response
    };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Some(response)
}

/// Whether a TLS proxy says the browser came over HTTPS
/// (`X-Forwarded-Proto: https` or `Forwarded: proto=https`, the first hop).
fn over_https(headers: &HeaderMap) -> bool {
    let first = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok()).and_then(|v| v.split(',').next());
    let forwarded_proto = first("x-forwarded-proto").is_some_and(|v| v.trim().eq_ignore_ascii_case("https"));
    let forwarded = first("forwarded").is_some_and(|hop| {
        hop.split(';').filter_map(|pair| pair.split_once('=')).any(|(key, value)| {
            key.trim().eq_ignore_ascii_case("proto") && value.trim().trim_matches('"').eq_ignore_ascii_case("https")
        })
    });
    forwarded_proto || forwarded
}

/// The session cookie, or its removal (`value` empty).
fn cookie(name: &str, value: &str, secure: bool) -> Option<HeaderValue> {
    let mut text = format!("{name}={value}; Path=/; HttpOnly; SameSite=Strict");
    if value.is_empty() {
        text.push_str("; Max-Age=0");
    }
    if secure {
        text.push_str("; Secure");
    }
    HeaderValue::from_str(&text).ok()
}

/// Reads a login's JSON body: `{"token": ...}` or `{"username": ...,
/// "password": ...}`, one or the other, each at most [`MAX_FIELD`] bytes.
pub(crate) fn parse_login(body: &[u8]) -> Result<Login, &'static str> {
    #[derive(serde::Deserialize)]
    struct Given {
        token: Option<String>,
        username: Option<String>,
        password: Option<String>,
    }
    const SHAPE: &str = "the body is {\"token\": ...} or {\"username\": ..., \"password\": ...}";
    let given: Given = serde_json::from_slice(body).map_err(|_| SHAPE)?;
    let too_long = [&given.token, &given.username, &given.password]
        .iter()
        .any(|f| f.as_ref().is_some_and(|v| v.len() > MAX_FIELD));
    if too_long {
        return Err("a token, user name or password is at most 1024 bytes");
    }
    match given {
        Given { token: Some(token), username: None, password: None } if !token.is_empty() => Ok(Login::Token(token)),
        Given { token: None, username: Some(username), password: Some(password) } => {
            Ok(Login::Password { username, password })
        }
        _ => Err(SHAPE),
    }
}

fn refused(status: StatusCode, message: &str) -> Response {
    let mut response = crate::routes::text(status, message).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /api/login`.
pub(crate) async fn login(State(state): State<ApiState>, request: Request) -> Response {
    if !from_this_server(request.headers(), false) {
        return refused(StatusCode::FORBIDDEN, "a login comes from a page of this server");
    }
    let kind = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if !kind.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/json") {
        return refused(StatusCode::UNSUPPORTED_MEDIA_TYPE, "a login is application/json");
    }
    let peer = crate::mp4::remote(request.extensions()).map(|a| a.ip());
    let group = crate::session::address_group(peer);
    let now = Instant::now();
    let attempt = match state.logins.begin(group, now) {
        Ok(attempt) => attempt,
        Err(wait) => return too_many(&state, peer, wait),
    };
    let secure = over_https(request.headers()) || crate::mp4::is_tls(request.extensions());
    let headers = request.headers().clone();
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_LOGIN_BODY).await else {
        state.logins.refund(attempt);
        return refused(StatusCode::PAYLOAD_TOO_LARGE, "a login is at most 4 KiB");
    };
    let given = match parse_login(&body) {
        Ok(given) => given,
        Err(shape) => {
            state.logins.refund(attempt);
            return refused(StatusCode::BAD_REQUEST, shape);
        }
    };
    // The generation of sessions BEFORE the credential that judges this login
    // is read: a reload that swaps the credential ends every session, and a
    // login the old one let in must not open one after that.
    let epoch = state.sessions.epoch();
    let settings = state.settings();
    if *settings.auth == Auth::Unauthenticated {
        state.logins.refund(attempt);
        // Nothing to log in to: the pages read the API without a credential.
        return StatusCode::NO_CONTENT.into_response();
    }
    let grant = match settings.auth.authorizer() {
        Some(users) => match identify(users, &given, peer).await {
            Ok(grant) => Some(grant),
            Err(denied) => return refusal(&state, attempt, peer, &denied).await,
        },
        None => {
            if !settings.auth.accepts_login(&given) {
                // `attempt` was counted as failed when it was let in.
                return wrong_credential(&state, peer);
            }
            None
        }
    };
    state.logins.succeeded(attempt);
    let who = grant.as_ref().map(|g| g.user.to_string());
    let Some(id) = state.sessions.open_in(now, grant, Some(epoch)) else {
        if epoch != state.sessions.epoch() {
            return refused(StatusCode::SERVICE_UNAVAILABLE, "the credential changed while logging in: log in again");
        }
        return refused(StatusCode::INTERNAL_SERVER_ERROR, "no randomness for a session");
    };
    tracing::info!(peer = %shown(peer), user = who.as_deref().unwrap_or("api"), "api: web session opened");
    let name = crate::session::cookie_name(&headers, secure);
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Some(value) = cookie(&name, &id, secure) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The `401` of a wrong credential, logged once per interval.
fn wrong_credential(state: &ApiState, peer: Option<IpAddr>) -> Response {
    if let Some(refusals) = state.logins.refusals.refused() {
        tracing::warn!(peer = %shown(peer), refusals, "api: login refused: wrong credential");
    }
    let mut response = refused(StatusCode::UNAUTHORIZED, "wrong credential");
    response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(crate::auth::BEARER_CHALLENGE));
    response
}

/// Who the credential typed on the login page names, whatever that principal
/// may do: any principal may log in, a viewer of one stream included.
async fn identify(users: &Arc<dyn Authorizer>, given: &Login, peer: Option<IpAddr>) -> Result<Grant, Denied> {
    let credentials = match given {
        Login::Token(token) => Credentials::Token(token.clone()),
        Login::Password { username, password } => {
            Credentials::Password { user: username.clone(), pass: password.clone() }
        }
    };
    let ip = peer.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
    let request = AuthRequest::new(Action::Api, "", Protocol::Http, ip).with_credentials(credentials);
    users.identify(&request).await
}

/// The answer to a login the authorizer refused: a wrong credential waits
/// the pause of the contract and is a `401` (a failure of its address,
/// counted when the login was let in); a ban or an outage is no guess and
/// is given back.
async fn refusal(
    state: &ApiState,
    attempt: crate::session::Attempt,
    peer: Option<IpAddr>,
    denied: &Denied,
) -> Response {
    match denied.kind {
        DenyKind::Banned | DenyKind::Unavailable => {
            state.logins.refund(attempt);
            let wait = denied.retry_after.unwrap_or(Duration::from_secs(1));
            if denied.kind == DenyKind::Banned {
                return too_many(state, peer, wait);
            }
            let mut response = refused(StatusCode::SERVICE_UNAVAILABLE, "the credentials cannot be checked now");
            response.headers_mut().insert(header::RETRY_AFTER, retry_seconds(wait));
            response
        }
        DenyKind::Credentials | DenyKind::Expired => {
            tokio::time::sleep(denied.pause).await;
            wrong_credential(state, peer)
        }
    }
}

fn retry_seconds(wait: Duration) -> HeaderValue {
    let seconds = wait.as_secs().saturating_add(u64::from(wait.subsec_nanos() > 0)).max(1);
    HeaderValue::from(seconds)
}

fn shown(peer: Option<IpAddr>) -> String {
    peer.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string())
}

fn too_many(state: &ApiState, peer: Option<IpAddr>, wait: Duration) -> Response {
    if let Some(refusals) = state.logins.refusals.refused() {
        tracing::warn!(peer = %shown(peer), refusals, "api: login refused: too many failed logins");
    }
    let mut response = refused(StatusCode::TOO_MANY_REQUESTS, "too many failed logins: try again later");
    response.headers_mut().insert(header::RETRY_AFTER, retry_seconds(wait));
    response
}

/// `POST /api/logout`: the session the cookie names is closed and the
/// cookie removed.
pub(crate) async fn logout(State(state): State<ApiState>, request: Request) -> Response {
    let headers = request.headers();
    if !from_this_server(headers, false) {
        return refused(StatusCode::FORBIDDEN, "a logout comes from a page of this server");
    }
    let closed = crate::session::presented(headers).into_iter().filter(|value| state.sessions.close(value)).count();
    let names_of = headers.clone();
    if closed > 0 {
        tracing::info!("api: web session closed");
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    let out = response.headers_mut();
    for secure in [false, true] {
        if let Some(value) = cookie(&crate::session::cookie_name(&names_of, secure), "", secure) {
            out.append(header::SET_COOKIE, value);
        }
    }
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /api/login`: whether the request's cookie names an open session
/// (from a page of this server) and which credentials the login takes, so
/// that the login page goes straight on or shows the right form without a
/// `401` of its own. Never a credential, never refused.
pub(crate) async fn status(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let settings = state.settings();
    let methods: Vec<&str> = match &*settings.auth {
        Auth::Unauthenticated => Vec::new(),
        Auth::Credentials { basic, bearer } => {
            [bearer.is_some().then_some("token"), basic.is_some().then_some("password")].into_iter().flatten().collect()
        }
        Auth::Users(users) => {
            let asks = users.0.challenge(Protocol::Http);
            [asks.bearer.then_some("token"), asks.basic.then_some("password")].into_iter().flatten().collect()
        }
    };
    let session = session_grant(&state, &settings, &headers);
    let mut body = serde_json::json!({ "session": session.is_some(), "methods": methods });
    if let (Some(Some(grant)), Some(map)) = (&session, body.as_object_mut()) {
        map.extend(who_is(grant));
    }
    let mut response = crate::routes::json(&body);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// What a grant says of itself: `user`, `actions` (the contract's names) and
/// `expires` (RFC 3339, `null` when it has no end).
pub(crate) fn who_is(grant: &Grant) -> serde_json::Map<String, serde_json::Value> {
    let actions: Vec<&str> = grant.actions().into_iter().map(Action::as_str).collect();
    let expires = grant.expires_at.map(crate::hls::playlist::rfc3339);
    let mut map = serde_json::Map::new();
    map.insert("user".into(), grant.user.to_string().into());
    map.insert("actions".into(), actions.into());
    map.insert("expires".into(), expires.into());
    map
}

/// `GET /api/auth/whoami`: who the request's credential is and what it may
/// do, for a program and for the pages (`user`, `actions`, `expires`, and
/// `session` when a login's cookie said it). The API's own credential, and
/// nobody where the API is open, may do every action, as far as the file's
/// `api.allow_*` switches let any caller.
pub(crate) async fn whoami(
    grant: Option<axum::Extension<Grant>>,
    session: Option<axum::Extension<BySession>>,
    State(state): State<ApiState>,
) -> Response {
    let mut body = match grant {
        Some(axum::Extension(grant)) => who_is(&grant),
        None => {
            let open = *state.settings().auth == Auth::Unauthenticated;
            let mut map = serde_json::Map::new();
            map.insert("user".into(), if open { "anonymous" } else { "api" }.into());
            map.insert("actions".into(), Action::ALL.iter().map(|a| a.as_str()).collect::<Vec<_>>().into());
            map.insert("expires".into(), serde_json::Value::Null);
            map
        }
    };
    body.insert("session".into(), session.is_some().into());
    let mut response = crate::routes::json(&body);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
