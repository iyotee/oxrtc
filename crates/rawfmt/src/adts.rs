//! AAC in ADTS (`ffmpeg -f adts`, an `.aac` file, an encoder writing to a
//! socket): every frame a header and one raw data block, cut where the header
//! says, confirmed by the header that follows, dated by the samples it stands
//! for.
//!
//! go2rtc's `pkg/aac/producer.go` reads the first header, builds the config
//! and dates each frame with the clock of its arrival; this reader keeps the
//! structure (header fields to an `AudioSpecificConfig`, one frame one packet)
//! and refuses less and invents less: a frame is believed when the header after
//! it agrees (three in a row at the start, one afterwards), garbage between
//! frames is skipped to the next header that confirms, and each frame is dated
//! by the 1024 samples it holds over the rate, exactly, however the bytes
//! arrived.

use std::sync::Arc;

use bytes::Bytes;
use oxrtc_core::aac::{AudioConfig, config_of_adts};
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use crate::format::Format;
use crate::reader::{Dating, Note, RawError, RawReader, Unit};
use crate::registry::Factory;
use crate::sniff_adts::{Header, Parse, Shared, header};

/// The longest an ADTS frame can be (a 13-bit length).
const MAX_FRAME: usize = 0x1FFF;
/// What a chain of three frames at the start can hold, with the header that
/// follows it: the most this reader holds between two pushes.
pub const MAX_HELD: usize = 3 * MAX_FRAME + 16;
/// The most bytes before the first frame of the stream: more is not ADTS.
const MAX_LEAD: usize = 64 * 1024;

/// The factory of the `adts` family.
pub(crate) fn factory() -> Factory {
    Arc::new(|format, _options| match format {
        Format::Adts => Ok(Box::new(AdtsReader::default()) as Box<dyn RawReader>),
        other => Err(RawError::Unsupported(crate::unsupported_text(other))),
    })
}

/// The stream the reader is locked on.
#[derive(Debug, Clone, Copy)]
struct Lock {
    shared: Shared,
    /// The frame's duration in the track's clock.
    ticks: i64,
}

/// A reader of one ADTS stream.
#[derive(Debug, Default)]
pub(crate) struct AdtsReader {
    buf: Vec<u8>,
    lock: Option<Lock>,
    /// The next frame's time, in the track's clock.
    pts: i64,
    /// Bytes thrown away since the last frame.
    skipped: usize,
    /// Whether a frame has been published yet.
    started: bool,
}

/// What the bytes at a position are.
enum Head {
    /// Not a frame confirmed by what follows it.
    Bad,
    /// More bytes are needed to tell.
    More,
    /// A frame, confirmed: its header and how much of the buffer it took.
    Frame(Header),
}

impl AdtsReader {
    /// What the bytes at `at` are, given the stream's lock. At the end of the
    /// stream the last frames have nothing after them to confirm them: a
    /// whole one that reaches the end of the data is believed.
    fn head(&self, at: usize, end: bool) -> Head {
        let len = self.buf.len();
        let first = match header(&self.buf, at) {
            Parse::Ok(h) => h,
            Parse::Short if !end => return Head::More,
            Parse::Short | Parse::Bad => return Head::Bad,
        };
        let locked = self.lock.is_some_and(|l| l.shared == first.shared);
        // The headers that must follow, each where the frame before says and
        // sharing its fixed fields: one when the stream is known, two at the start.
        let confirmers = if locked { 1 } else { 2 };
        let mut pos = at + first.frame;
        if pos > len {
            return if end { Head::Bad } else { Head::More };
        }
        for seen in 0..confirmers {
            if pos >= len {
                // The data ends at a frame boundary (or inside the frame that
                // would have confirmed the last one).
                return match (end, pos == len || seen > 0) {
                    (true, true) => Head::Frame(first),
                    (true, false) => Head::Bad,
                    (false, _) => Head::More,
                };
            }
            match header(&self.buf, pos) {
                Parse::Bad => return Head::Bad,
                Parse::Short if end => return Head::Bad,
                Parse::Short => return Head::More,
                Parse::Ok(h) if h.shared != first.shared => return Head::Bad,
                Parse::Ok(h) => pos += h.frame,
            }
        }
        Head::Frame(first)
    }

    fn drain(&mut self, end: bool, out: &mut Vec<Unit>) -> Result<(), RawError> {
        let mut at = 0;
        while at < self.buf.len() {
            match self.head(at, end) {
                Head::More => break,
                Head::Bad => {
                    // The next byte that may begin a syncword.
                    let step = self.buf.get(at + 1..).and_then(|rest| rest.iter().position(|b| *b == 0xFF));
                    let step = step.map_or(self.buf.len() - at, |p| p + 1);
                    self.skipped += step;
                    at += step;
                    if !self.started && self.skipped > MAX_LEAD {
                        self.buf.clear();
                        return Err(RawError::Protocol("no ADTS frame in the first 64 KiB".to_owned()));
                    }
                }
                Head::Frame(h) => {
                    if h.blocks != 0 {
                        self.buf.clear();
                        return Err(RawError::Unsupported(
                            "ADTS frames of several raw data blocks are not read".to_owned(),
                        ));
                    }
                    self.frame(&h, at, out)?;
                    at += h.frame;
                }
            }
        }
        self.buf.drain(..at);
        Ok(())
    }

    /// Publishes the frame at `at`. Announces the track first when the stream
    /// is new or its fixed fields changed.
    fn frame(&mut self, h: &Header, at: usize, out: &mut Vec<Unit>) -> Result<(), RawError> {
        let Some(payload) = self.buf.get(at + h.header..at + h.frame) else { return Ok(()) };
        if self.skipped > 0 {
            out.push(Unit::Note(Note::Resync { skipped: std::mem::take(&mut self.skipped) }));
        }
        if self.lock.is_none_or(|l| l.shared != h.shared) {
            let (track, lock) = track_of(h)?;
            if self.started {
                out.push(Unit::Discontinuity);
                self.pts = 0;
            }
            self.lock = Some(lock);
            out.push(Unit::Tracks(vec![track]));
        }
        self.started = true;
        if payload.is_empty() {
            // A header and nothing after it: no access unit.
            out.push(Unit::Note(Note::Dropped { what: "an ADTS frame with no payload", bytes: h.frame }));
            return Ok(());
        }
        let data = Bytes::copy_from_slice(payload);
        let ticks = self.lock.map_or(1024, |l| l.ticks);
        out.push(Unit::Frame(Frame::new(0, self.pts, true, data)));
        self.pts = self.pts.saturating_add(ticks);
        Ok(())
    }
}

/// The track an ADTS header's fixed fields make, or why the stream is refused.
fn track_of(h: &Header) -> Result<(TrackInfo, Lock), RawError> {
    let s = h.shared;
    let channels = s.channels;
    if channels == 0 {
        return Err(RawError::Unsupported(
            "ADTS with the channel layout in a program config element is not read".to_owned(),
        ));
    }
    let config = Bytes::copy_from_slice(&config_of_adts(s.profile + 1, s.sfi, channels));
    let audio = AudioConfig::parse(&config)
        .map_err(|_| RawError::Protocol("an ADTS header that makes no AAC configuration".to_owned()))?;
    let count = if channels == 7 { 8 } else { u16::from(channels) };
    let track = TrackInfo::audio(Codec::Aac, audio.core_rate, count).with_params(CodecParams::Aac { config });
    let ticks = i64::from(audio.frame_duration(audio.core_rate));
    Ok((track, Lock { shared: s, ticks }))
}

impl RawReader for AdtsReader {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        self.buf.extend_from_slice(data);
        self.drain(false, out)
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        // A stream that ends has no later header to wait for.
        let _ = self.drain(true, out);
        self.buf.clear();
    }

    fn held(&self) -> usize {
        self.buf.len()
    }

    fn dating(&self) -> Dating {
        Dating::Stream
    }

    fn paced(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "adts_tests.rs"]
mod tests;
