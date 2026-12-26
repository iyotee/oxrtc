//! H.264 and H.265 as bytes in Annex B (`ffmpeg -f h264`, `-f hevc`, a camera
//! or an encoder that writes the bare stream to a socket): access units cut by
//! the first-slice rule, parameter sets made into the track's parameters, a
//! stream joined mid-way started at its next keyframe, every frame in the
//! length-prefixed form the core carries, dated by the VUI's rate, `#fps=` or
//! the pace of arrival ([`Dater`]).
//!
//! go2rtc's `pkg/magic/bitstream` needs the stream to open with a parameter
//! set, splits it with `annexb.IndexFrame` and dates every unit with the clock
//! of its arrival; this reader keeps what it does and refuses less (a stream
//! joined at any picture is read from its next keyframe) and spreads a burst of
//! pictures over the time they stand for.
//!
//! B-frames: the pictures are published in decode order, dated by decode steps
//! (the core's frames carry no decode time yet), as go2rtc publishes them.

use std::sync::Arc;

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};
use tokio::time::Instant;

use crate::access_unit::{Assembler, Class, Finished, MAX_PARAM_BYTES, ParamKind, classify};
use crate::annexb::{NalScanner, Scan};
use crate::dater::Dater;
use crate::format::Format;
use crate::reader::{Dating, Note, RawError, RawReader, ReaderOptions, Unit};
use crate::registry::Factory;
use crate::sps_timing::{Rate, SpsInfo, h264_slice_head, h264_sps, h265_sps};

/// The most an access unit may hold when the sink sets no bound.
pub const MAX_ACCESS_UNIT: usize = 16 * 1024 * 1024;
/// The most bytes of garbage before the first start code.
pub const MAX_LEAD: usize = 64 * 1024;

/// The factory of the `h264` and `hevc` families.
pub(crate) fn factory() -> Factory {
    Arc::new(|format, options| {
        let codec = match format {
            Format::H264 => Codec::H264,
            Format::H265 => Codec::H265,
            other => return Err(RawError::Unsupported(crate::unsupported_text(other))),
        };
        Ok(Box::new(Bitstream::new(codec, options)?) as Box<dyn RawReader>)
    })
}

/// A reader of one codec's Annex B stream.
#[derive(Debug)]
pub(crate) struct Bitstream {
    scanner: NalScanner,
    state: State,
}

#[derive(Debug)]
struct State {
    codec: Codec,
    asm: Assembler,
    sets: Sets,
    dater: Dater,
    /// `#fps=`: it wins over the stream's own word.
    fps: Option<Rate>,
    /// Nothing may be published until a keyframe with every parameter set.
    waiting: bool,
    /// Bytes of pictures dropped while waiting.
    skipped: usize,
}

/// The parameter sets seen, and the ones announced.
#[derive(Debug, Default)]
struct Sets {
    vps: Option<Bytes>,
    sps: Option<Bytes>,
    pps: Option<Bytes>,
    info: Option<SpsInfo>,
    announced: Option<[Option<Bytes>; 3]>,
}

impl Sets {
    fn store(&mut self, codec: Codec, kind: ParamKind, nal: &[u8]) {
        let slot = match kind {
            ParamKind::Vps => &mut self.vps,
            ParamKind::Sps => &mut self.sps,
            ParamKind::Pps => &mut self.pps,
        };
        if slot.as_deref() == Some(nal) {
            return;
        }
        *slot = Some(Bytes::copy_from_slice(nal));
        if kind == ParamKind::Sps {
            self.info = if codec == Codec::H265 { h265_sps(nal) } else { h264_sps(nal) };
        }
    }

    fn complete(&self, codec: Codec) -> bool {
        self.sps.is_some() && self.pps.is_some() && (codec != Codec::H265 || self.vps.is_some())
    }

    fn current(&self) -> [Option<Bytes>; 3] {
        [self.vps.clone(), self.sps.clone(), self.pps.clone()]
    }

    fn track(&self, codec: Codec) -> Option<TrackInfo> {
        let (Some(sps), Some(pps)) = (self.sps.clone(), self.pps.clone()) else { return None };
        let params = if codec == Codec::H265 {
            CodecParams::H265 { vps: self.vps.clone()?, sps, pps }
        } else {
            CodecParams::H264 { sps, pps }
        };
        Some(TrackInfo::video(codec).with_params(params))
    }
}

impl Bitstream {
    pub fn new(codec: Codec, options: &ReaderOptions) -> Result<Self, RawError> {
        let fps = match options.fps {
            None => None,
            Some((num, den)) => Some(Rate::new(u64::from(num), u64::from(den)).ok_or_else(|| {
                RawError::Protocol("the #fps= rate is outside 0.1 to 1000 pictures a second".to_owned())
            })?),
        };
        let limit = match options.max_frame_bytes {
            0 => MAX_ACCESS_UNIT,
            n => n.min(MAX_ACCESS_UNIT),
        };
        let state = State {
            codec,
            asm: Assembler::new(limit),
            sets: Sets::default(),
            dater: Dater::Unset,
            fps,
            waiting: true,
            skipped: 0,
        };
        Ok(Self { scanner: NalScanner::new(limit), state })
    }

    fn drain(&mut self, now: Instant, out: &mut Vec<Unit>) -> Result<(), RawError> {
        while let Some(scan) = self.scanner.next() {
            match scan {
                Scan::Nal(nal) => self.state.nal(nal, now, out),
                Scan::Skipped(skipped) => out.push(Unit::Note(Note::Resync { skipped })),
                Scan::Oversized(bytes, head) => {
                    out.push(Unit::Note(Note::Dropped { what: "a NAL unit over the bound", bytes }));
                    self.state.early(&head, now, out);
                    self.state.asm.poison();
                }
            }
        }
        // The unit still being read may already begin a new picture: the one
        // before it is complete then, and goes out now, not a whole picture later.
        if let Some(head) = self.scanner.peek(3) {
            self.state.early(head, now, out);
        }
        if self.scanner.lead_total() > MAX_LEAD {
            return Err(RawError::Protocol("no start code in the first 64 KiB of the stream".to_owned()));
        }
        Ok(())
    }
}

impl RawReader for Bitstream {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        self.scanner.feed(data);
        self.drain(Instant::now(), out)
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        let now = Instant::now();
        let _ = self.drain(now, out);
        if let Some(nal) = self.scanner.finish() {
            self.state.nal(nal, now, out);
        }
        self.state.flush(now, out);
    }

    fn held(&self) -> usize {
        self.scanner.held() + self.state.asm.held()
    }

    fn dating(&self) -> Dating {
        if self.state.dater.follows_stream() { Dating::Stream } else { Dating::Arrival }
    }

    fn paced(&self) -> bool {
        self.state.dater.follows_stream()
    }
}

impl State {
    fn nal(&mut self, nal: &[u8], now: Instant, out: &mut Vec<Unit>) {
        let mut class = classify(self.codec, nal);
        if matches!(class, Class::Param(_)) && nal.len() > MAX_PARAM_BYTES {
            class = Class::Skip { boundary: true };
        }
        if self.asm.begins(class) {
            self.flush(now, out);
        }
        if let Class::Param(kind) = class {
            self.sets.store(self.codec, kind, nal);
        }
        let field = matches!(class, Class::Vcl { first: true, .. })
            && self.codec == Codec::H264
            && self.sets.info.is_some_and(|info| {
                !info.frame_mbs_only && h264_slice_head(nal, &info).is_some_and(|head| head.field.is_some())
            });
        self.asm.push(nal, class, field);
    }

    /// The first bytes of a unit not yet whole: when they begin a new access
    /// unit, the one before it is finished.
    fn early(&mut self, head: &[u8], now: Instant, out: &mut Vec<Unit>) {
        if self.asm.begins(classify(self.codec, head)) {
            self.flush(now, out);
        }
    }

    fn flush(&mut self, now: Instant, out: &mut Vec<Unit>) {
        match self.asm.finish() {
            None => {}
            Some(Finished::Over(bytes)) => {
                out.push(Unit::Note(Note::Dropped { what: "an access unit over the bound", bytes }));
                self.lost(now, false);
                self.waiting = true;
            }
            Some(Finished::Unit { data, key, field }) => self.unit(data, key, field, now, out),
        }
    }

    fn unit(&mut self, data: Bytes, key: bool, field: bool, now: Instant, out: &mut Vec<Unit>) {
        if self.waiting {
            if !(key && self.sets.complete(self.codec)) {
                self.skipped = self.skipped.saturating_add(data.len());
                self.lost(now, field);
                return;
            }
            self.waiting = false;
            if self.skipped > 0 {
                out.push(Unit::Note(Note::Resync { skipped: std::mem::take(&mut self.skipped) }));
            }
        }
        if key && self.sets.announced.as_ref() != Some(&self.sets.current()) {
            self.announce(out);
        }
        let pts = self.dater.next(now, field);
        out.push(Unit::Frame(Frame::new(0, pts, key, data)));
    }

    /// A picture was dropped after the stream began: its time goes by all the same.
    fn lost(&mut self, now: Instant, field: bool) {
        if self.sets.announced.is_some() {
            self.dater.next(now, field);
        }
    }

    fn announce(&mut self, out: &mut Vec<Unit>) {
        let Some(track) = self.sets.track(self.codec) else { return };
        self.sets.announced = Some(self.sets.current());
        let wanted = self.fps.map(|rate| (rate, false)).or_else(|| self.sets.info?.rate.map(|rate| (rate, true)));
        match wanted {
            Some((rate, fields)) if self.dater.rate() != Some(rate) => {
                self.dater = Dater::at_rate(rate, self.dater.last(), fields);
            }
            _ => {}
        }
        out.push(Unit::Tracks(vec![track]));
    }
}

#[cfg(test)]
#[path = "bitstream_tests.rs"]
mod tests;
