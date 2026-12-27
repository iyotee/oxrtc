//! A scrape costs a walk over every session and a page of text; ten
//! scrapers (Prometheus, a dashboard, a person holding F5) must not cost ten
//! walks. [`Scraper`] renders one page at a time and hands the page it made
//! within the last `cache_ms` to whoever asks for the same thing.
//!
//! The collection closure is synchronous (a collector reads counters and
//! locks nothing for long); the lock around it is an async mutex, so a waiting
//! scrape parks instead of holding a worker thread.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::builder::{Losses, Page};
use crate::query::Query;
use crate::text::{Format, render};

/// Longest `metrics.cache_ms`.
pub const MAX_CACHE_MS: u64 = 60_000;
/// Distinct pages kept at once (a format and a query each).
pub const MAX_ENTRIES: usize = 16;
/// Pages smaller than this are never compressed.
pub const MIN_GZIP_BYTES: usize = 512;
/// Seconds between two warnings that a page was full.
const WARN_EVERY: Duration = Duration::from_secs(60);

/// One finished page.
#[derive(Debug)]
pub struct Rendered {
    /// The `Content-Type` of [`Self::body`].
    pub content_type: &'static str,
    /// The page.
    pub body: Vec<u8>,
    /// What was refused while building it.
    pub losses: Losses,
    gzipped: OnceLock<Option<Vec<u8>>>,
}

impl Rendered {
    /// The page as it was built.
    #[must_use]
    pub fn new(content_type: &'static str, body: Vec<u8>, losses: Losses) -> Self {
        Self { content_type, body, losses, gzipped: OnceLock::new() }
    }

    /// The page compressed, made once whoever asks (the first caller pays,
    /// from a blocking thread if the page is large): `None` when the page is
    /// under [`MIN_GZIP_BYTES`] or compression did not make it smaller.
    #[must_use]
    pub fn gzip(&self) -> Option<&[u8]> {
        self.gzipped
            .get_or_init(|| {
                if self.body.len() < MIN_GZIP_BYTES {
                    return None;
                }
                crate::gzip::compress(&self.body).filter(|z| z.len() < self.body.len())
            })
            .as_deref()
    }
}

/// Whether a warning made at `last` has been silent for a minute.
fn warning_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|w| now.duration_since(w) >= WARN_EVERY)
}

struct Entry {
    key: (Format, String),
    made: Instant,
    page: Arc<Rendered>,
}

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    last_warning: Option<Instant>,
}

/// Renders and shares scrape pages.
pub struct Scraper {
    ttl: Duration,
    state: Mutex<State>,
}

impl Scraper {
    /// A scraper that shares a page for `cache_ms` milliseconds (0 to
    /// [`MAX_CACHE_MS`]; 0 still renders one page at a time).
    #[must_use]
    pub fn new(cache_ms: u64) -> Self {
        Self { ttl: Duration::from_millis(cache_ms.min(MAX_CACHE_MS)), state: Mutex::new(State::default()) }
    }

    /// The page for `format` and `query`: the one rendered within the cache
    /// time when there is one, else the result of `build` (called at most
    /// once, with the lock held, so concurrent callers wait for it and then
    /// share it).
    pub async fn scrape<F>(&self, format: Format, query: &Query, build: F) -> Arc<Rendered>
    where
        F: FnOnce(&Query) -> Page,
    {
        let key = (format, query.cache_key());
        let mut state = self.state.lock().await;
        let now = Instant::now();
        state.entries.retain(|e| now.duration_since(e.made) < self.ttl);
        if let Some(hit) = state.entries.iter().find(|e| e.key == key) {
            return Arc::clone(&hit.page);
        }
        let page = build(query);
        let rendered = Arc::new(Rendered::new(format.content_type(), render(&page, format), page.losses));
        if page.losses.dropped > 0 && warning_due(state.last_warning, now) {
            state.last_warning = Some(now);
            tracing::warn!(
                dropped = page.losses.dropped,
                "the metrics page is full: series were left out (raise metrics.max_series or turn metrics.sessions off)"
            );
        }
        if !self.ttl.is_zero() {
            if state.entries.len() >= MAX_ENTRIES {
                state.entries.remove(0);
            }
            state.entries.push(Entry { key, made: now, page: Arc::clone(&rendered) });
        }
        rendered
    }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
