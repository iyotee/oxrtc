//! The processes behind a probe: one FFmpeg run with a limit, its reason for
//! failing, and the encoder listing (FFHW1).

use std::collections::BTreeSet;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

use oxrtc_core::BoxFuture;

use super::Engine;
use crate::process::{Launch, command, spawn_as};

/// Longest reason kept for an engine that failed.
pub const WHY_BYTES: usize = 200;

/// The encoder listing is read to this size; a real one is about 30 KiB.
const LISTING_BYTES: usize = 1 << 20;

/// What a probe process came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) ok: bool,
    /// Why not, redacted and cut.
    pub(crate) why: Option<String>,
    /// Killed at its limit.
    pub(crate) timed_out: bool,
}

impl Outcome {
    pub(crate) const OK: Outcome = Outcome { ok: true, why: None, timed_out: false };

    pub(crate) fn failed(why: impl Into<String>) -> Self {
        Self { ok: false, why: Some(cut(&why.into(), WHY_BYTES)), timed_out: false }
    }

    pub(crate) fn killed(limit: Duration) -> Self {
        Self { timed_out: true, ..Self::failed(format!("no answer within {} s, killed", limit.as_secs())) }
    }
}

/// What the prober needs from FFmpeg; the tests put a script in its place.
pub(crate) trait Runner: Send + Sync + 'static {
    /// One probe: FFmpeg with `args`, allowed `engine`'s device, killed after
    /// `limit`.
    fn run(&self, engine: Engine, args: Vec<String>, limit: Duration) -> BoxFuture<'_, Outcome>;

    /// The names of the encoders this FFmpeg has, `None` when it cannot say.
    fn encoders(&self, limit: Duration) -> BoxFuture<'_, Option<BTreeSet<String>>>;
}

/// The operator's FFmpeg.
pub(crate) struct Ffmpeg(pub(crate) Launch);

impl Runner for Ffmpeg {
    fn run(&self, engine: Engine, args: Vec<String>, limit: Duration) -> BoxFuture<'_, Outcome> {
        Box::pin(async move { run_process(&self.0.for_engine(engine), &args, limit).await })
    }

    fn encoders(&self, limit: Duration) -> BoxFuture<'_, Option<BTreeSet<String>>> {
        Box::pin(async move {
            let args = ["-hide_banner".to_owned(), "-encoders".to_owned()];
            let text = read_stdout(&self.0, &args, limit, LISTING_BYTES).await?;
            let names = parse_encoders(&text);
            // A listing with no encoder at all is not a listing.
            (!names.is_empty()).then_some(names)
        })
    }
}

/// The first `max` bytes of `text`, ending on a character boundary.
pub(crate) fn cut(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// Runs FFmpeg with `args` and says whether it exited 0 within `limit`,
/// otherwise its last error lines. A process still running at `limit` is
/// killed with everything it started.
pub(crate) async fn run_process(launch: &Launch, args: &[String], limit: Duration) -> Outcome {
    let mut process = match spawn_as("probe", command(launch, args, Stdio::null(), Stdio::null()), &launch.bin).await {
        Ok(process) => process,
        Err(why) => return Outcome::failed(why),
    };
    let drained = process.child.stderr.take().map(|stderr| tokio::spawn(first_lines(stderr)));
    let waited = tokio::time::timeout(limit, process.child.wait()).await;
    let timed_out = waited.is_err();
    if timed_out {
        process.kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await;
    }
    let said = match drained {
        // The pipe closes with the process; the bound is for a grandchild
        // that kept it.
        Some(drained) => tokio::time::timeout(Duration::from_secs(2), drained).await.ok().and_then(Result::ok),
        None => None,
    };
    match waited {
        Ok(Ok(status)) if status.success() => Outcome::OK,
        Ok(Ok(status)) => Outcome::failed(said.flatten().unwrap_or_else(|| format!("FFmpeg exited with {status}"))),
        Ok(Err(e)) => Outcome::failed(format!("cannot wait for FFmpeg: {e}")),
        Err(_) => Outcome::killed(limit),
    }
}

/// Most of the error output kept to find the cause in.
pub(crate) const KEPT_BYTES: usize = 8192;

/// How many lines the reason is made of.
pub(crate) const WHY_LINES: usize = 4;

/// Reads `stderr` to its end, keeping its first [`KEPT_BYTES`]; what follows
/// is read and dropped, so FFmpeg is never held up on a full pipe. The reason
/// is the first lines, redacted and without context addresses, joined: the
/// first line is the cause, the rest what followed from it.
async fn first_lines(mut stderr: impl tokio::io::AsyncRead + Unpin) -> Option<String> {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = match stderr.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let room = KEPT_BYTES.saturating_sub(kept.len());
        kept.extend_from_slice(chunk.get(..n.min(room)).unwrap_or_default());
    }
    reason_of(&kept)
}

/// The reason an error output gives: its first [`WHY_LINES`] lines, redacted
/// and without context addresses, joined; `None` when it says nothing.
pub(crate) fn reason_of(kept: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(kept);
    let lines: Vec<String> = text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(WHY_LINES)
        .map(|line| crate::process::without_addresses(&oxrtc_core::spec::redact(line)))
        .collect();
    (!lines.is_empty()).then(|| lines.join(" | "))
}

/// FFmpeg's standard output, at most `max` bytes, `None` when it could not be
/// started, did not finish within `limit` or failed.
pub(crate) async fn read_stdout(launch: &Launch, args: &[String], limit: Duration, max: usize) -> Option<String> {
    let mut process =
        spawn_as("probe", command(launch, args, Stdio::null(), Stdio::piped()), &launch.bin).await.ok()?;
    let mut stdout = process.child.stdout.take()?;
    let drained = process.child.stderr.take().map(|stderr| tokio::spawn(first_lines(stderr)));
    let mut text = Vec::new();
    let read = tokio::time::timeout(limit, async {
        let mut chunk = [0u8; 4096];
        loop {
            let n = stdout.read(&mut chunk).await.ok()?;
            if n == 0 {
                return Some(());
            }
            let room = max.saturating_sub(text.len());
            text.extend_from_slice(chunk.get(..n.min(room))?);
            if text.len() >= max {
                return Some(());
            }
        }
    })
    .await;
    let finished = matches!(read, Ok(Some(())));
    let status =
        if finished { tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await.ok() } else { None };
    process.kill();
    if let Some(drained) = drained {
        let _ = tokio::time::timeout(Duration::from_secs(2), drained).await;
    }
    let exited_well = status.is_some_and(|s| s.is_ok_and(|s| s.success()));
    exited_well.then(|| String::from_utf8_lossy(&text).into_owned())
}

/// The encoder names of `ffmpeg -encoders`: after the legend, one line per
/// encoder, six flag characters (`V` video, `A` audio or `S` subtitle first)
/// and the name.
pub(crate) fn parse_encoders(listing: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in listing.lines() {
        let mut words = line.split_whitespace();
        let (Some(flags), Some(name)) = (words.next(), words.next()) else { continue };
        // `V`, `A` or `S`, then frame threads, slice threads, experimental,
        // draws horizontal bands, direct rendering: each its letter or a dot.
        let shape = ['V', 'F', 'S', 'X', 'B', 'D'];
        let mut chars = flags.chars();
        let fits = chars.next().is_some_and(|kind| matches!(kind, 'V' | 'A' | 'S'))
            && shape.iter().skip(1).all(|letter| chars.next().is_some_and(|c| c == '.' || c == *letter))
            && chars.next().is_none();
        if fits && name != "=" {
            names.insert(name.to_owned());
        }
    }
    names
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
