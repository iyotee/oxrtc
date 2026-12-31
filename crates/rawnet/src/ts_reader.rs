//! A transport stream as a raw-format reader: [`oxrtc_mpegts::TsSource`] under
//! the contract the pump reads (`oxrtc_rawfmt::RawReader`), so that a stream
//! pushed over UDP goes through the one pump every raw source uses.
//!
//! The reader keeps the numbers of the demuxer and the source in a shared
//! [`TsStats`] after each push, for `GET /api/streams`.

use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_core::{Frame, TrackInfo};
use oxrtc_mpegts::{Counters, Selection, SourceCounters, SourceEvent, SourceLimits, TsSource};
use oxrtc_rawfmt::{Dating, Factory, Note, RawError, RawReader, ReaderOptions, Unit};
use tracing::{debug, info, warn};

/// What the reader has seen of the stream, copied out after each read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TsSnapshot {
    /// What the demuxer has read and dropped.
    pub demux: Counters,
    /// What the layer above it has dropped.
    pub source: SourceCounters,
}

/// The snapshot, shared between the reader (in the pump) and the driver that
/// reports it.
#[derive(Debug, Default)]
pub struct TsStats {
    inner: Mutex<TsSnapshot>,
}

impl TsStats {
    /// The latest numbers.
    pub fn get(&self) -> TsSnapshot {
        *self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Zeroes the numbers: a new run of the source.
    pub fn reset(&self) {
        self.set(TsSnapshot::default());
    }

    fn set(&self, snapshot: TsSnapshot) {
        *self.inner.lock().unwrap_or_else(PoisonError::into_inner) = snapshot;
    }
}

/// The reader of one run of a source.
pub struct TsReader {
    source: TsSource,
    label: String,
    stats: Arc<TsStats>,
    events: Vec<SourceEvent>,
    tracks: Vec<TrackInfo>,
    /// Discontinuities already told to the pump's counters.
    told: u64,
}

impl std::fmt::Debug for TsReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TsReader").field("tracks", &self.tracks.len()).finish_non_exhaustive()
    }
}

impl TsReader {
    /// A reader of a source labelled `label` in the log, following `program`
    /// (the first of the PAT when none), probing `probe_ms` of the stream's
    /// own time before it announces tracks, and writing into `stats`.
    pub fn new(
        label: String,
        program: Option<u16>,
        probe_ms: u32,
        max_frame_bytes: usize,
        stats: Arc<TsStats>,
    ) -> Self {
        let mut limits = SourceLimits { probe_ms, ..SourceLimits::default() };
        if max_frame_bytes > 0 {
            limits.max_au_bytes = max_frame_bytes;
        }
        let mut source = TsSource::with_limits(limits);
        if let Some(number) = program {
            source.select(Selection::Number(number));
        }
        Self { source, label, stats, events: Vec::new(), tracks: Vec::new(), told: 0 }
    }

    /// The factory a registry builds this reader with, for one source.
    pub fn factory(label: String, program: Option<u16>, probe_ms: u32, stats: Arc<TsStats>) -> Factory {
        Arc::new(move |_format, options: &ReaderOptions| {
            let program = options.program.and_then(|n| u16::try_from(n).ok()).or(program);
            Ok(Box::new(Self::new(label.clone(), program, probe_ms, options.max_frame_bytes, stats.clone()))
                as Box<dyn RawReader>)
        })
    }

    fn snapshot(&self) {
        self.stats.set(TsSnapshot { demux: *self.source.demux_counters(), source: *self.source.counters() });
    }

    /// Turns what the source said into what the pump takes.
    fn units(&mut self, out: &mut Vec<Unit>) -> Result<(), RawError> {
        let mut failure = None;
        for event in std::mem::take(&mut self.events) {
            match event {
                SourceEvent::Tracks(tracks) => {
                    debug!(source = %self.label, tracks = tracks.len(), "tracks of the transport stream");
                    self.tracks.clone_from(&tracks);
                    out.push(Unit::Tracks(tracks));
                }
                SourceEvent::TrackChanged { track, info } => {
                    if let Some(slot) = self.tracks.get_mut(usize::from(track)) {
                        *slot = info;
                        out.push(Unit::Tracks(self.tracks.clone()));
                    }
                }
                SourceEvent::Frame { track, pts, dts, keyframe, data, .. } => {
                    let frame = Frame::new(track, pts, keyframe, data);
                    out.push(Unit::Frame(frame.decoded_at(dts.unwrap_or(pts))));
                }
                // The loss is counted by the demuxer and shown from there.
                SourceEvent::Discontinuity { .. } => {}
                SourceEvent::Skipped { index, .. } => {
                    info!(source = %self.label, "skipping track {index} (unsupported codec)");
                }
                SourceEvent::Unreadable { pid, reason } => {
                    warn!(source = %self.label, pid, reason, "a stream of the program cannot be read");
                }
                SourceEvent::Refused { reason, .. } => {
                    failure = Some(RawError::Unsupported(format!("the program cannot be read: {reason}")));
                }
                SourceEvent::Failed { reason } => failure = Some(RawError::Unsupported(reason.to_owned())),
            }
        }
        let broken = self.source.demux_counters().discontinuities;
        if broken > self.told {
            out.push(Unit::Note(Note::Dropped { what: "mpegts continuity break", bytes: 0 }));
            self.told = broken;
        }
        self.snapshot();
        failure.map_or(Ok(()), Err)
    }
}

impl RawReader for TsReader {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        self.source.push(data, &mut self.events);
        self.units(out)
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        self.source.finish(&mut self.events);
        // At the end there is no one to refuse the stream to.
        let _ = self.units(out);
    }

    fn held(&self) -> usize {
        self.source.held_bytes()
    }

    fn dating(&self) -> Dating {
        Dating::Stream
    }
}

#[cfg(test)]
#[path = "ts_reader_tests.rs"]
mod tests;
