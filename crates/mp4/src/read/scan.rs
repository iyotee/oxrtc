//! The scanner: the samples of a fragmented file, found without reading one
//! of them.

use std::collections::VecDeque;

use super::scan_part::read_part;
use super::summary::Span;
use super::{Init, MAX_MOOF_BYTES, MAX_PARTS, ReadAt, ReadError, Trex};

/// Boxes of no use (`free`, `skip`) tolerated between a `moof` and its `mdat`.
const MAX_BOXES_BETWEEN: usize = 4;

/// Where one sample is and what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleRef {
    /// The track's ID.
    pub track: u32,
    /// Decode time, in the track's timescale (`tfdt` and the durations before it).
    pub dts: u64,
    /// Presentation time minus decode time.
    pub cts_offset: i64,
    /// Duration, in the track's timescale.
    pub duration: u32,
    /// Size in bytes.
    pub size: u32,
    /// Offset of its first byte in the file.
    pub offset: u64,
    /// Whether decoding can start at it.
    pub sync: bool,
}

/// Why a scan stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanEnd {
    /// The file ended after a complete part (or has none).
    Clean,
    /// The file ends inside a box: the writer stopped, or the copy was cut.
    Torn,
    /// A part that does not add up: the scan stops before it and the file
    /// after it is not read.
    Corrupt(&'static str),
}

/// The samples of a fragmented file, one `moof`/`mdat` pair at a time.
///
/// A part is yielded only when its `moof` and the whole of its `mdat` are in
/// the file; the last one that is not is dropped ([`ScanEnd::Torn`]) and
/// [`Scanner::valid_len`] is where the complete ones end, so that a recorder
/// resuming a file or a reader serving it can cut there. An error is a failed
/// read of the source; nothing a file contains is an error, it is an end.
pub struct Scanner<'a, R: ReadAt + ?Sized> {
    src: &'a R,
    len: u64,
    pos: u64,
    valid_len: u64,
    known: Vec<(u32, Trex)>,
    scales: Vec<(u32, u32)>,
    clock: Vec<(u32, u64)>,
    queue: VecDeque<SampleRef>,
    spans: Vec<Span>,
    parts: u64,
    samples: u64,
    end: Option<ScanEnd>,
    failed: bool,
}

impl<'a, R: ReadAt + ?Sized> Scanner<'a, R> {
    /// A scanner over `src`, whose init segment is `init`: it starts where the
    /// init ends.
    pub fn new(src: &'a R, init: &Init) -> Result<Self, ReadError> {
        let len = src.size()?;
        Ok(Self {
            src,
            len,
            pos: init.header_len.min(len),
            valid_len: init.header_len.min(len),
            known: init.tracks.iter().map(|t| (t.id, t.trex)).collect(),
            scales: init.tracks.iter().map(|t| (t.id, t.timescale)).collect(),
            clock: Vec::new(),
            queue: VecDeque::new(),
            spans: Vec::new(),
            parts: 0,
            samples: 0,
            end: None,
            failed: false,
        })
    }

    /// Where the last complete part ends: the length to cut a torn file to
    /// (the init's length when no part is complete). Final once the scan has
    /// ended.
    pub fn valid_len(&self) -> u64 {
        self.valid_len
    }

    /// Why the scan stopped; `None` while it has not.
    pub fn end(&self) -> Option<ScanEnd> {
        self.end
    }

    /// Complete parts read so far.
    pub fn parts(&self) -> u64 {
        self.parts
    }

    /// Samples read from the parts so far.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Each track's first decode time and end (the last sample's decode time
    /// plus its duration) over the parts read so far.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// The size and kind of the box at `at`: `(header length, size, kind)`;
    /// `None` when fewer bytes than a header are left.
    fn header(&self, at: u64) -> Result<Option<(u64, u64, [u8; 4])>, ReadError> {
        let left = self.len.saturating_sub(at);
        let mut head = [0u8; 16];
        let want = usize::try_from(left.min(16)).unwrap_or(16);
        let got = head.get_mut(..want).ok_or_else(ReadError::short)?;
        self.src.read_exact_at(at, got)?;
        let mut c = super::cursor::Cur::new(got);
        let (Ok(size), Ok(kind)) = (c.u32(), c.fourcc()) else { return Ok(None) };
        Ok(match size {
            0 => Some((8, left, kind)),
            1 => match c.u64() {
                Ok(big) => Some((16, big, kind)),
                Err(_) => None,
            },
            n => Some((8, u64::from(n), kind)),
        })
    }

    fn stop(&mut self, end: ScanEnd) {
        self.end = Some(end);
    }

    /// Reads parts until one yields samples, or the file ends.
    fn load(&mut self) -> Result<(), ReadError> {
        while self.end.is_none() && self.queue.is_empty() {
            if self.pos >= self.len {
                self.stop(ScanEnd::Clean);
                break;
            }
            let Some((header, size, kind)) = self.header(self.pos)? else {
                self.stop(ScanEnd::Torn);
                break;
            };
            if size < header {
                self.stop(ScanEnd::Corrupt("a box shorter than its header"));
                break;
            }
            let end = self.pos.saturating_add(size);
            if &kind != b"moof" {
                if end > self.len {
                    self.stop(ScanEnd::Torn);
                } else {
                    self.pos = end;
                }
                continue;
            }
            self.part(size)?;
        }
        Ok(())
    }

    /// The `moof` at `pos` of `size` bytes, and the `mdat` after it.
    fn part(&mut self, size: u64) -> Result<(), ReadError> {
        let start = self.pos;
        if size > MAX_MOOF_BYTES {
            self.stop(ScanEnd::Corrupt("a moof over 16 MiB"));
            return Ok(());
        }
        let moof_end = start.saturating_add(size);
        if moof_end > self.len {
            self.stop(ScanEnd::Torn);
            return Ok(());
        }
        let (mut at, mut between) = (moof_end, 0usize);
        let payload = loop {
            let Some((header, size, kind)) = self.header(at)? else {
                self.stop(ScanEnd::Torn);
                return Ok(());
            };
            if size < header {
                self.stop(ScanEnd::Corrupt("a box shorter than its header"));
                return Ok(());
            }
            let end = at.saturating_add(size);
            match &kind {
                b"mdat" if end > self.len => {
                    self.stop(ScanEnd::Torn);
                    return Ok(());
                }
                b"mdat" => break (at.saturating_add(header), end),
                b"free" | b"skip" if between < MAX_BOXES_BETWEEN => {
                    at = end;
                    between += 1;
                }
                _ => {
                    self.stop(ScanEnd::Corrupt("a moof with no mdat after it"));
                    return Ok(());
                }
            }
        };
        let mut buf = vec![0u8; usize::try_from(size).map_err(|_| ReadError::short())?];
        self.src.read_exact_at(start, &mut buf)?;
        let mut samples = Vec::new();
        if let Err(why) = read_part(&buf, start, payload, &self.known, &mut self.clock, &mut samples) {
            self.stop(ScanEnd::Corrupt(why));
            return Ok(());
        }
        if self.parts >= MAX_PARTS {
            self.stop(ScanEnd::Corrupt("more parts than the reader walks"));
            return Ok(());
        }
        self.parts += 1;
        self.pos = payload.1;
        self.valid_len = payload.1;
        samples.retain(|s| self.known.iter().any(|(id, _)| *id == s.track));
        for sample in &samples {
            self.span(sample);
        }
        self.samples = self.samples.saturating_add(samples.len() as u64);
        self.queue.extend(samples);
        Ok(())
    }

    fn span(&mut self, sample: &SampleRef) {
        let end = sample.dts.saturating_add(u64::from(sample.duration));
        match self.spans.iter_mut().find(|s| s.track == sample.track) {
            Some(span) => span.end_dts = span.end_dts.max(end),
            None => {
                let timescale = self.scales.iter().find(|(id, _)| *id == sample.track).map_or(0, |(_, t)| *t);
                self.spans.push(Span { track: sample.track, timescale, first_dts: sample.dts, end_dts: end });
            }
        }
    }
}

impl<R: ReadAt + ?Sized> Iterator for Scanner<'_, R> {
    type Item = Result<SampleRef, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        if self.queue.is_empty()
            && let Err(error) = self.load()
        {
            self.failed = true;
            return Some(Err(error));
        }
        self.queue.pop_front().map(Ok)
    }
}
