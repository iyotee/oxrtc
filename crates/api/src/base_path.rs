//! `api.base_path` (D62): the API and the web interface served under a
//! prefix, as go2rtc's `base_path` does it - `/rtc` for `/rtc/api/streams` -
//! and nothing outside it: a request for any other path is `404`, one for the
//! prefix itself is sent to it with a slash (the pages' links are relative).
//!
//! The prefix is taken off the request before the router sees it, so every
//! route, layer and test of the router is the same with or without one.

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use tower::ServiceExt;

/// `inner` under `base` (not empty, normalised: `/rtc`).
/// The request's URI before the base path was taken off it.
#[derive(Debug, Clone)]
pub(crate) struct WrittenUri(pub(crate) Uri);

pub(crate) fn mount(inner: Router, base: &str) -> Router {
    let base: std::sync::Arc<str> = base.into();
    Router::new().fallback(move |request: Request| {
        let (inner, base) = (inner.clone(), base.clone());
        async move { serve(inner, &base, request).await }
    })
}

async fn serve(inner: Router, base: &str, mut request: Request) -> Response {
    // What the client wrote, for what signs or echoes it (HTTP Digest signs
    // the whole target; the ONVIF device advertises under the base path).
    let original = WrittenUri(request.uri().clone());
    request.extensions_mut().insert(original);
    let path = request.uri().path();
    let Some(rest) = path.strip_prefix(base) else { return not_found() };
    let query = request.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    if rest.is_empty() {
        let mut response = StatusCode::PERMANENT_REDIRECT.into_response();
        if let Ok(location) = HeaderValue::from_str(&format!("{base}/{query}")) {
            response.headers_mut().insert(header::LOCATION, location);
        }
        return response;
    }
    if !rest.starts_with('/') {
        // `/rtcetera` is not under `/rtc`.
        return not_found();
    }
    let mut parts = request.uri().clone().into_parts();
    match format!("{rest}{query}").parse() {
        Ok(path_and_query) => parts.path_and_query = Some(path_and_query),
        Err(_) => return not_found(),
    }
    match Uri::from_parts(parts) {
        Ok(uri) => *request.uri_mut() = uri,
        Err(_) => return not_found(),
    }
    match inner.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

fn not_found() -> Response {
    crate::routes::text(StatusCode::NOT_FOUND, "not found").into_response()
}
