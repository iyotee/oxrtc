//! The segments, in playlist order: fetched a few at a time, read one after
//! the other, their frames handed to the pacer.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesOrdered;
use oxrtc_core::{SourceError, TrackInfo};
use oxrtc_hls_media::{Event, Format, MediaFrame, ResolvedKey, SegmentCtx, SegmentReader, Skip};
use oxrtc_hls_playlist::KeyMethod;
use oxrtc_net::Class;
use tokio::sync::mpsc::{Receiver, Sender};
use tracing::{debug, warn};
use url::Url;

use super::Shared;
use crate::client::{Client, Request};
use crate::ranges::ByteRange;
use crate::reply::Kind;

/// How long after a failed request it is made again, once and then once more.
const RETRIES: [Duration; 2] = [Duration::from_millis(200), Duration::from_secs(1)];
/// Keys kept for a run; an origin that rotates more often has its oldest ones
/// asked again.
const MAX_KEYS: usize = 32;

/// A resource, or a part of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Resource {
    pub(super) url: Url,
    pub(super) range: Option<ByteRange>,
}

/// The key a segment is encrypted with.
#[derive(Debug, Clone)]
pub(super) struct KeyRef {
    pub(super) method: KeyMethod,
    pub(super) url: Url,
    pub(super) iv: [u8; 16],
}

/// One segment to read.
#[derive(Debug, Clone)]
pub(super) struct Job {
    pub(super) msn: u64,
    pub(super) media: Resource,
    /// Its `EXT-X-MAP`.
    pub(super) map: Option<Resource>,
    pub(super) key: Option<KeyRef>,
    /// The media does not continue the segment before.
    pub(super) discontinuity: bool,
    /// `EXT-X-PROGRAM-DATE-TIME`, in microseconds since 1970.
    pub(super) date_us: Option<i64>,
    /// The class of the playlist that named these URLs (D238).
    pub(super) reference: Option<Class>,
}

/// What the pacer publishes.
#[derive(Debug)]
pub(super) enum Out {
    Tracks(Vec<TrackInfo>),
    Frame(MediaFrame),
}

/// What is kept between segments.
#[derive(Default)]
struct Cache {
    map: Option<(Resource, Bytes)>,
    keys: HashMap<Url, [u8; 16]>,
}

/// Reads the segments `jobs` names, `prefetch` of them in flight.
pub(super) async fn feed(
    client: &Client,
    prefetch: usize,
    shared: &Shared,
    mut jobs: Receiver<Job>,
    frames: Sender<Out>,
) -> Result<(), SourceError> {
    let mut reader = SegmentReader::new();
    let mut cache = Cache::default();
    let mut flight = FuturesOrdered::new();
    let mut open = true;
    let mut warned: Option<tokio::time::Instant> = None;
    loop {
        let (job, bytes) = tokio::select! {
            job = jobs.recv(), if open && flight.len() < prefetch => {
                match job {
                    Some(job) => flight.push_back(async move {
                        let bytes = fetch(client, &job.media, Kind::Segment, job.reference).await;
                        (job, bytes)
                    }),
                    None => open = false,
                }
                continue;
            }
            Some(done) = flight.next() => done,
            else => return Ok(()),
        };
        let msn = job.msn;
        let read = match bytes {
            Ok(bytes) => push(client, &mut reader, &mut cache, job, bytes).await,
            Err(error) => Err(error),
        };
        let events = match read {
            Ok(events) => {
                // An earlier failure is not why a later silence happens.
                shared.take_error();
                events
            }
            Err(error @ (SourceError::Auth | SourceError::Unsupported(_))) => return Err(error),
            Err(error) => {
                if warned.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
                    warned = Some(tokio::time::Instant::now());
                    warn!(segment = msn, %error, "hls: a segment is skipped");
                }
                shared.failed(error);
                continue;
            }
        };
        for event in events {
            let out = match event {
                Event::Tracks(tracks) => Out::Tracks(tracks),
                Event::Frame(frame) => Out::Frame(frame),
                Event::Skipped { reason } => {
                    if reader.tracks().is_empty() {
                        unreadable(reason)?;
                    }
                    debug!(segment = msn, ?reason, "hls: skipped");
                    continue;
                }
                Event::Discontinuity | Event::Skew { .. } | Event::Truncated => {
                    debug!(segment = msn, ?event, "hls");
                    continue;
                }
            };
            if frames.send(out).await.is_err() {
                return Ok(());
            }
        }
    }
}

/// A source whose media this version cannot read says so at once, rather than
/// stalling and starting over.
fn unreadable(reason: Skip) -> Result<(), SourceError> {
    let what = match reason {
        Skip::Container(Format::Ts) => "MPEG-TS segments",
        Skip::Container(_) => "audio-only packed segments",
        Skip::Encrypted => "encrypted segments",
        Skip::Fragment { .. } | Skip::Subtitles | Skip::NoInit => return Ok(()),
    };
    Err(SourceError::Unsupported(format!("hls: {what} are not read yet; an ffmpeg: source reads them")))
}

/// Gets what one segment needs besides its bytes, and reads them.
async fn push(
    client: &Client,
    reader: &mut SegmentReader,
    cache: &mut Cache,
    job: Job,
    bytes: Bytes,
) -> Result<Vec<Event>, SourceError> {
    let map = match &job.map {
        None => None,
        Some(wanted) => match &cache.map {
            Some((held, bytes)) if held == wanted => Some(bytes.clone()),
            _ => {
                let bytes = fetch(client, wanted, Kind::Init, job.reference).await?;
                cache.map = Some((wanted.clone(), bytes.clone()));
                Some(bytes)
            }
        },
    };
    let key = match job.key {
        None => None,
        Some(wanted) => {
            let key = match cache.keys.get(&wanted.url) {
                Some(key) => *key,
                None => {
                    let resource = Resource { url: wanted.url.clone(), range: None };
                    let body = fetch(client, &resource, Kind::Key, job.reference).await?;
                    let key: [u8; 16] = body
                        .as_ref()
                        .try_into()
                        .map_err(|_| SourceError::Protocol("hls: a key that is not 16 bytes".into()))?;
                    if cache.keys.len() >= MAX_KEYS {
                        cache.keys.clear();
                    }
                    cache.keys.insert(wanted.url, key);
                    key
                }
            };
            Some(ResolvedKey { method: wanted.method, key, iv: wanted.iv })
        }
    };
    let ctx = SegmentCtx {
        msn: job.msn,
        part: None,
        map,
        key,
        discontinuity: job.discontinuity,
        program_date_time: job.date_us.and_then(date),
        hint: None,
    };
    reader.push(&bytes, &ctx).map_err(|e| SourceError::Protocol(format!("hls: {e}")))
}

fn date(us: i64) -> Option<SystemTime> {
    let from_epoch = Duration::from_micros(us.unsigned_abs());
    if us < 0 { SystemTime::UNIX_EPOCH.checked_sub(from_epoch) } else { SystemTime::UNIX_EPOCH.checked_add(from_epoch) }
}

/// A whole resource. A server that fails or times out is asked twice more; one
/// that says the resource is not there is believed.
async fn fetch(
    client: &Client,
    resource: &Resource,
    kind: Kind,
    reference: Option<Class>,
) -> Result<Bytes, SourceError> {
    let request = Request { range: resource.range, reference, ..Request::new(kind) };
    let mut retries = RETRIES.iter();
    loop {
        let got = match client.get(&resource.url, &request).await {
            Ok(reply) => reply.bytes().await,
            Err(error) => Err(error),
        };
        match got {
            Err(SourceError::Busy(why) | SourceError::Unreachable(why)) => match retries.next() {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => return Err(SourceError::Unreachable(why)),
            },
            other => return other,
        }
    }
}
