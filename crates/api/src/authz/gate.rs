//! The API's middleware when its principals are an [`Authorizer`]'s
//! ([`crate::Auth::Users`], F20H3): who the request is (an `Authorization`
//! header, else the session cookie of a login, else nobody), then whether
//! that principal may do what the route's row says
//! ([`super::routes::resolve`]).
//!
//! A request that carries a credential is identified by it
//! ([`Authorizer::identify`]) and asked of its grant; one that carries none
//! is asked of the authorizer as nobody, which lets it through only where an
//! `any` user may. A credential that is refused, or right and not allowed, is
//! a `401` after the contract's pause; a session that is not allowed is a
//! `403` (the page is signed in; the credential is not the question).

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use oxrtc_core::auth::{
    Action, AuthRequest, Authorizer, Credentials, Denied, DenyKind, Grant, Protocol, REFUSAL_PAUSE,
};

use super::routes::{self, Required, Resolved, Subject};
use super::table::Need;
use crate::ApiState;
use crate::live::Settings;

/// Longest `Authorization` header looked at.
const MAX_AUTHORIZATION_LEN: usize = 1024;

/// The routes whose handler shows only what the grant may read (a listing).
/// Any other listing is refused to a grant restricted to some streams until
/// its handler filters.
fn filters_its_listing(method: &axum::http::Method, path: &str) -> bool {
    matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD) && path == "/api/streams"
}

/// What the `Authorization` header says: Basic is a user name and password,
/// Bearer a token (the engine reads `user:password` in it, as OBS sends it).
fn credentials_of(headers: &HeaderMap) -> Credentials {
    let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return Credentials::None;
    };
    if value.len() > MAX_AUTHORIZATION_LEN {
        // Present and unusable: a refusal, not an anonymous request.
        return Credentials::Token(String::new());
    }
    let Some((scheme, credential)) = value.trim().split_once(' ') else { return Credentials::Token(String::new()) };
    let credential = credential.trim();
    if scheme.eq_ignore_ascii_case("basic") {
        let decoded = base64::engine::general_purpose::STANDARD.decode(credential).ok();
        let text = decoded.and_then(|bytes| String::from_utf8(bytes).ok());
        match text.as_deref().and_then(|text| text.split_once(':')) {
            Some((user, pass)) => Credentials::Password { user: user.to_owned(), pass: pass.to_owned() },
            None => Credentials::Token(String::new()),
        }
    } else if scheme.eq_ignore_ascii_case("bearer") {
        Credentials::Token(credential.to_owned())
    } else {
        Credentials::Token(String::new())
    }
}

/// The stream name of a check, `""` where it names none.
fn name_of(subject: &Subject) -> &str {
    match subject {
        Subject::Named(name) => name,
        Subject::None | Subject::Listing | Subject::ById(_) => "",
    }
}

/// Nobody in particular: the grant of the first user that needs no
/// credential and may do what the route needs.
async fn anonymous(users: &Arc<dyn Authorizer>, resolved: &Resolved, ip: IpAddr) -> Result<Grant, Denied> {
    let mut asks: Vec<(Action, String, Protocol)> = Vec::new();
    match resolved {
        Resolved::Checks(checks) if !checks.is_empty() => {
            asks.extend(checks.iter().take(1).map(|r| (r.action, name_of(&r.subject).to_owned(), r.protocol)));
        }
        _ => asks.extend(Action::ALL.iter().map(|action| (*action, String::new(), Protocol::Http))),
    }
    let mut last = Denied::ask("credentials required");
    for (action, path, protocol) in asks {
        match users.authorize(&AuthRequest::new(action, &path, protocol, ip)).await {
            Ok(grant) => return Ok(grant),
            Err(denied) => last = denied,
        }
    }
    Err(last)
}

/// Whether `grant` may do every check of the route.
fn permits(grant: &Grant, resolved: &Resolved, filtered: bool, query: &str) -> bool {
    match resolved {
        Resolved::Checks(checks) => checks.iter().all(|check| permits_one(grant, check, filtered)),
        // The socket names its stream in the query: a stream read or a stream
        // published to, over any of the protocols it carries.
        Resolved::Socket => socket_permitted(grant, query),
        // The id is the capability, as before: ownership comes with H2's handlers.
        Resolved::Public | Resolved::Own | Resolved::Grant | Resolved::Capability => true,
    }
}

fn permits_one(grant: &Grant, check: &Required, filtered: bool) -> bool {
    match &check.subject {
        Subject::Named(name) => grant.allows_through(check.action, name, check.protocol),
        // The handler shows what the grant may read; it needs at least some rule.
        Subject::Listing if filtered => grant.actions().contains(&check.action),
        // Nothing here names the streams the request touches (the handler
        // reads them from a body or lists them all): only a permission that
        // holds everywhere will do, not one whose `except` a `""` slips by.
        Subject::None | Subject::ById(_) | Subject::Listing => grant.everywhere(check.action, check.protocol),
    }
}

/// Whether `grant` may read `name` by one of the protocols a page plays it
/// with: what the socket and the stream list ask.
pub(crate) fn reads(grant: &Grant, name: &str) -> bool {
    [Protocol::Http, Protocol::Webrtc, Protocol::Hls].iter().any(|p| grant.allows_through(Action::Read, name, *p))
}

/// go2rtc's `POST /api/streams?dst=<stream>` plays `src` on that stream's
/// speaker (F12C2): the stream it needs `talk` on, instead of the row's checks
/// of a push. `None` for every other request.
fn speaker_of(state: &ApiState, method: &str, path: &str, query: &str) -> Option<String> {
    if method != "POST" || path != "/api/streams" {
        return None;
    }
    let dst = form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "dst").map(|(_, v)| v.into_owned())?;
    state.hub.get(&dst).map(|_| dst)
}

/// What go2rtc's `GetOrPatch` of the request would do beyond reading `src`:
/// set a stream (`streams` on its name) or read this server's own stream
/// through a link to it (`read` on that stream).
fn permits_patch(state: &ApiState, grant: &Grant, method: &str, path: &str, query: &str) -> bool {
    let patching = |need: Need| {
        matches!(need, Need::Socket)
            || matches!(need, Need::Checks(checks) if checks.iter().any(|c| c.when_query == Some("name")))
    };
    let method = if method == "HEAD" { "GET" } else { method };
    if !routes::row_of(method, path).is_some_and(|row| patching(row.need)) {
        return true;
    }
    let value =
        |key: &str| form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
    let Some(src) = value("src") else { return true };
    let Some(patch) = crate::streams::patch_of(state, &src, value("name").as_deref()) else { return true };
    patch.reads.is_none_or(|linked| reads(grant, &linked))
        && patch.sets.is_none_or(|(name, _)| grant.allows_through(Action::Streams, &name, Protocol::Http))
}

fn socket_permitted(grant: &Grant, query: &str) -> bool {
    let value =
        |key: &str| form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
    // An empty `src=` names no source: the socket is then the publisher's of
    // `dst` (`ws::publish::target`), and is asked as one.
    match (value("src").filter(|src| !src.is_empty()), value("dst").filter(|dst| !dst.is_empty())) {
        (Some(src), _) => reads(grant, &src),
        (None, Some(dst)) => grant.allows_through(Action::Publish, &dst, Protocol::Webrtc),
        (None, None) => true,
    }
}

fn text(status: StatusCode, message: &'static str) -> Response {
    crate::routes::text(status, message).into_response()
}

/// The answer to a request nobody may make.
fn refuse(settings: &Settings, request: &Request, denied: &Denied) -> Response {
    match denied.kind {
        DenyKind::Banned => {
            let seconds = denied.retry_after.map_or(1, |wait| wait.as_secs().max(1));
            let mut response = text(StatusCode::TOO_MANY_REQUESTS, "too many failed attempts: try again later");
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(seconds));
            response
        }
        DenyKind::Unavailable => {
            let seconds = denied.retry_after.map_or(1, |wait| wait.as_secs().max(1));
            let mut response = text(StatusCode::SERVICE_UNAVAILABLE, "the credentials cannot be checked now");
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(seconds));
            response
        }
        DenyKind::Credentials | DenyKind::Expired => {
            if denied.ask_credentials
                && let Some(login) = crate::login::login_page_for(settings, request)
            {
                return login;
            }
            crate::auth::unauthorized(settings, request.headers())
        }
    }
}

/// The middleware of [`crate::Auth::Users`].
pub(crate) async fn require(
    state: &ApiState,
    settings: &Settings,
    users: &Arc<dyn Authorizer>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(resolved) = routes::resolve(request.method().as_str(), request.uri()) else {
        return text(StatusCode::NOT_FOUND, "not found");
    };
    if matches!(resolved, Resolved::Public | Resolved::Own) {
        return next.run(request).await;
    }
    let ip = crate::mp4::remote(request.extensions()).map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |a| a.ip());
    let given = credentials_of(request.headers());
    let mut by_session = false;
    let grant = if given.is_none() {
        match crate::login::session_grant(state, settings, request.headers()) {
            Some(Some(grant)) => {
                by_session = true;
                Ok(grant)
            }
            _ => anonymous(users, &resolved, ip).await,
        }
    } else {
        users.identify(&AuthRequest::new(Action::Api, "", Protocol::Http, ip).with_credentials(given)).await
    };
    let presented = request.headers().contains_key(header::AUTHORIZATION);
    let grant = match grant {
        Ok(grant) => grant,
        Err(denied) => {
            tokio::time::sleep(denied.pause).await;
            tracing::debug!(path = crate::resource::loggable(request.uri().path()), "api: unauthorized request");
            return refuse(settings, &request, &denied);
        }
    };
    let filtered = filters_its_listing(request.method(), request.uri().path());
    let query = request.uri().query().unwrap_or_default();
    let (method, path) = (request.method().as_str(), request.uri().path());
    let allowed = match speaker_of(state, method, path, query) {
        Some(dst) => grant.allows_through(Action::Talk, &dst, Protocol::Http),
        None => permits(&grant, &resolved, filtered, query) && permits_patch(state, &grant, method, path, query),
    };
    if !allowed {
        tracing::debug!(
            user = &*grant.user,
            path = crate::resource::loggable(request.uri().path()),
            "api: the grant does not allow this"
        );
        if by_session {
            return text(StatusCode::FORBIDDEN, "forbidden: this user may not do that");
        }
        if presented {
            // Right or wrong, a credential that does not do it is refused alike.
            tokio::time::sleep(REFUSAL_PAUSE).await;
            return crate::auth::unauthorized(settings, request.headers());
        }
        return refuse(settings, &request, &Denied::ask("credentials required"));
    }
    if by_session {
        request.extensions_mut().insert(crate::login::BySession);
    }
    request.extensions_mut().insert(grant);
    next.run(request).await
}
