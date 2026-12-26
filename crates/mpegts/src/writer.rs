//! The writer: tracks in, the program's tables, frames in, packets out.

use bytes::Bytes;
use oxrtc_core::{Frame, TrackInfo};

use crate::es::Es;
use crate::layout::{Layout, Track};
use crate::packet::{Marks, Pid};
use crate::pes::TIME_MASK;
use crate::psi;
use crate::{PMT_PID, TIME_OFFSET, TsError};

/// Whether [`Writer::new`] takes this track: H.264 and H.265 (with or
/// without their parameter sets: frames carry them in band), AAC whose
/// configuration an ADTS header can say (object types 1 to 4 of the core
/// coder, a rate of the table, a layout by number), Opus of one or two
/// channels at 48 kHz. Not G.711, L16 nor Motion JPEG.
pub fn supported(track: &TrackInfo) -> bool {
    Es::of(track).is_ok()
}

/// An MPEG-TS writer for one track list: one program, a PID per track from
/// [`crate::FIRST_PID`]. A new list (a source that came back with other
/// tracks) takes a new writer.
#[derive(Debug, Clone)]
pub struct Writer {
    tracks: Vec<Track>,
    /// The track whose PES carry the program clock reference.
    pcr: usize,
    pat: Pid,
    pmt: Pid,
    pat_section: Vec<u8>,
    pmt_section: Vec<u8>,
}

impl Writer {
    /// A writer for `tracks`, each [`supported`].
    pub fn new(tracks: &[TrackInfo]) -> Result<Self, TsError> {
        let layout = Layout::build(tracks, Es::of)?;
        Ok(Self {
            pat_section: psi::pat(PMT_PID),
            pmt_section: psi::pmt(layout.pcr_pid(), &layout.entries),
            pcr: layout.pcr,
            tracks: layout.tracks,
            pat: Pid::new(0),
            pmt: Pid::new(PMT_PID),
        })
    }

    /// The PID of each track, in track order.
    pub fn pids(&self) -> Vec<u16> {
        self.tracks.iter().map(|t| t.pid.pid).collect()
    }

    /// The PAT and the PMT, one packet each: what starts a segment, so that
    /// a player can begin there.
    pub fn tables(&mut self) -> Bytes {
        let mut out = Vec::with_capacity(2 * crate::PACKET_SIZE);
        self.pat.section(&mut out, &self.pat_section);
        self.pmt.section(&mut out, &self.pmt_section);
        Bytes::from(out)
    }

    /// The packets of a frame of track `track`, decoded at its presentation
    /// time. A refused frame changes nothing.
    pub fn push(&mut self, track: usize, frame: &Frame) -> Result<Bytes, TsError> {
        self.push_decoded(track, frame, frame.pts)
    }

    /// [`Writer::push`] for a frame whose decode time `dts` differs from its
    /// presentation time (B-frames). Times are in the track's clock, never
    /// negative; they wrap at 33 bits on the 90 kHz clock (26.5 hours), as
    /// every MPEG-TS reader expects.
    pub fn push_decoded(&mut self, track: usize, frame: &Frame, dts: i64) -> Result<Bytes, TsError> {
        let pcr_track = self.pcr;
        let state = self.tracks.get_mut(track).ok_or(TsError::NoTrack(track))?;
        let built = state.built(frame, dts, TIME_OFFSET)?;
        let video = state.es.video();
        let marks = Marks {
            pcr: (track == pcr_track).then_some(built.dts90 & TIME_MASK),
            // A picture a decoder can start at; every sound frame of a
            // stream with no picture.
            random_access: if video { frame.keyframe } else { track == pcr_track },
            discontinuity: false,
        };
        let packets = built.pes.len().div_ceil(crate::PACKET_SIZE - 4) + 1;
        let mut bytes = Vec::with_capacity(packets * crate::PACKET_SIZE);
        state.pid.pes(&mut bytes, &built.pes, marks);
        Ok(Bytes::from(bytes))
    }
}

#[cfg(test)]
#[path = "writer_tests.rs"]
mod tests;
