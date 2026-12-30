//! What `oxrtc-recstore`'s store reads of an fMP4 segment: its duration, a
//! signature of its tracks and its place in a run.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::Duration;

use oxrtc_recstore::{Header, Probe, Run};

use super::entry::esds;
use super::{Init, summarize};

/// The [`Probe`] of fMP4 segments. It reads `ftyp` and `moov`, and the parts'
/// headers only where `mvhd` says no duration (a file that is being written, or
/// whose recorder died); never a sample.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mp4Probe;

impl Probe for Mp4Probe {
    fn probe(&self, path: &Path) -> Option<Header> {
        let file = std::fs::File::open(path).ok()?;
        let init = Init::read(&file).ok()?;
        let nanos = if init.duration == 0 {
            let summary = summarize(&file, &init).ok()?;
            // A header with no part yet holds no media.
            if summary.samples == 0 {
                return None;
            }
            summary.duration_ns
        } else {
            let nanos = u128::from(init.duration).saturating_mul(1_000_000_000);
            u64::try_from(nanos.checked_div(u128::from(init.timescale))?).unwrap_or(u64::MAX)
        };
        let run = init.mtxi.map(|mtxi| Run { stream_id: mtxi.stream_id, number: mtxi.segment_number });
        Some(Header { duration: Duration::from_nanos(nanos), tracks: signature(&init), run })
    }
}

/// The tracks and their codec configuration, without what may differ between
/// two files of one source (the bit rates of an `esds`, a `btrt`).
fn signature(init: &Init) -> u64 {
    let mut hasher = DefaultHasher::new();
    for track in &init.tracks {
        let entry = &track.entry;
        (track.handler, track.timescale, entry.fourcc, entry.width, entry.height).hash(&mut hasher);
        (entry.channels, entry.rate, entry.object_type).hash(&mut hasher);
        match entry.config_kind {
            kind if &kind == b"esds" => {
                entry.config.get(8..).and_then(esds).map(|(_, specific)| specific).hash(&mut hasher)
            }
            _ => entry.config.hash(&mut hasher),
        }
    }
    hasher.finish()
}
