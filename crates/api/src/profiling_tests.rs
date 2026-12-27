//! The request layer's span, read by a layer that collects the names (the
//! profiler itself is proven on the real router in `tests/profiling.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use axum::routing::get;
use tower::ServiceExt;
use tracing::span::Attributes;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::{Layer, registry};

use super::*;

/// Collects the `route` field of every span of the profiler's target.
#[derive(Clone, Default)]
struct Routes(Arc<Mutex<Vec<(String, String)>>>);

struct Reader(String);
impl tracing::field::Visit for Reader {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "route" {
            self.0 = value.to_owned();
        }
    }
    fn record_debug(&mut self, _field: &tracing::field::Field, _value: &dyn std::fmt::Debug) {}
}

impl<S: tracing::Subscriber> Layer<S> for Routes {
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &tracing::span::Id, _ctx: Context<'_, S>) {
        if attrs.metadata().target() == oxrtc_core::prof::PROF_TARGET {
            let mut reader = Reader(String::new());
            attrs.record(&mut reader);
            self.0.lock().unwrap().push((attrs.metadata().name().to_owned(), reader.0));
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_is_named_by_its_route_template_not_its_path() {
    let routes = Routes::default();
    let subscriber = registry().with(routes.clone());
    let _guard = tracing::subscriber::set_default(subscriber);
    let app =
        Router::new().route("/api/hls/{name}/{file}", get(|| async { "ok" })).layer(axum::middleware::from_fn(request));
    for uri in ["/api/hls/cam1/seg1.ts", "/api/hls/cam2/seg9.ts", "/nothing-here"] {
        let response = app.clone().oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
        drop(response);
    }
    let seen = routes.0.lock().unwrap().clone();
    let names: Vec<(&str, &str)> = seen.iter().map(|(n, r)| (n.as_str(), r.as_str())).collect();
    assert_eq!(
        names,
        vec![
            ("api_request", "/api/hls/{name}/{file}"),
            ("api_request", "/api/hls/{name}/{file}"),
            ("api_request", UNMATCHED)
        ],
        "two paths of one route are one name; a client's path never becomes one"
    );
}
