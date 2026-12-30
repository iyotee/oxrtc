//! Asking FFmpeg what it can do, once per factory.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::OnceCell;

use super::{Caps, Listings};
use crate::hardware::run::read_stdout;
use crate::process::Launch;

/// How long one listing may take.
const ASK_LIMIT: Duration = Duration::from_secs(10);

/// The most one listing is read for (FFmpeg 8.0's longest is 38 KB).
pub(crate) const LISTING_BYTES: usize = 256 * 1024;

/// The answer, asked at the first use. A probe that could not read FFmpeg's
/// release (no such program, killed, a listing that is not FFmpeg's) is not
/// kept: the next use asks again, as the program may be installed by then.
#[derive(Debug, Default)]
pub(crate) struct CapsProbe(OnceCell<Arc<Caps>>);

impl CapsProbe {
    /// The answer when it is already known (what the build of a source reads:
    /// it never waits for a process).
    pub(crate) fn get(&self) -> Option<&Arc<Caps>> {
        self.0.get()
    }

    /// The answer, asked now when it is not known yet; `None` when FFmpeg did
    /// not say its release.
    pub(crate) async fn caps(&self, launch: &Launch) -> Option<Arc<Caps>> {
        self.0.get_or_try_init(|| async { ask_all(launch).await.ok_or(()) }).await.ok().cloned()
    }
}

/// One listing: FFmpeg's standard output for `-hide_banner <question>`, bounded
/// in time and in size, `None` when it failed.
async fn ask(launch: &Launch, question: &str) -> Option<String> {
    let args: Vec<String> = ["-hide_banner"].into_iter().chain(question.split(' ')).map(str::to_owned).collect();
    read_stdout(launch, &args, ASK_LIMIT, LISTING_BYTES).await
}

/// The eight commands, side by side.
async fn ask_all(launch: &Launch) -> Option<Arc<Caps>> {
    let (version, encoders, decoders, filters, hwaccels, devices, protocols, hls) = tokio::join!(
        ask(launch, "-version"),
        ask(launch, "-encoders"),
        ask(launch, "-decoders"),
        ask(launch, "-filters"),
        ask(launch, "-hwaccels"),
        ask(launch, "-devices"),
        ask(launch, "-protocols"),
        ask(launch, "-h demuxer=hls"),
    );
    let caps =
        Caps::from_listings(&Listings { version, encoders, decoders, filters, hwaccels, devices, protocols, hls });
    caps.version.as_ref()?;
    tracing::info!(target: "oxrtc::ffmpeg", "{}", caps.summary());
    for warning in caps.warnings() {
        tracing::warn!(target: "oxrtc::ffmpeg", "{warning}");
    }
    Some(Arc::new(caps))
}
