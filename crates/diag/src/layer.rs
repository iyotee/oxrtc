//! The `tracing` [`Layer`] that turns `prof_span!` sites into a
//! [`crate::table::SpanTable`] while a capture runs.
//!
//! Selection is a per-layer [`Filter`] ([`ProfFilter`], joined with
//! [`Layer::with_filter`]), not a bare `Layer::enabled`: a per-layer filter
//! keeps this layer's own `on_new_span`/`on_enter`/`on_exit`/`on_close` from
//! running at all for a span it refuses.
//!
//! "Profiling off costs next to nothing" is kept the way `tracing` offers
//! it: while no capture runs, the filter answers every call site
//! [`Interest::never`], which `tracing` caches in the call site itself, so
//! a disabled `prof_span!` is that cached check and nothing else (no
//! dispatcher, no filter call: 4 to 9 ns in a release build, `tests/cost.rs`). A cached answer cannot follow a flag that
//! changes at run time by itself, so [`crate::capture::start`] and the end
//! of a capture call `tracing::callsite::rebuild_interest_cache`, which
//! asks every call site again (a few microseconds per call site, twice per
//! capture, never on a hot path). The tempting shortcut,
//! `tracing_subscriber::filter::filter_fn(|m| is_capturing() ...)`,
//! caches its first answer per call site forever and would record nothing
//! once a site had been reached while no capture ran: a test below pins it.

use std::sync::Arc;
use std::time::Instant;

use oxrtc_core::prof::PROF_TARGET;
use tracing::span::{Attributes, Id};
use tracing::subscriber::Interest;
use tracing::{Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{Filtered, LevelFilter};
use tracing_subscriber::layer::{Context, Filter};
use tracing_subscriber::registry::LookupSpan;

/// The span path from the root to this span, cached once in its extensions
/// (ancestors never change, so this is computed only at span creation).
struct PathKey(Arc<[&'static str]>);

/// The name this span has in a path: its own, or `name:route`.
struct Component(&'static str);

/// Reads the `route` field of a span at its creation.
struct RouteVisitor {
    name: &'static str,
    named: Option<&'static str>,
}

impl tracing::field::Visit for RouteVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "route" {
            self.named = Some(crate::intern::name_with_route(self.name, value));
        }
    }

    fn record_debug(&mut self, _field: &tracing::field::Field, _value: &dyn std::fmt::Debug) {}
}

/// Busy time accumulated across every enter/exit pair of one span, until it
/// closes. `depth` counts nested enters of the same span (a recursive
/// `Span::enter`), so only the outermost pair is timed.
#[derive(Default)]
struct Timings {
    entered_at: Option<Instant>,
    depth: u32,
    busy_nanos: u64,
}

/// Builds the layer every binary installs once: `registry().with(oxrtc_diag::layer())`.
pub fn layer<S>() -> Filtered<ProfLayer, ProfFilter, S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    Layer::with_filter(ProfLayer, ProfFilter)
}

/// Accepts the spans of [`PROF_TARGET`] while a capture runs and nothing
/// else; see the module documentation for why it answers per call site.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProfFilter;

impl<S> Filter<S> for ProfFilter {
    fn enabled(&self, metadata: &Metadata<'_>, _ctx: &Context<'_, S>) -> bool {
        metadata.target() == PROF_TARGET && crate::capture::is_capturing()
    }

    fn callsite_enabled(&self, metadata: &'static Metadata<'static>) -> Interest {
        if metadata.target() == PROF_TARGET && crate::capture::is_capturing() {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }
}

/// The layer [`layer`] wraps in its filter; use [`layer`], not this type,
/// outside tests.
#[derive(Debug, Default)]
pub struct ProfLayer;

impl<S> Layer<S> for ProfLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        // A span with a `route` field is named `name:route` (see `intern`).
        let mut route = RouteVisitor { name: span.name(), named: None };
        attrs.record(&mut route);
        let own = route.named.unwrap_or_else(|| span.name());
        // Only PROF_TARGET ancestors: an unrelated span that happens to be a
        // parent (an HTTP request span, say) never joins the path.
        let mut path: Vec<&'static str> = span
            .scope()
            .skip(1)
            .filter(|ancestor| ancestor.metadata().target() == PROF_TARGET)
            .map(|ancestor| ancestor.extensions().get::<Component>().map_or_else(|| ancestor.name(), |c| c.0))
            .collect();
        path.reverse();
        path.push(own);
        let mut extensions = span.extensions_mut();
        extensions.insert(Component(own));
        extensions.insert(PathKey(Arc::from(path)));
        extensions.insert(Timings::default());
    }

    fn on_enter(&self, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let mut extensions = span.extensions_mut();
        if let Some(timings) = extensions.get_mut::<Timings>() {
            if timings.depth == 0 {
                timings.entered_at = Some(Instant::now());
            }
            timings.depth = timings.depth.saturating_add(1);
        }
    }

    fn on_exit(&self, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let mut extensions = span.extensions_mut();
        let Some(timings) = extensions.get_mut::<Timings>() else { return };
        timings.depth = timings.depth.saturating_sub(1);
        if timings.depth == 0
            && let Some(entered_at) = timings.entered_at.take()
        {
            let elapsed = u64::try_from(entered_at.elapsed().as_nanos()).unwrap_or(u64::MAX);
            timings.busy_nanos = timings.busy_nanos.saturating_add(elapsed);
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else { return };
        let extensions = span.extensions();
        if let (Some(path), Some(timings)) = (extensions.get::<PathKey>(), extensions.get::<Timings>()) {
            crate::capture::record(&path.0, timings.busy_nanos);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::PoisonError;
    use std::thread;
    use std::time::Duration;

    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::registry;

    use super::*;
    use crate::test_lock::ONLY_ONE_CAPTURE_TEST_AT_A_TIME as EXCLUSIVE;

    fn with_capturing_subscriber<R>(body: impl FnOnce() -> R) -> R {
        let subscriber = registry().with(layer());
        tracing::subscriber::with_default(subscriber, body)
    }

    fn total_of(table: &crate::SpanTable, path: &[&str]) -> Option<crate::Entry> {
        table.iter().find(|(p, _)| *p == path).map(|(_, e)| e)
    }

    #[test]
    fn nested_spans_total_within_5_percent_of_wall_time() {
        let _exclusive = EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner);
        let (table, wall) = with_capturing_subscriber(|| {
            let guard = crate::capture::start().expect("the only capture of this test");
            let started = Instant::now();
            {
                let _outer = oxrtc_core::prof_span!("outer");
                thread::sleep(Duration::from_millis(30));
                {
                    let _inner = oxrtc_core::prof_span!("inner");
                    thread::sleep(Duration::from_millis(30));
                }
            }
            let wall = started.elapsed();
            let (table, elapsed) = guard.stop();
            assert!(elapsed >= wall, "the capture's own clock never reads less than what it wrapped");
            (table, wall)
        });
        // The outer span stays entered while the inner one runs, so its total
        // is both sleeps; its own time (what `rows` reports) is the first
        // sleep, and the two own times add up to the wall time.
        let rows = table.rows();
        let outer = rows.iter().find(|r| r.path == ["outer"]).expect("the outer path was recorded");
        let inner = rows.iter().find(|r| r.path == ["outer", "inner"]).expect("the nested path was recorded");
        let wall_nanos = u64::try_from(wall.as_nanos()).expect("a short wall time");
        assert!(outer.total_nanos >= inner.total_nanos);
        let own = outer.self_nanos + inner.self_nanos;
        assert!(
            own.abs_diff(wall_nanos) <= wall_nanos / 20,
            "own times {own} ns should be within 5% of the wall time {wall_nanos} ns"
        );
        assert!(inner.self_nanos >= 25_000_000, "the inner sleep is a full 30 ms: {} ns", inner.self_nanos);
    }

    #[test]
    fn disabled_outside_a_capture_records_nothing() {
        let _exclusive = EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner);
        with_capturing_subscriber(|| {
            assert!(!crate::capture::is_capturing());
            {
                let _p = oxrtc_core::prof_span!("never_captured");
            }
            // A capture that starts afterwards must not find it.
            let guard = crate::capture::start().expect("no capture is running");
            let (table, _) = guard.stop();
            assert!(total_of(&table, &["never_captured"]).is_none());
        });
    }

    /// The defect the module documentation names: a call site reached while
    /// no capture ran must still be recorded by the next capture.
    #[test]
    fn a_site_reached_before_the_capture_is_recorded_by_it() {
        let _exclusive = EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner);
        with_capturing_subscriber(|| {
            let hot_path = || {
                let _p = oxrtc_core::prof_span!("reached_twice");
            };
            hot_path(); // registers the call site while no capture runs
            hot_path();
            let guard = crate::capture::start().expect("no capture is running");
            hot_path();
            hot_path();
            hot_path();
            let (table, _) = guard.stop();
            assert_eq!(total_of(&table, &["reached_twice"]).map(|e| e.count), Some(3));
            // And the capture's end switches the site off again.
            let guard = crate::capture::start().expect("a new capture starts");
            let (table, _) = guard.stop();
            hot_path();
            assert!(total_of(&table, &["reached_twice"]).is_none());
            let guard = crate::capture::start().expect("a third capture starts");
            let (table, _) = guard.stop();
            assert!(table.is_empty(), "a span run after the capture ended is not counted in the next");
        });
    }

    #[test]
    fn a_route_field_names_the_span_and_its_children_inherit_it() {
        let _exclusive = EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner);
        with_capturing_subscriber(|| {
            let guard = crate::capture::start().expect("no capture is running");
            {
                let request = oxrtc_core::prof_span_of!("layer_test_request", route = "/api/streams").entered();
                let _inner = oxrtc_core::prof_span!("layer_test_inner");
                drop(request);
            }
            let (table, _) = guard.stop();
            assert_eq!(total_of(&table, &["layer_test_request:/api/streams"]).map(|e| e.count), Some(1));
            assert_eq!(
                total_of(&table, &["layer_test_request:/api/streams", "layer_test_inner"]).map(|e| e.count),
                Some(1)
            );
        });
    }

    #[test]
    fn a_span_entered_twice_is_timed_once() {
        let _exclusive = EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner);
        with_capturing_subscriber(|| {
            let guard = crate::capture::start().expect("no capture is running");
            let span = tracing::span!(target: PROF_TARGET, tracing::Level::TRACE, "recursive");
            {
                let _a = span.enter();
                let _b = span.enter();
                thread::sleep(Duration::from_millis(20));
            }
            drop(span);
            let (table, _) = guard.stop();
            let entry = total_of(&table, &["recursive"]).expect("recorded");
            assert_eq!(entry.count, 1);
            assert!(entry.busy_nanos < 35_000_000, "20 ms of sleep counted once, not twice: {} ns", entry.busy_nanos);
        });
    }

    #[test]
    fn other_targets_and_other_threads_are_handled() {
        let _exclusive = EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner);
        let subscriber = std::sync::Arc::new(registry().with(layer()));
        let dispatch = tracing::Dispatch::new(subscriber);
        tracing::dispatcher::with_default(&dispatch, || {
            let guard = crate::capture::start().expect("no capture is running");
            {
                // A span of another target is neither recorded nor part of a path.
                let _other = tracing::info_span!("http_request").entered();
                let _mine = oxrtc_core::prof_span!("under_http");
            }
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    let dispatch = dispatch.clone();
                    thread::spawn(move || {
                        tracing::dispatcher::with_default(&dispatch, || {
                            for _ in 0..10 {
                                let _p = oxrtc_core::prof_span!("worker_loop");
                            }
                        });
                    })
                })
                .collect();
            for worker in workers {
                worker.join().expect("a worker thread");
            }
            let (table, _) = guard.stop();
            assert_eq!(total_of(&table, &["under_http"]).map(|e| e.count), Some(1));
            assert_eq!(total_of(&table, &["worker_loop"]).map(|e| e.count), Some(40), "four threads' tables merge");
            assert_eq!(table.len(), 2);
        });
    }
}
