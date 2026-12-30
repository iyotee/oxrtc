//! The always-available streams in the binary (F24P2): what makes a slate, which
//! streams have one, and which are held.
//!
//! The core knows no generator ([`oxrtc_core::GapMaker`]) and no file: this
//! module hands the hub
//!
//! - the maker ([`ComposedMaker`]): the H.264 picture of `oxrtc-slate` and the
//!   silence of every sound codec it makes, one run for the whole shape;
//! - the section's answer for a name ([`install`]): the hub asks it when a slot
//!   looks, so a stream made after the start (`PUT /api/streams`, a reload) that
//!   matches `*` or a `~pattern` has its slate too;
//! - the `hold` guards ([`keep_holds`]): a stream whose slate says `hold: true`
//!   is read from the start, as `preload:` reads it, so that its source stays
//!   connected with no viewer and the slate is there for the first one.
//!
//! The section's `file` and `image` were read at load (bounded, config file
//! only); the generators that show them (F24 G6 and G7) are not built yet, and
//! a stream whose slate asks for one keeps today's behaviour, said once in the
//! log, rather than showing something else.

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime};

use oxrtc_api::ApiState;
use oxrtc_api::config::LoadedAlways;
use oxrtc_core::{
    Codec, GapCause, GapError, GapFrame, GapMaker, GapRequest, GapRun, Hub, MediaKind, Stream, TrackInfo,
};
use oxrtc_slate::audio::{self, Silence};
use oxrtc_slate::h264::H264Slate;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Makes a slate of H.264 and of every sound [`Silence`] makes: one run per
/// track, polled together.
///
/// Until the slate crate's own maker (F24 G8: H.265, Motion JPEG, `file`,
/// `image`) lands, a shape with another picture codec is not made and the core
/// falls back to H.264 for it (`GapConfig::codec`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ComposedMaker;

impl GapMaker for ComposedMaker {
    fn supports(&self, codec: Codec) -> bool {
        codec == Codec::H264 || audio::supports(codec)
    }

    fn open(&self, request: &GapRequest) -> Result<Box<dyn GapRun>, GapError> {
        if request.config.file.is_some() || request.config.image.is_some() {
            return Err(GapError::Failed("a `file` or `image` slate is not built in this version".into()));
        }
        let mut parts = Vec::with_capacity(request.shape.len());
        for track in &request.shape {
            parts.push(match (track.kind, track.codec) {
                (MediaKind::Video, Codec::H264) => {
                    let one = GapRequest { shape: vec![track.clone()], ..request.clone() };
                    Part::Picture(Box::new(H264Slate::open(&one)?))
                }
                (MediaKind::Audio, codec) if audio::supports(codec) => {
                    Part::Sound(Box::new(Silence::new(track).map_err(|error| GapError::Failed(error.to_string()))?))
                }
                (_, codec) => return Err(GapError::Unsupported(codec)),
            });
        }
        if parts.is_empty() {
            return Err(GapError::Unsupported(Codec::H264));
        }
        Ok(Box::new(Composed { parts }))
    }
}

/// One track's generator.
enum Part {
    Picture(Box<H264Slate>),
    Sound(Box<Silence>),
}

impl Part {
    fn track(&self) -> TrackInfo {
        match self {
            Part::Picture(run) => run.tracks().into_iter().next().unwrap_or_else(|| TrackInfo::video(Codec::H264)),
            Part::Sound(run) => run.track().clone(),
        }
    }
}

/// The tracks of a shape, each made by its own generator, as one run.
struct Composed {
    parts: Vec<Part>,
}

/// A presentation time in nanoseconds, to put the tracks' frames in order.
fn nanos(pts: i64, clock_rate: u32) -> i128 {
    i128::from(pts) * 1_000_000_000 / i128::from(clock_rate.max(1))
}

impl GapRun for Composed {
    fn tracks(&self) -> Vec<TrackInfo> {
        self.parts.iter().map(Part::track).collect()
    }

    fn poll(&mut self, elapsed: Duration, out: &mut Vec<GapFrame>) {
        let mut due: Vec<(i128, GapFrame)> = Vec::new();
        for (index, part) in self.parts.iter_mut().enumerate() {
            let track = u8::try_from(index).unwrap_or(u8::MAX);
            match part {
                Part::Picture(run) => {
                    let mut frames = Vec::new();
                    run.poll(elapsed, &mut frames);
                    due.extend(frames.into_iter().map(|frame| (nanos(frame.pts, 90_000), GapFrame { track, ..frame })));
                }
                Part::Sound(run) => {
                    let rate = run.track().clock_rate;
                    let mut frames = Vec::new();
                    run.poll(elapsed, &mut frames);
                    due.extend(frames.into_iter().map(|frame| {
                        let at = nanos(frame.pts, rate);
                        (at, GapFrame { track, pts: frame.pts, keyframe: true, data: frame.data })
                    }));
                }
            }
        }
        // The picture first when both are due at one instant: a decoder starts
        // on its keyframe.
        due.sort_by_key(|(at, frame)| (*at, frame.track));
        out.extend(due.into_iter().map(|(_, frame)| frame));
    }

    fn next_due(&self) -> Duration {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Picture(run) => run.next_due(),
                Part::Sound(run) => run.next_due(),
            })
            .min()
            .unwrap_or(Duration::MAX)
    }

    fn update(&mut self, cause: GapCause, now: SystemTime) {
        for part in &mut self.parts {
            if let Part::Picture(run) = part {
                run.update(cause, now);
            }
        }
    }
}

/// Gives the hub its maker and the section's answers; with the section off, the
/// answers go away (a reload that removed it ends the slates at the next
/// cutover, no viewer dropped). The maker is there either way: the operator's
/// maintenance slate (`POST /api/slate`) needs no section.
///
/// Returns whether the section gives any stream a slate.
pub fn install(hub: &Hub, loaded: &Arc<LoadedAlways>) -> bool {
    // Set once: a second `install` (a restart on the same hub) keeps the first.
    hub.set_gap_maker(Arc::new(ComposedMaker));
    if !loaded.section().is_on() {
        hub.set_gap_resolver(None);
        return false;
    }
    let loaded = loaded.clone();
    hub.set_gap_resolver(Some(Arc::new(move |name| loaded.gap_config(name))));
    true
}

/// Reads every stream with `hold: true` from now on, once the API that holds it
/// is there: the streams of the file, and each one made later that matches.
pub fn keep_holds(
    hub: Arc<Hub>,
    api: ApiState,
    loaded: Arc<LoadedAlways>,
    cancel: &CancellationToken,
    tasks: &TaskTracker,
) {
    if !loaded.section().is_on() {
        return;
    }
    let token = cancel.child_token();
    let mut appeared = hub.appeared();
    tasks.spawn(async move {
        // By the stream itself, not by its name: `DELETE /api/streams` releases
        // the hold with the stream, and one made again under the name is new.
        let mut held: HashMap<String, Weak<Stream>> = HashMap::new();
        loop {
            let streams = hub.streams();
            held.retain(|name, _| streams.iter().any(|stream| stream.name() == name));
            let wanted: Vec<Arc<Stream>> = streams
                .into_iter()
                .filter(|stream| {
                    let name = stream.name();
                    held.get(name).is_none_or(|was| !std::ptr::eq(was.as_ptr(), Arc::as_ptr(stream)))
                        && loaded.section().options_for(name).and_then(|o| o.hold).unwrap_or(false)
                })
                .collect();
            if !wanted.is_empty() {
                tracing::info!(streams = wanted.len(), "always_available: holding the sources of streams with hold");
                api.hold_preloads(wanted.iter().map(|s| (s.name().to_owned(), String::new())).collect(), &token);
                held.extend(wanted.iter().map(|s| (s.name().to_owned(), Arc::downgrade(s))));
            }
            tokio::select! {
                () = token.cancelled() => break,
                changed = appeared.changed() => if changed.is_err() { break },
            }
        }
    });
}

#[cfg(test)]
#[path = "gap_tests.rs"]
mod tests;
