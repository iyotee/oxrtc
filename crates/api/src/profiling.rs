//! The profiler's span for a request (F21D1, D108): the outermost layer of
//! the router opens `api_request:<route template>` around everything the
//! request does while it is being polled (authentication, the handler, the
//! body it builds), so a capture says which route costs the CPU.
//!
//! The name is the template the route was registered with (`/api/streams`,
//! `/api/hls/{name}/{file}`), never the path a client sent: the templates
//! are a finite set chosen in the source, so a client cannot make a profile
//! grow; a request no route matched is `<unmatched>`. While no capture runs
//! the span is disabled and this layer costs `tracing`'s cached "never"
//! check; the future is the same one either way.

use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;
use tracing::Instrument;

/// The route a request that no route matched is counted under.
const UNMATCHED: &str = "<unmatched>";

pub(crate) async fn request(request: Request, next: Next) -> Response {
    let route = request.extensions().get::<MatchedPath>().map_or(UNMATCHED, MatchedPath::as_str);
    let span = oxrtc_core::prof_span_of!("api_request", route = route);
    next.run(request).instrument(span).await
}

#[cfg(test)]
#[path = "profiling_tests.rs"]
mod tests;
