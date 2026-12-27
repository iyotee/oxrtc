//! `GET /api/stack` (F21D4): go2rtc's route, the answer to "what is this
//! server doing, and what is stuck".
//!
//! go2rtc dumps its goroutines (`runtime.Stack`, a 64 KiB buffer, ending with
//! `Total: N, Skipped: M`). oxrtc has tasks, not goroutines, and names the
//! long-lived ones ([`oxrtc_core::tasks`]), so the text says more than a
//! goroutine dump does: the tasks by kind with the oldest ones and their
//! labels, the threads with their CPU time where the system says it, the
//! runtime's numbers, every stream's sources with their state and the age of
//! their last frame (a stuck source is a last frame age that only grows), the
//! FFmpeg processes with their role, the connections by kind and the panic
//! counter. It ends with `Total: N tasks, M threads`, as go2rtc's ends with
//! its goroutine count.
//!
//! Plain text, `Cache-Control: no-store`, behind the API's authentication
//! (go2rtc answers any caller when it has no credential; oxrtc's API never
//! has none unless the file says so). Nothing in it is input: a task label is
//! a kind, a stream name and an index, a source is its scheme and never its
//! address, a failure text is redacted and cut.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use oxrtc_core::StreamSnapshot;

use crate::ApiState;

/// Oldest tasks listed.
const OLDEST_TASKS: usize = 40;
/// Streams listed, and sources of each.
const MAX_STREAMS: usize = 200;
const MAX_SOURCES: usize = 8;
/// Threads listed.
const MAX_THREADS: usize = 200;
/// Longest failure text shown.
const MAX_ERROR_CHARS: usize = 120;

/// `GET /api/stack`.
pub(crate) async fn stack(State(state): State<ApiState>) -> Response {
    let body = tokio::task::spawn_blocking(move || render(&state)).await.unwrap_or_default();
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        body,
    )
        .into_response()
}

fn printable(text: &str, max: usize) -> String {
    oxrtc_core::spec::redact(text).chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect()
}

fn seconds(age: Duration) -> String {
    format!("{:.1}s", age.as_secs_f64())
}

/// The whole text. Public to the crate: the support bundle holds it too.
pub(crate) fn render(state: &ApiState) -> String {
    let mut out = String::with_capacity(8 * 1024);
    let census = oxrtc_core::tasks::census(OLDEST_TASKS);
    let runtime = oxrtc_core::tasks::runtime_numbers();
    let table = state.process.as_ref().and_then(|p| p.thread_table());
    let threads = state.process.as_ref().and_then(|p| p.threads());

    let _ = writeln!(out, "oxrtc {} stack, up {}", state.version, seconds(crate::control::started().elapsed()));

    let _ = writeln!(out, "\ntasks by kind:");
    for (kind, count) in &census.by_kind {
        let _ = writeln!(out, "  {kind} {count}");
    }
    if census.by_kind.is_empty() {
        let _ = writeln!(out, "  none");
    }
    let _ = writeln!(out, "\noldest tasks (up to {OLDEST_TASKS}):");
    for row in &census.oldest {
        let _ = writeln!(out, "  {:>10} {} {}", seconds(row.age), row.kind, row.label);
    }
    if census.unlisted > 0 {
        let _ = writeln!(
            out,
            "  {} more tasks are counted and not listed (the census holds {})",
            census.unlisted,
            oxrtc_core::tasks::CENSUS_CAP
        );
    }

    let _ = writeln!(out, "\nruntime:");
    match runtime {
        Some(r) => {
            let _ = writeln!(
                out,
                "  workers {}, alive tasks {}, global queue {}",
                r.workers, r.alive_tasks, r.global_queue
            );
        }
        None => {
            let _ = writeln!(out, "  not on a runtime");
        }
    }

    let thread_total = write_threads(&mut out, table.as_deref(), threads.as_deref(), runtime.map(|r| r.workers));

    let _ = writeln!(out, "\npanics: {}", oxrtc_core::panics::count());
    let _ = writeln!(
        out,
        "last panic at: {}",
        oxrtc_core::panics::last_location().map_or_else(|| "none".to_owned(), |at| printable(&at, 200))
    );

    let mut snapshots: Vec<StreamSnapshot> = state.hub.streams().iter().map(|s| s.snapshot()).collect();
    snapshots.sort_by(|a, b| a.name.cmp(&b.name));
    write_streams(&mut out, &snapshots);

    let (children, unlisted) = oxrtc_core::children::list();
    let _ = writeln!(out, "\nffmpeg processes: {}", children.len() as u64 + unlisted);
    for child in &children {
        let _ = writeln!(out, "  pid {} {} up {}", child.pid, child.role, seconds(child.age));
    }
    if unlisted > 0 {
        let _ = writeln!(out, "  {unlisted} more are counted and not listed");
    }

    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    for snapshot in &snapshots {
        for consumer in &snapshot.consumers {
            *by_kind.entry(printable(&consumer.kind, 32)).or_default() += 1;
        }
    }
    let _ = writeln!(out, "\nconnections by kind (readers of streams):");
    for (kind, count) in &by_kind {
        let _ = writeln!(out, "  {kind} {count}");
    }
    if by_kind.is_empty() {
        let _ = writeln!(out, "  none");
    }

    let _ = writeln!(out, "\nTotal: {} tasks, {thread_total} threads", census.total);
    out
}

/// The thread table; returns the number of threads, or the runtime's workers
/// where the system does not list them (said in the text).
fn write_threads(
    out: &mut String,
    table: Option<&[crate::ThreadRow]>,
    by_name: Option<&[(String, u64)]>,
    workers: Option<usize>,
) -> u64 {
    let _ = writeln!(out, "\nthreads:");
    if let Some(rows) = table {
        let _ = writeln!(out, "  {:>8} {:>10}  name", "id", "cpu");
        for row in rows.iter().take(MAX_THREADS) {
            let cpu = row.cpu_seconds.map_or_else(|| "-".to_owned(), |s| format!("{s:.2}s"));
            let _ = writeln!(out, "  {:>8} {cpu:>10}  {}", row.id, printable(&row.name, 64));
        }
        if rows.len() > MAX_THREADS {
            let _ = writeln!(out, "  and {} more", rows.len() - MAX_THREADS);
        }
        return rows.len() as u64;
    }
    if let Some(named) = by_name {
        for (name, count) in named {
            let _ = writeln!(out, "  {count} {}", printable(name, 64));
        }
        return named.iter().map(|(_, n)| n).sum();
    }
    let workers = workers.unwrap_or(0);
    let _ = writeln!(out, "  this system does not list the process's threads; the total counts the runtime's workers");
    workers as u64
}

fn write_streams(out: &mut String, snapshots: &[StreamSnapshot]) {
    let _ = writeln!(out, "\nstreams: {}", snapshots.len());
    for snapshot in snapshots.iter().take(MAX_STREAMS) {
        let _ = writeln!(
            out,
            "  {} sources {} readers {}",
            printable(&snapshot.name, 64),
            snapshot.sources.len(),
            snapshot.consumers.len()
        );
        for (index, source) in snapshot.sources.iter().take(MAX_SOURCES).enumerate() {
            let scheme = source.url.split(':').next().unwrap_or("");
            let last = source.last_frame_age.map_or_else(|| "never".to_owned(), |age| format!("{} ago", seconds(age)));
            let mut line = format!(
                "    #{index} {} state {} last frame {last} frames {} failures {} demand {}",
                printable(scheme, 16),
                source.state.as_str(),
                source.frames,
                source.failures,
                source.demand
            );
            if let Some(error) = &source.last_error {
                let _ = write!(line, " last error: {}", printable(error, MAX_ERROR_CHARS));
            }
            let _ = writeln!(out, "{line}");
        }
        if snapshot.sources.len() > MAX_SOURCES {
            let _ = writeln!(out, "    and {} more sources", snapshot.sources.len() - MAX_SOURCES);
        }
    }
    if snapshots.len() > MAX_STREAMS {
        let _ = writeln!(out, "  and {} more streams", snapshots.len() - MAX_STREAMS);
    }
}
