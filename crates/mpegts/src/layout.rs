//! What the writer and the streaming writer share: the tracks of one
//! program (an elementary stream, a PID and a stream id each, the PMT's
//! entries, the track that carries the clock) and the PES of one frame.

use oxrtc_core::{Frame, TrackInfo};

use crate::es::Es;
use crate::packet::Pid;
use crate::pes::{self, TIME_MASK};
use crate::psi::Entry;
use crate::{CLOCK, FIRST_PID, MAX_TRACKS, TsError};

#[derive(Debug, Clone)]
pub(crate) struct Track {
    pub es: Es,
    pub pid: Pid,
    stream_id: u8,
    clock: u32,
}

/// The PES of a frame, and the decode time it was made from.
pub(crate) struct Built {
    /// The PES: header and elementary stream.
    pub pes: Vec<u8>,
    /// The decode time on the 90 kHz clock, before any delay.
    pub dts90: u64,
}

/// The tracks of a program.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    pub tracks: Vec<Track>,
    /// The track whose PES carry the program clock reference.
    pub pcr: usize,
    pub entries: Vec<Entry>,
}

/// `ticks` of `clock` on the 90 kHz clock.
pub(crate) fn to_90k(ticks: i64, clock: u32) -> Result<u64, TsError> {
    let scaled = i128::from(ticks) * i128::from(CLOCK) / i128::from(clock.max(1));
    u64::try_from(scaled).map_err(|_| TsError::Time("a negative time"))
}

impl Layout {
    /// The program of `tracks`, each taken by `of`: a PID per track from
    /// [`FIRST_PID`], the clock on the first video track, else the first.
    pub(crate) fn build(tracks: &[TrackInfo], of: impl Fn(&TrackInfo) -> Result<Es, TsError>) -> Result<Self, TsError> {
        if tracks.is_empty() || tracks.len() > MAX_TRACKS {
            return Err(TsError::TrackCount { count: tracks.len() });
        }
        let mut built = Vec::with_capacity(tracks.len());
        let mut entries = Vec::with_capacity(tracks.len());
        let (mut video, mut audio) = (0u8, 0u8);
        for (pid, info) in (FIRST_PID..).zip(tracks) {
            if info.clock_rate == 0 {
                return Err(TsError::Unsupported("a clock rate of 0"));
            }
            let es = of(info)?;
            let (stream_type, descriptors) = es.stream_type(info.channels);
            let stream_id = if es.private_stream() {
                pes::PRIVATE_1
            } else if es.video() {
                video += 1;
                pes::VIDEO + video - 1
            } else {
                audio += 1;
                pes::AUDIO + audio - 1
            };
            entries.push(Entry { stream_type, pid, descriptors });
            built.push(Track { es, pid: Pid::new(pid), stream_id, clock: info.clock_rate });
        }
        let pcr = built.iter().position(|t| t.es.video()).unwrap_or(0);
        Ok(Self { tracks: built, pcr, entries })
    }

    /// The PID the clock reference is on.
    pub(crate) fn pcr_pid(&self) -> u16 {
        FIRST_PID + u16::try_from(self.pcr).unwrap_or(0)
    }
}

impl Track {
    /// The PES of `frame` decoded at `dts` (the track's clock), its times
    /// moved `delay` ticks ahead. A refused frame changes nothing.
    pub(crate) fn built(&self, frame: &Frame, dts: i64, delay: u64) -> Result<Built, TsError> {
        let pts90 = to_90k(frame.pts, self.clock)?;
        let dts90 = to_90k(dts, self.clock)?;
        if dts90 > pts90 {
            return Err(TsError::Time("a decode time after the presentation time"));
        }
        let video = self.es.video();
        let payload = self.es.write(&frame.data, !video || frame.keyframe)?;
        let pts = (pts90 + delay) & TIME_MASK;
        let written = (dts90 + delay) & TIME_MASK;
        let mut pes = pes::header(self.stream_id, pts, Some(written), payload.len(), !video)?;
        pes.extend_from_slice(&payload);
        Ok(Built { pes, dts90 })
    }
}
