//! What the API knows of itself, for `/metrics` (F21O3, D166): requests by
//! route template and status class, how long each route takes to answer, the
//! requests in flight, the sockets and responses held against their bounds,
//! the web interface's logins.
//!
//! Routes are named by the template they were registered with (the same
//! rule as the profiler's span, `profiling.rs`), never by the path a client
//! sent, so a client cannot make the labels grow; at most [`MAX_ROUTES`]
//! distinct pairs are kept and the rest are counted under `<other>`.
//! Latency is the time to the response head: a `stream.mp4` is counted when
//! it starts to answer, not when it ends hours later.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use oxrtc_metrics::{Builder, Histogram};

use crate::ApiState;

/// Most (route, status class) pairs kept.
pub(crate) const MAX_ROUTES: usize = 512;

/// The route a request that no route matched is counted under.
const UNMATCHED: &str = "<unmatched>";

/// Where the pairs past the cap are counted.
const OTHER: &str = "<other>";

/// Upper bounds, in seconds, of the latency buckets.
const BOUNDS: [f64; 13] = [0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];

#[derive(Clone)]
struct Entry {
    requests: u64,
    counts: [u64; BOUNDS.len() + 1],
    seconds: f64,
}

/// The API's counters.
#[derive(Default)]
pub(crate) struct ApiStats {
    routes: Mutex<HashMap<(String, &'static str), Entry>>,
    in_flight: AtomicU64,
}

impl std::fmt::Debug for ApiStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiStats").field("in_flight", &self.in_flight.load(Ordering::Relaxed)).finish()
    }
}

/// `2xx`, `3xx`...: a status as the class a dashboard groups it by.
fn class(status: u16) -> &'static str {
    match status {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        _ => "5xx",
    }
}

/// Counts one request in flight until dropped.
struct Flying<'a>(&'a AtomicU64);

impl<'a> Flying<'a> {
    fn new(counter: &'a AtomicU64) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter)
    }
}

impl Drop for Flying<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ApiStats {
    pub(crate) fn record(&self, route: &str, status: u16, seconds: f64) {
        let class = class(status);
        let bucket = BOUNDS.iter().position(|b| seconds <= *b).unwrap_or(BOUNDS.len());
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        let key = if routes.len() >= MAX_ROUTES && !routes.contains_key(&(route.to_owned(), class)) {
            (OTHER.to_owned(), class)
        } else {
            (route.to_owned(), class)
        };
        let entry =
            routes.entry(key).or_insert_with(|| Entry { requests: 0, counts: [0; BOUNDS.len() + 1], seconds: 0.0 });
        entry.requests = entry.requests.saturating_add(1);
        if let Some(count) = entry.counts.get_mut(bucket) {
            *count = count.saturating_add(1);
        }
        entry.seconds += seconds;
    }

    /// The families of the API's own requests.
    pub(crate) fn collect(&self, out: &mut Builder) {
        let routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut sorted: Vec<(&(String, &'static str), &Entry)> = routes.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        for ((route, class), entry) in &sorted {
            out.counter(
                "oxrtc_api_requests_total",
                "API requests answered, by route template and status class.",
                &[("route", route), ("code", class)],
                entry.requests,
            );
        }
        // The histogram of a route adds its status classes.
        let mut merged: Vec<(&str, [u64; BOUNDS.len() + 1], f64)> = Vec::new();
        for ((route, _), entry) in &sorted {
            match merged.last_mut() {
                Some((last, counts, seconds)) if *last == route.as_str() => {
                    for (sum, add) in counts.iter_mut().zip(entry.counts) {
                        *sum = sum.saturating_add(add);
                    }
                    *seconds += entry.seconds;
                }
                _ => merged.push((route.as_str(), entry.counts, entry.seconds)),
            }
        }
        for (route, counts, seconds) in &merged {
            if let Some(histogram) = Histogram::from_parts(&BOUNDS, counts, *seconds) {
                out.histogram(
                    "oxrtc_api_request_duration_seconds",
                    "Time from a request's arrival to its response head, by route template.",
                    &[("route", route)],
                    &histogram,
                );
            }
        }
        drop(routes);
        out.gauge(
            "oxrtc_api_requests_in_flight",
            "API requests being answered now (a streaming response counts until its head is sent).",
            &[],
            self.in_flight.load(Ordering::Relaxed),
        );
    }
}

/// The layer that counts and times a request, outside everything but the
/// profiler's span.
pub(crate) async fn request(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    if state.metrics.is_none() {
        return next.run(request).await;
    }
    let route = request.extensions().get::<MatchedPath>().map_or(UNMATCHED, MatchedPath::as_str).to_owned();
    let _flying = Flying::new(&state.stats.in_flight);
    let started = Instant::now();
    let response = next.run(request).await;
    state.stats.record(&route, response.status().as_u16(), started.elapsed().as_secs_f64());
    response
}

impl ApiState {
    /// The families of this API: its requests, its sockets and responses
    /// against their bounds, its logins.
    pub fn collect_api(&self, out: &mut Builder) {
        self.stats.collect(out);
        for (what, slots) in [("ws", &self.sockets), ("mp4", &self.mp4), ("y4m", &self.y4m)] {
            out.gauge(
                "oxrtc_api_slots_used",
                "Open responses or sockets of a kind that holds slots.",
                &[("kind", what)],
                slots.used() as u64,
            );
            out.gauge("oxrtc_api_slots_max", "Their bound.", &[("kind", what)], slots.max() as u64);
        }
        out.gauge(
            "oxrtc_api_web_sessions",
            "Login sessions of the web interface open now.",
            &[],
            self.sessions.len(Instant::now()) as u64,
        );
    }
}

#[cfg(test)]
#[path = "metrics_api_tests.rs"]
mod tests;
