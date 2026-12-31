//! The pump: bytes from any `AsyncRead` through the sniffer and a reader to a
//! [`ProducerSink`].
//!
//! One read buffer of 64 KiB, and the head of the stream while the format is
//! told (at most `probe_bytes`): the pump holds no more than that and what the
//! reader holds itself. A stream that is not a format this build reads ends
//! the source with a reason that names the kind of thing it was, never a byte
//! of it (go2rtc's `magic` prints the first four in hex, so whoever adds a
//! `tcp://` source learns the banner of whatever answered); the bytes go to
//! the debug log only.

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{CancellationToken, Frame, ProducerSink, PublishError, SourceError};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::Instant;

use crate::counters::PumpCounters;
use crate::format::Format;
use crate::identify::identify;
use crate::pace::Clock;
use crate::reader::{Dating, Note, RawError, RawReader, ReaderOptions, Unit};
use crate::registry::Registry;
use crate::sniff::{Sniff, sniff, sniff_at_end};

/// Bytes read at a time.
pub const READ_BYTES: usize = 64 * 1024;
/// The farthest a timeout is set: a spec that says `Duration::MAX` means "never"
/// and must not panic on the clock's overflow (30 days is never for a source).
const FAR: Duration = Duration::from_secs(30 * 24 * 3600);
/// How far media may run ahead of the wall clock when pacing.
pub const DEFAULT_LEAD: Duration = Duration::from_secs(1);

/// How one stream is read.
#[derive(Debug, Clone)]
pub struct PumpSpec {
    /// The format, when the source's fragment says (`#format=`): the bytes are
    /// not sniffed.
    pub format: Option<Format>,
    /// The most bytes of the head read while the format is told.
    pub probe_bytes: usize,
    /// The most time the head takes, from its first byte.
    pub probe: Duration,
    /// Media is never published more than this ahead of the wall clock: a
    /// finite file served over TCP or HTTP plays at its own speed. `None` for a
    /// live source, which is never delayed.
    pub pacing: Option<Duration>,
    /// How long the stream may go without a frame.
    pub stall: Duration,
    /// What the reader is built with.
    pub options: ReaderOptions,
}

impl Default for PumpSpec {
    fn default() -> Self {
        Self {
            format: None,
            probe_bytes: READ_BYTES,
            probe: Duration::from_secs(1),
            pacing: None,
            stall: Duration::from_secs(10),
            options: ReaderOptions::default(),
        }
    }
}

/// Reads byte streams into a sink, with the readers of its registry.
#[derive(Debug, Clone)]
pub struct Pump {
    registry: Arc<Registry>,
    counters: Arc<PumpCounters>,
}

/// `at` plus `by`, never past [`FAR`] and never an overflow.
fn after(at: Instant, by: Duration) -> Instant {
    at + by.min(FAR)
}

fn read_error(error: &std::io::Error) -> SourceError {
    SourceError::Unreachable(format!("read failed: {}", error.kind()))
}

fn raw_error(error: RawError) -> SourceError {
    match error {
        RawError::Protocol(text) => SourceError::Protocol(text),
        RawError::Unsupported(text) => SourceError::Unsupported(text),
    }
}

/// The first bytes of a stream no format took, for the debug log.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn not_recognised(head: &[u8]) -> SourceError {
    tracing::debug!(first_bytes = %hex(head), read = head.len(), "stream of no known format");
    match identify(head) {
        Some(known) if known.media => SourceError::Unsupported(format!(
            "the stream is {}, which this build does not read as a source",
            known.what
        )),
        Some(known) => SourceError::Protocol(format!("the source answered with {}, not media", known.what)),
        None => SourceError::Protocol(format!("no supported format in the first {} bytes of the stream", head.len())),
    }
}

impl Pump {
    /// A pump that builds its readers from `registry`.
    pub fn new(registry: Arc<Registry>) -> Self {
        Self { registry, counters: Arc::new(PumpCounters::default()) }
    }

    /// The same, writing into counters its owner already reports.
    pub fn with_counters(registry: Arc<Registry>, counters: Arc<PumpCounters>) -> Self {
        Self { registry, counters }
    }

    /// The counters of what this pump reads.
    pub fn counters(&self) -> &Arc<PumpCounters> {
        &self.counters
    }

    /// Reads `input` until it ends, fails, stalls, or `cancel` fires (that
    /// is `Ok`). The stream ending is [`SourceError::Ended`].
    pub async fn run<R>(
        &self,
        mut input: R,
        spec: PumpSpec,
        sink: &ProducerSink,
        cancel: CancellationToken,
    ) -> Result<(), SourceError>
    where
        R: AsyncRead + Unpin,
    {
        let mut buf = vec![0u8; READ_BYTES];
        let mut head = Vec::new();
        let (format, skip) = match spec.format {
            Some(format) => (format, 0),
            None => match self.probe(&mut input, &mut head, &mut buf, &spec, &cancel).await? {
                Some(found) => found,
                None => return Ok(()),
            },
        };
        self.counters.set_format(format);
        let mut options = spec.options.clone();
        if options.max_frame_bytes == 0 {
            options.max_frame_bytes = sink.max_frame_bytes();
        }
        let reader = self.registry.build(&format, &options).map_err(raw_error)?;
        let mut session = Session::new(sink, &self.counters, &cancel, reader, &spec);
        self.counters.add_skipped(skip);
        if !session.feed(head.get(skip..).unwrap_or_default()).await? {
            return Ok(());
        }
        drop(head);
        loop {
            let n = tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                read = tokio::time::timeout_at(session.deadline(), input.read(&mut buf)) => match read {
                    Err(_) => return Err(SourceError::Stalled),
                    Ok(Err(error)) => return Err(read_error(&error)),
                    Ok(Ok(n)) => n,
                },
            };
            if n == 0 {
                return session.finish().await;
            }
            self.counters.add_bytes(n);
            if !session.feed(buf.get(..n).unwrap_or_default()).await? {
                return Ok(());
            }
        }
    }

    /// Reads the head until the format is told. `None` when cancelled.
    async fn probe<R: AsyncRead + Unpin>(
        &self,
        input: &mut R,
        head: &mut Vec<u8>,
        buf: &mut [u8],
        spec: &PumpSpec,
        cancel: &CancellationToken,
    ) -> Result<Option<(Format, usize)>, SourceError> {
        let started = Instant::now();
        let mut first_byte: Option<Instant> = None;
        loop {
            match sniff(head) {
                Sniff::Is(format, skip) => return Ok(Some((format, skip))),
                Sniff::Not => return Err(not_recognised(head)),
                Sniff::NeedMore(wanted) if wanted > spec.probe_bytes => {
                    return Err(SourceError::Protocol(format!(
                        "no format told within the {} bytes the probe reads",
                        spec.probe_bytes
                    )));
                }
                Sniff::NeedMore(_) => {}
            }
            let room = READ_BYTES.min(spec.probe_bytes.saturating_sub(head.len())).min(buf.len());
            let deadline = match first_byte {
                Some(at) => after(at, spec.probe),
                None => after(started, spec.stall),
            };
            let slot = buf.get_mut(..room).unwrap_or_default();
            let n = tokio::select! {
                () = cancel.cancelled() => return Ok(None),
                read = tokio::time::timeout_at(deadline, input.read(slot)) => match read {
                    Err(_) if first_byte.is_none() => return Err(SourceError::Stalled),
                    Err(_) => {
                        return match sniff_at_end(head) {
                            Sniff::Is(format, skip) => Ok(Some((format, skip))),
                            _ => Err(SourceError::Protocol(format!(
                                "no format told within {} ms of the stream's first byte",
                                spec.probe.as_millis()
                            ))),
                        };
                    }
                    Ok(Err(error)) => return Err(read_error(&error)),
                    Ok(Ok(n)) => n,
                },
            };
            if n == 0 {
                return match sniff_at_end(head) {
                    Sniff::Is(format, skip) => Ok(Some((format, skip))),
                    _ if head.is_empty() => Err(SourceError::Ended),
                    _ if identify(head).is_some() => Err(not_recognised(head)),
                    _ => Err(SourceError::Protocol("the stream ended before its format could be told".to_owned())),
                };
            }
            first_byte.get_or_insert_with(Instant::now);
            self.counters.add_bytes(n);
            head.extend_from_slice(buf.get(..n).unwrap_or_default());
        }
    }
}

/// One run of a reader into a sink.
struct Session<'a> {
    sink: &'a ProducerSink,
    counters: &'a PumpCounters,
    cancel: &'a CancellationToken,
    reader: Box<dyn RawReader>,
    pacing: Option<Duration>,
    stall: Duration,
    rates: Vec<u32>,
    clock: Clock,
    last_frame: Instant,
    units: Vec<Unit>,
}

impl<'a> Session<'a> {
    fn new(
        sink: &'a ProducerSink,
        counters: &'a PumpCounters,
        cancel: &'a CancellationToken,
        reader: Box<dyn RawReader>,
        spec: &PumpSpec,
    ) -> Self {
        Self {
            sink,
            counters,
            cancel,
            reader,
            pacing: spec.pacing,
            stall: spec.stall,
            rates: Vec::new(),
            clock: Clock::default(),
            last_frame: Instant::now(),
            units: Vec::new(),
        }
    }

    /// When the source has stalled: its stall timeout after its last frame.
    fn deadline(&self) -> Instant {
        after(self.last_frame, self.stall)
    }

    /// Gives the reader bytes and publishes what it makes. `false` when cancelled.
    async fn feed(&mut self, data: &[u8]) -> Result<bool, SourceError> {
        if data.is_empty() {
            return Ok(true);
        }
        let mut units = std::mem::take(&mut self.units);
        units.clear();
        let outcome = self.reader.push(data, &mut units);
        self.counters.held(self.reader.held());
        let go_on = self.emit(&mut units).await;
        self.units = units;
        if let Err(error) = outcome {
            go_on?;
            return Err(raw_error(error));
        }
        go_on
    }

    /// The stream ended: what the reader holds, then the end.
    async fn finish(&mut self) -> Result<(), SourceError> {
        let mut units = std::mem::take(&mut self.units);
        units.clear();
        self.reader.finish(&mut units);
        if !self.emit(&mut units).await? {
            return Ok(());
        }
        Err(SourceError::Ended)
    }

    async fn emit(&mut self, units: &mut Vec<Unit>) -> Result<bool, SourceError> {
        for unit in units.drain(..) {
            match unit {
                Unit::Tracks(tracks) => {
                    self.rates = tracks.iter().map(|t| t.clock_rate).collect();
                    self.sink.set_tracks(tracks).map_err(|e| SourceError::Refused(e.to_string()))?;
                }
                Unit::Frame(frame) => {
                    if !self.frame(frame).await? {
                        return Ok(false);
                    }
                }
                Unit::Discontinuity => self.clock.reset(),
                Unit::Note(Note::Resync { skipped }) => self.counters.add_resync(skipped),
                Unit::Note(Note::Dropped { bytes, .. }) => {
                    self.counters.add_error();
                    self.counters.add_skipped(bytes);
                }
            }
        }
        Ok(true)
    }

    async fn frame(&mut self, mut frame: Frame) -> Result<bool, SourceError> {
        let rate = self.rates.get(usize::from(frame.track)).copied().filter(|r| *r > 0);
        let dating = self.reader.dating();
        let pacing = self.pacing.or_else(|| self.reader.paced().then_some(DEFAULT_LEAD));
        if let Some(rate) = rate
            && (pacing.is_some() || dating == Dating::Stream)
        {
            // By decode time: frames arrive, and are due, in decode order.
            let media_ns = i128::from(frame.decode_time()) * 1_000_000_000 / i128::from(rate);
            let placement = self.clock.place(Instant::now(), media_ns);
            if placement.jumped {
                self.counters.add_clock_jump();
            }
            if let Some(lead) = pacing
                && let Some(release) = placement.due.checked_sub(lead)
                && release > Instant::now()
            {
                tokio::select! {
                    () = self.cancel.cancelled() => return Ok(false),
                    () = tokio::time::sleep_until(release) => {}
                }
            }
            // A paced frame may have waited here since the reader made it: it
            // is dated as it leaves, never in the past of its own publication
            // (the core's timeline and WebRTC's sender reports read it).
            frame.received = match dating {
                Dating::Stream => placement.due.min(Instant::now()),
                Dating::Arrival => Instant::now(),
            };
        }
        match self.sink.publish(frame) {
            Ok(()) => {
                self.counters.add_frame();
                self.last_frame = Instant::now();
            }
            Err(error @ (PublishError::NoTracks | PublishError::UnknownTrack(_))) => {
                return Err(SourceError::Protocol(format!("the reader broke its contract: {error}")));
            }
            Err(_) => self.counters.add_error(),
        }
        Ok(true)
    }
}
