//! H.264 and H.265 access units put back together from PES payloads.
//!
//! A PES holds one access unit, several, or part of one: the sender chooses.
//! The payload is cut at its start codes into NAL units (one that runs past the
//! end of a PES is held until the next PES shows whether it goes on), and the
//! units are grouped by the rule of the codec for where a picture begins
//! (H.264 7.4.1.2.3, H.265 7.4.2.4.4; [`Syntax::begins_au`]), which is the same
//! whatever the PES boundaries and whatever the chunking of the stream. The
//! time of an access unit is that of the PES in which its first NAL unit
//! starts; one that has none is dated from its neighbours.
//!
//! What comes out is what the RTP depacketizer's frames are: length-prefixed
//! NAL units, the parameter sets in band ahead of every keyframe, no access unit
//! delimiter and no filler.

use bytes::{BufMut, Bytes, BytesMut};
use oxrtc_core::TrackInfo;

use crate::es_read::{EsReader, Out, Stamp, Unit};
use crate::source_types::{SourceCounters, SourceLimits};

/// What a NAL unit is, for putting units into pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Vcl,
    Vps,
    Sps,
    Pps,
    /// An access unit delimiter: dropped.
    Aud,
    /// Filler data: dropped.
    Filler,
    Other,
}

/// What an access unit holds so far.
#[derive(Debug, Default)]
pub(crate) struct AuState {
    pub(crate) has_vcl: bool,
    pub(crate) has_vps: bool,
    pub(crate) has_sps: bool,
    pub(crate) has_pps: bool,
    pub(crate) key: bool,
    pub(crate) recovery: bool,
    units: usize,
    buf: BytesMut,
    stamp: Option<Stamp>,
    dropped: bool,
}

/// What differs between H.264 and H.265.
pub(crate) trait Syntax: std::fmt::Debug + Send {
    /// What the NAL unit is.
    fn kind(&self, nal: &[u8]) -> Kind;

    /// Whether `nal` starts an access unit after the one that holds `au`.
    fn begins_au(&mut self, nal: &[u8], au: &AuState) -> bool;

    /// Reads a parameter set into what is kept: whether it could be read.
    fn note(&mut self, nal: &[u8], kind: Kind) -> bool;

    /// Whether the unit is a picture a decoder can start at.
    fn keyframe(&self, nal: &[u8]) -> bool;

    /// Whether the unit is an SEI that says a decoder can start here after a
    /// recovery.
    fn recovery_point(&self, nal: &[u8]) -> bool;

    /// The track, once every parameter set it needs is known.
    fn track(&self) -> Option<TrackInfo>;

    /// The parameter sets a keyframe holding `au` lacks.
    fn missing(&self, au: &AuState) -> Vec<Bytes>;
}

/// Whether an SEI payload (after the NAL header) holds a recovery point
/// message (type 6): H.264 D.1.1 and H.265 D.2.1 write it the same way.
pub(crate) fn sei_recovery_point(body: &[u8]) -> bool {
    let data = oxrtc_core::bits::rbsp(body);
    let mut at = 0usize;
    while data.len().saturating_sub(at) >= 2 {
        let mut kind = 0usize;
        while data.get(at) == Some(&0xFF) {
            kind += 255;
            at += 1;
        }
        kind += usize::from(data.get(at).copied().unwrap_or(0));
        at += 1;
        let mut size = 0usize;
        while data.get(at) == Some(&0xFF) {
            size += 255;
            at += 1;
        }
        size += usize::from(data.get(at).copied().unwrap_or(0));
        at += 1;
        if kind == 6 {
            return true;
        }
        at = at.saturating_add(size);
    }
    false
}

/// Times for the access units a PES gave none: the last step, kept.
#[derive(Debug)]
struct Infer {
    last: Option<i64>,
    lead: i64,
    delta: i64,
    had_dts: bool,
}

impl Infer {
    fn time(&mut self, stamp: Option<Stamp>) -> Option<(i64, Option<i64>)> {
        if let Some(Stamp { pts: Some(pts), dts }) = stamp {
            let eff = dts.unwrap_or(pts);
            if let Some(last) = self.last {
                let step = eff - last;
                if (1..=90_000).contains(&step) {
                    self.delta = step;
                }
            }
            self.last = Some(eff);
            self.lead = pts - eff;
            self.had_dts = dts.is_some();
            return Some((pts, dts));
        }
        let eff = self.last? + self.delta;
        self.last = Some(eff);
        Some((eff + self.lead, self.had_dts.then_some(eff)))
    }
}

/// An H.264 or H.265 elementary stream's reader.
#[derive(Debug)]
pub(crate) struct H26x {
    syntax: Box<dyn Syntax>,
    max_au: usize,
    max_units: usize,
    au: AuState,
    /// The NAL unit that runs to the end of the last PES, and where it started.
    pending: Vec<u8>,
    has_pending: bool,
    pending_stamp: Stamp,
    need_key: bool,
    announced: Option<TrackInfo>,
    infer: Infer,
}

impl H26x {
    fn with(syntax: Box<dyn Syntax>, limits: &SourceLimits) -> Self {
        Self {
            syntax,
            max_au: limits.max_au_bytes,
            max_units: limits.max_units_per_au,
            au: AuState::default(),
            pending: Vec::new(),
            has_pending: false,
            pending_stamp: Stamp::default(),
            need_key: true,
            announced: None,
            infer: Infer { last: None, lead: 0, delta: 3000, had_dts: false },
        }
    }

    /// A reader of H.264.
    pub(crate) fn h264(limits: &SourceLimits) -> Self {
        Self::with(Box::new(crate::h264_au::H264::default()), limits)
    }

    /// A reader of H.265.
    pub(crate) fn h265(limits: &SourceLimits) -> Self {
        Self::with(Box::new(crate::h265_au::H265::default()), limits)
    }

    fn complete(&mut self, nal: &[u8], stamp: Stamp, out: &mut Vec<Out>, tally: &mut SourceCounters) {
        let end = nal.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1);
        let Some(nal) = nal.get(..end).filter(|n| !n.is_empty()) else { return };
        if nal.first().is_some_and(|b| b & 0x80 != 0) {
            tally.bad_nals += 1;
            return;
        }
        let kind = self.syntax.kind(nal);
        if self.syntax.begins_au(nal, &self.au) {
            self.flush(out, tally);
        }
        if matches!(kind, Kind::Sps | Kind::Pps | Kind::Vps) {
            if self.syntax.note(nal, kind) {
                // The track is told as soon as its parameter sets are known, and again
                // when they change: the picture before them has been given already.
                if let Some(track) = self.syntax.track()
                    && self.announced.as_ref() != Some(&track)
                {
                    out.push(Out::Track(track.clone()));
                    self.announced = Some(track);
                }
            } else {
                tally.bad_parameter_sets += 1;
            }
        }
        let au = &mut self.au;
        if au.stamp.is_none() && stamp.pts.is_some() {
            au.stamp = Some(stamp);
        }
        if matches!(kind, Kind::Aud | Kind::Filler) {
            return;
        }
        au.units += 1;
        // What the unit is is kept even when the access unit is dropped: the next
        // picture must still be told from it.
        match kind {
            Kind::Vcl => {
                au.has_vcl = true;
                au.key |= self.syntax.keyframe(nal);
            }
            Kind::Vps => au.has_vps = true,
            Kind::Sps => au.has_sps = true,
            Kind::Pps => au.has_pps = true,
            _ => au.recovery |= self.syntax.recovery_point(nal),
        }
        if au.dropped || au.units > self.max_units || au.buf.len() + nal.len() + 4 > self.max_au {
            au.dropped = true;
            au.buf = BytesMut::new();
            return;
        }
        au.buf.put_u32(u32::try_from(nal.len()).unwrap_or(u32::MAX));
        au.buf.put_slice(nal);
    }

    fn flush(&mut self, out: &mut Vec<Out>, tally: &mut SourceCounters) {
        let au = std::mem::take(&mut self.au);
        if au.units == 0 {
            return;
        }
        if au.dropped {
            tally.oversize_units += 1;
            self.need_key = true;
            return;
        }
        if !au.has_vcl {
            tally.no_picture += 1;
            return;
        }
        if self.need_key && !au.key {
            tally.waiting_for_keyframe += 1;
            return;
        }
        let Some(_track) = self.syntax.track() else {
            tally.waiting_for_keyframe += 1;
            return;
        };
        let Some((pts, dts)) = self.infer.time(au.stamp) else {
            tally.untimed += 1;
            return;
        };
        let mut data = BytesMut::with_capacity(au.buf.len() + 64);
        if au.key {
            for set in self.syntax.missing(&au) {
                data.put_u32(u32::try_from(set.len()).unwrap_or(u32::MAX));
                data.put_slice(&set);
            }
            self.need_key = false;
        }
        data.put_slice(&au.buf);
        out.push(Out::Unit(Unit {
            pts,
            dts,
            offset: 0,
            keyframe: au.key,
            recovery_point: au.recovery && !au.key,
            data: data.freeze(),
        }));
    }
}

/// The offsets of the start codes (`00 00 01`) in `data`.
fn start_codes(data: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0usize;
    while let Some(window) = data.get(at..at + 3) {
        match window.get(2).copied() {
            Some(0) => at += 1,
            Some(1) => {
                if window.first() == Some(&0) && window.get(1) == Some(&0) {
                    found.push(at);
                }
                at += 3;
            }
            _ => at += 3,
        }
    }
    found
}

impl EsReader for H26x {
    fn push(&mut self, stamp: Stamp, data: &[u8], out: &mut Vec<Out>, tally: &mut SourceCounters) {
        let codes = start_codes(data);
        let Some(&first) = codes.first() else {
            if self.has_pending {
                if self.pending.len() + data.len() > self.max_au {
                    self.has_pending = false;
                    self.pending.clear();
                    self.au.dropped = true;
                    self.au.units = self.au.units.max(1);
                } else {
                    self.pending.extend_from_slice(data);
                }
            } else {
                tally.orphan_bytes += data.iter().filter(|b| **b != 0).count() as u64;
            }
            return;
        };
        if self.has_pending {
            let mut nal = std::mem::take(&mut self.pending);
            nal.extend_from_slice(data.get(..first).unwrap_or_default());
            self.has_pending = false;
            let started = self.pending_stamp;
            self.complete(&nal, started, out, tally);
        } else {
            tally.orphan_bytes += data.get(..first).unwrap_or_default().iter().filter(|b| **b != 0).count() as u64;
        }
        for (i, &code) in codes.iter().enumerate() {
            let body = code + 3;
            let own = if i == 0 { stamp } else { Stamp::default() };
            match codes.get(i + 1) {
                Some(&next) => self.complete(data.get(body..next).unwrap_or_default(), own, out, tally),
                None => {
                    self.pending.clear();
                    self.pending.extend_from_slice(data.get(body..).unwrap_or_default());
                    self.has_pending = true;
                    self.pending_stamp = own;
                }
            }
        }
    }

    fn finish(&mut self, out: &mut Vec<Out>, tally: &mut SourceCounters) {
        if self.has_pending {
            let nal = std::mem::take(&mut self.pending);
            self.has_pending = false;
            let started = self.pending_stamp;
            self.complete(&nal, started, out, tally);
        }
        self.flush(out, tally);
    }

    fn reset(&mut self, out: &mut Vec<Out>, tally: &mut SourceCounters) {
        // The last PES given was whole: the picture it ended is whole unless the
        // next PES, which is lost, went on with it.
        self.finish(out, tally);
        self.need_key = true;
    }
}
