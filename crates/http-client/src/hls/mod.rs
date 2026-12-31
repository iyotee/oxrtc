//! An HLS source, live or on demand: the engine of N-HLS-SRC (HSEN3).
//!
//! [`run`] reads the source's URL, takes the variant [`select`] chooses when it
//! is a master, and then runs three loops side by side until the run fails or
//! the playlist ends:
//!
//! - [`follow`]: reloads the media playlist at the cadence of RFC 8216 6.3.4,
//!   merges the reloads in a [`Window`](oxrtc_hls_playlist::Window) and names
//!   each new segment once;
//! - [`feed`]: fetches the named segments, their initialisation sections and
//!   keys, in order with a few in flight, and hands the bytes to the
//!   [`SegmentReader`](oxrtc_hls_media::SegmentReader);
//! - [`pacer`]: publishes the frames at media speed, so that a segment that
//!   arrives at once reaches a viewer as a camera's pictures do.
//!
//! The playlist and segment layers do the reading; nothing here looks into a
//! playlist or a segment. A URL is never written to a log: a line names a
//! segment by its number.

mod driver;
mod feed;
mod follow;
mod load;
mod pacer;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{ProducerSink, SourceError, SourceSpec, SpecError};
use oxrtc_hls_playlist::{Overrides, Playlist, select};
use tokio::sync::mpsc;
use tracing::warn;

pub(crate) use driver::HlsDriver;

use crate::client::{Client, Request};
use crate::reply::Kind;

/// Frames the feed may run ahead of the pacer: at 25 pictures and 47 sounds a
/// second, about a dozen seconds.
const FRAMES_AHEAD: usize = 1024;
/// Segments named and not yet asked for.
const JOBS_AHEAD: usize = 64;
/// Segments asked for at once unless `#prefetch` says otherwise.
pub(crate) const PREFETCH: usize = 2;
/// The shortest time between two reloads of a playlist. go2rtc reloads every
/// second whatever the playlist says.
pub(crate) const RELOAD_MIN: Duration = Duration::from_millis(500);

/// Where a live playlist is joined (`#start=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StartAt {
    /// The newest segments that together last at most two target durations:
    /// close to the edge, with one segment of reserve.
    #[default]
    Live,
    /// The oldest segment of the window, as go2rtc does.
    Oldest,
    /// This many segments back from the edge.
    Back(u32),
}

/// How one HLS source is read.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    pub(crate) start: StartAt,
    pub(crate) prefetch: usize,
    pub(crate) reload_min: Duration,
    /// `#variant`, `#bandwidth`, `#resolution`, `#audio`, `#video`.
    pub(crate) overrides: Overrides,
}

impl Settings {
    /// Reads the source's fragments.
    pub(crate) fn from_spec(spec: &SourceSpec) -> Result<Self, SpecError> {
        let invalid = |why: &str| SpecError::Invalid(why.to_owned());
        let start = match spec.fragment("start") {
            None | Some("live") => StartAt::Live,
            Some("oldest") => StartAt::Oldest,
            Some(back) => back
                .parse()
                .ok()
                .filter(|back| (1..=1000).contains(back))
                .map(StartAt::Back)
                .ok_or_else(|| invalid("#start is live, oldest or a number of segments from 1 to 1000"))?,
        };
        let overrides = Overrides::from_options(spec.fragments()).map_err(|e| invalid(e.0))?;
        Ok(Self { start, prefetch: PREFETCH, reload_min: RELOAD_MIN, overrides })
    }
}

/// What the loops of one run tell each other.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// The playlist's target duration, in microseconds; 0 before it is known.
    target_us: AtomicU64,
    /// Why the last segment or reload failed: what a stall is reported as when
    /// no picture ever came.
    last_error: Mutex<Option<SourceError>>,
}

impl Shared {
    pub(crate) fn set_target(&self, target_us: u64) {
        self.target_us.store(target_us, Ordering::Relaxed);
    }

    pub(crate) fn target(&self) -> Duration {
        Duration::from_micros(self.target_us.load(Ordering::Relaxed))
    }

    pub(crate) fn failed(&self, error: SourceError) {
        *self.last_error.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
    }

    pub(crate) fn take_error(&self) -> Option<SourceError> {
        self.last_error.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The longest wait for new media: three target durations and ten seconds, and
/// never less than the source's `#timeout`.
pub(crate) fn stall_window(timeout: Duration, target: Duration) -> Duration {
    timeout.max(target.saturating_mul(3).saturating_add(Duration::from_secs(10)))
}

/// Whether a `Content-Type` names an HLS playlist.
pub(crate) fn is_playlist_type(content_type: Option<&str>) -> bool {
    let media = content_type.unwrap_or_default().split(';').next().unwrap_or_default().trim();
    ["application/vnd.apple.mpegurl", "application/x-mpegurl", "audio/mpegurl", "audio/x-mpegurl"]
        .iter()
        .any(|known| media.eq_ignore_ascii_case(known))
}

/// Whether a body begins as an HLS playlist does.
pub(crate) fn is_playlist_body(body: &[u8]) -> bool {
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    body.trim_ascii_start().starts_with(b"#EXTM3U")
}

/// Whether a URL path ends as a playlist's does.
pub(crate) fn is_playlist_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".m3u8") || lower.ends_with(".m3u")
}

/// One run of an HLS source.
///
/// # Errors
///
/// Why the run is over: [`SourceError::Ended`] for a playlist that ended.
pub(crate) async fn run(
    client: &Client,
    home: &url::Url,
    settings: &Settings,
    shared: &Shared,
    timeout: Duration,
    sink: &ProducerSink,
) -> Result<(), SourceError> {
    let mut first = load::load(client, home, &Request::new(Kind::Playlist), None).await?;
    // The URL the reloads ask for, and the class its URL came from.
    let mut media_url = home.clone();
    let mut reference = None;
    if let load::Loaded::Playlist(playlist) = &first.body
        && let Playlist::Master(master) = playlist.as_ref()
    {
        let chosen = select(master, &settings.overrides).map_err(|e| SourceError::Declined(e.to_string()))?;
        if chosen.audio.is_some() {
            warn!("hls: the sound of this variant is a separate rendition, which is not read yet");
        }
        let variant = master.variants.get(chosen.variant).ok_or_else(|| no_media("no variant to read"))?;
        media_url = load::resolve(&first.url, &variant.uri).ok_or_else(|| no_media("the variant's URI"))?;
        reference = first.class;
        let request = Request { reference, ..Request::new(Kind::Playlist) };
        first = load::load(client, &media_url, &request, Some(master)).await?;
        if !matches!(&first.body, load::Loaded::Playlist(p) if matches!(p.as_ref(), Playlist::Media(_))) {
            return Err(no_media("the variant is not a media playlist"));
        }
    }
    let (jobs_tx, jobs_rx) = mpsc::channel(JOBS_AHEAD);
    let (frames_tx, frames_rx) = mpsc::channel(FRAMES_AHEAD);
    tokio::try_join!(
        follow::follow(client, settings, shared, follow::Source { url: media_url, reference }, first, jobs_tx),
        feed::feed(client, settings.prefetch, shared, jobs_rx, frames_tx),
        pacer::publish(sink, shared, timeout, frames_rx),
    )?;
    Err(SourceError::Ended)
}

fn no_media(what: &str) -> SourceError {
    SourceError::Protocol(format!("hls: {what}"))
}
