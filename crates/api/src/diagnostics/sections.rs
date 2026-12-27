//! The files of the support bundle (F21D4), each built from what the API
//! already answers, so that the bundle says what the routes say and a secret
//! hidden there is hidden here.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::Duration;

use axum::body::to_bytes;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use oxrtc_core::StreamSnapshot;

use super::mask::Names;
use crate::ApiState;

/// Log lines kept, the last ones.
pub(crate) const LOG_LINES: usize = 2000;
/// Biggest answer of a route read back.
const MAX_READ: usize = 1 << 20;
/// What waits for the FFmpeg summary.
const FFMPEG_WAIT: Duration = Duration::from_secs(5);

/// One file of the bundle.
pub(crate) struct Entry {
    pub(crate) name: &'static str,
    pub(crate) data: Vec<u8>,
}

fn text(name: &'static str, text: String) -> Entry {
    Entry { name, data: text.into_bytes() }
}

/// What a route's handler answers, as text.
async fn read(answer: Response) -> String {
    match to_bytes(answer.into_body(), MAX_READ).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => "unavailable".to_owned(),
    }
}

/// Every line through the process's redaction, then the user names out.
fn clean(names: &Names, body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for line in body.lines() {
        out.push_str(&names.scrub(&oxrtc_core::spec::redact(line)));
        out.push('\n');
    }
    out
}

/// The files, most useful first: a cut keeps the head.
pub(crate) async fn collect(state: &ApiState, addresses: bool) -> Vec<Entry> {
    let (names, config) = match state.effective.as_ref() {
        Some(view) => Names::mask_config(&view.get().to_yaml()),
        None => (Names::default(), "no effective configuration is known to this server\n".to_owned()),
    };
    let mut entries = vec![text("README.txt", readme(addresses))];
    entries.push(text("versions.txt", clean(&names, &versions(state).await)));
    entries.push(text("config.yaml", config));
    entries.push(text("listeners.json", clean(&names, &listeners(state).await)));
    entries.push(text("limits.json", clean(&names, &limits(state).await)));
    let snapshots = snapshots(state);
    entries.push(text("sessions.txt", clean(&names, &sessions(&snapshots, addresses))));
    let (stack_names, stack) = (&names, crate::stack::render(state));
    entries.push(text("stack.txt", clean(stack_names, &stack)));
    entries.push(text("panics.txt", panics()));
    entries.push(text("config-changes.json", clean(&names, &changes(state).await)));
    entries.push(text("metrics.txt", clean(&names, &metrics(state).await)));
    entries.push(text("log.txt", clean(&names, &log(state))));
    entries
}

fn readme(addresses: bool) -> String {
    format!(
        "oxrtc support bundle\n\
         \n\
         Made {} (Unix seconds) by GET /api/v1/diagnostics.\n\
         Every secret is replaced by ***: the configuration's credentials, the user names, and every\n\
         value the server was told is a secret, in every file. Client addresses are {}.\n\
         The bundle is capped at 8 MiB; a file that does not fit ends with a line saying so.\n\
         \n\
         config.yaml       the effective configuration, each value followed by where it came from\n\
         versions.txt      oxrtc, the Rust compiler it was built with, FFmpeg, the system, the CPU count\n\
         listeners.json    the listeners and the pools they are bounded by\n\
         limits.json       the limits and how much of each is used\n\
         sessions.txt      the readers of every stream by kind\n\
         stack.txt         what GET /api/stack says: tasks, threads, sources, FFmpeg processes\n\
         panics.txt        the panic counter and where the last one was\n\
         config-changes.json  the last changes made through the configuration routes\n\
         metrics.txt       the metrics page\n\
         log.txt           the last {LOG_LINES} log lines\n",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        if addresses { "included (you asked ?addresses=1)" } else { "left out (?addresses=1 adds them)" },
    )
}

async fn versions(state: &ApiState) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "oxrtc {}", state.version);
    let _ = writeln!(out, "rustc {}", env!("OXRTC_RUSTC_VERSION"));
    let _ = writeln!(out, "profile {}", if cfg!(debug_assertions) { "debug" } else { "release" });
    let _ = writeln!(out, "os {} {}", std::env::consts::OS, std::env::consts::ARCH);
    let cpus = std::thread::available_parallelism().map_or(0, std::num::NonZero::get);
    let _ = writeln!(out, "cpus {cpus}");
    let _ = writeln!(out, "uptime_seconds {}", crate::control::started().elapsed().as_secs());
    match state.ffmpeg.clone() {
        None => {
            let _ = writeln!(out, "ffmpeg not wired into this server");
        }
        Some(probes) => match tokio::time::timeout(FFMPEG_WAIT, probes.summary()).await {
            Ok(summary) => {
                let _ = writeln!(out, "ffmpeg {}", summary.version.as_deref().unwrap_or("did not answer -version"));
                if let Some(av) = summary.libavformat.as_deref() {
                    let _ = writeln!(out, "libavformat {av}");
                }
                let _ = writeln!(out, "ffmpeg hardware {}", summary.hardware);
            }
            Err(_) => {
                let _ = writeln!(out, "ffmpeg did not answer within {} s", FFMPEG_WAIT.as_secs());
            }
        },
    }
    out
}

async fn listeners(state: &ApiState) -> String {
    match crate::control_v1::listeners::list(State(state.clone())).await {
        Ok(answer) => read(answer).await,
        Err(error) => read(error.into_response()).await,
    }
}

async fn limits(state: &ApiState) -> String {
    match crate::control_v1::limits::list(State(state.clone())).await {
        Ok(answer) => read(answer).await,
        Err(error) => read(error.into_response()).await,
    }
}

async fn changes(state: &ApiState) -> String {
    match crate::config_v1::history::list(State(state.clone())).await {
        Ok(answer) => read(answer).await,
        Err(error) => read(error.into_response()).await,
    }
}

fn snapshots(state: &ApiState) -> Vec<StreamSnapshot> {
    let mut snapshots: Vec<StreamSnapshot> = state.hub.streams().iter().map(|s| s.snapshot()).collect();
    snapshots.sort_by(|a, b| a.name.cmp(&b.name));
    snapshots
}

/// The readers of the streams by kind; with `addresses`, each one's peer.
fn sessions(snapshots: &[StreamSnapshot], addresses: bool) -> String {
    let mut by_kind: BTreeMap<&str, u64> = BTreeMap::new();
    for snapshot in snapshots {
        for consumer in &snapshot.consumers {
            *by_kind.entry(consumer.kind.as_str()).or_default() += 1;
        }
    }
    let mut out = String::from("readers by kind:\n");
    for (kind, count) in &by_kind {
        let _ = writeln!(out, "  {kind} {count}");
    }
    if by_kind.is_empty() {
        out.push_str("  none\n");
    }
    if addresses {
        out.push_str("\nreaders (stream, kind, peer):\n");
        for snapshot in snapshots {
            for consumer in snapshot.consumers.iter().take(200) {
                let peer = consumer.remote.as_deref().unwrap_or("-");
                let _ = writeln!(out, "  {} {} {peer}", snapshot.name, consumer.kind);
            }
        }
    }
    out
}

fn panics() -> String {
    format!(
        "panics {}\nlast panic at {}\n",
        oxrtc_core::panics::count(),
        oxrtc_core::panics::last_location().unwrap_or_else(|| "none".to_owned())
    )
}

async fn metrics(state: &ApiState) -> String {
    match state.metrics_text().await {
        Some(page) => page,
        None => "the metrics page is off (metrics.enabled is false)\n".to_owned(),
    }
}

fn log(state: &ApiState) -> String {
    let Some(ring) = state.logs.as_ref() else { return "this server keeps no log ring\n".to_owned() };
    let all = ring.text();
    let lines: Vec<&str> = all.lines().collect();
    let from = lines.len().saturating_sub(LOG_LINES);
    lines.get(from..).unwrap_or(&[]).join("\n") + "\n"
}
