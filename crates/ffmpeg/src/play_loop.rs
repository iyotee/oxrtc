//! The loop every sound goes through (D65): a source of PCM, cut into frames
//! of 20 ms and handed out in real time, whatever produced it (FFmpeg, or the
//! native WAV reader).
//!
//! Pacing is done here, on the output, besides FFmpeg's `-re`: a source that
//! gives its sound at the speed of a disk (a WAV over a fast network, the
//! native reader) is held to the clock all the same, and a source that is
//! live is not delayed (a frame behind its time goes out at once).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use oxrtc_core::{BoxFuture, CancellationToken};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use crate::play::{PlayError, PlayFrame};

/// The length of a frame handed out.
pub const FRAME: Duration = Duration::from_millis(20);

/// How far behind its time a frame may be before the clock is moved to it:
/// after a stall the frames that follow are not released in a burst to catch up.
const MAX_BEHIND: Duration = Duration::from_millis(500);

/// Where the sound comes from. Implemented for FFmpeg's output and for the
/// native reader.
pub(crate) trait PcmSource: Send {
    /// The next piece of S16LE mono PCM; `None` at the end. Cancel safe.
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Bytes>, PlayError>>;
    /// The end of the run: its outcome (FFmpeg's exit status), once `read` gave `None`.
    fn finish(&mut self) -> BoxFuture<'_, Result<(), PlayError>>;
    /// Ends the run now: kills the process and waits, a second at most, until
    /// it is gone.
    fn abort(&mut self) -> BoxFuture<'_, ()>;
}

/// The clock frames are handed out by.
#[derive(Debug)]
pub(crate) struct Pacer {
    start: Option<Instant>,
    rate: u32,
    lead: Duration,
}

impl Pacer {
    pub(crate) fn new(rate: u32, lead: Duration) -> Self {
        Self { start: None, rate: rate.max(1), lead }
    }

    /// The time `samples` samples after the first are due, `now` being the time of asking.
    pub(crate) fn due(&mut self, samples: u64, now: Instant) -> Instant {
        let offset = Duration::from_nanos(samples.saturating_mul(1_000_000_000) / u64::from(self.rate));
        let start = *self.start.get_or_insert(now);
        let due = (start + offset).checked_sub(self.lead).unwrap_or(start);
        if now > due + MAX_BEHIND {
            // A stall: the sound that comes after is on the clock from here.
            self.start = Some((now + self.lead).checked_sub(offset).unwrap_or(now));
            return now;
        }
        due
    }
}

/// How the run ended, for the log.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The sound ended, or was cancelled, or its reader went away.
    Done,
    /// An error was handed to the reader.
    Failed,
}

/// How a run is timed and bounded.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) rate: u32,
    pub(crate) lead: Duration,
    /// The first read has this long to give something.
    pub(crate) start_timeout: Duration,
    /// Each later one has this long.
    pub(crate) idle_timeout: Duration,
    /// More than this many bytes of sound ends the run.
    pub(crate) byte_cap: u64,
}

pub(crate) type Item = Result<PlayFrame, PlayError>;

/// Where the frames go: to a reader on the clock, or, for a live input, to a
/// ring that keeps the newest ones.
pub(crate) enum Sink {
    /// Handed out when their time comes; a slow reader holds the run.
    Paced(mpsc::Sender<Item>),
    /// Handed out as they are made: the reader that is behind loses the
    /// oldest, so that a live sound is never held back.
    Live(Arc<Ring>),
}

impl Sink {
    /// Resolves when nobody will read any more.
    async fn closed(&self) {
        match self {
            Self::Paced(tx) => tx.closed().await,
            Self::Live(_) => std::future::pending().await,
        }
    }

    /// Gives the one error of the run.
    async fn fail(&self, error: PlayError) {
        match self {
            Self::Paced(tx) => {
                let _ = tx.send(Err(error)).await;
            }
            Self::Live(ring) => ring.fail(error),
        }
    }

    /// Hands a frame out at its time (paced) or at once (live). `false` when the
    /// run is over (cancelled, or nobody reads any more).
    async fn put(&self, cancel: &CancellationToken, pacer: &mut Pacer, samples: u64, frame: PlayFrame) -> bool {
        let tx = match self {
            Self::Live(ring) => {
                ring.push(frame);
                // Other tasks get their turn: a source that is far faster than the clock is not a busy loop.
                tokio::task::yield_now().await;
                return !cancel.is_cancelled();
            }
            Self::Paced(tx) => tx,
        };
        let due = pacer.due(samples, Instant::now());
        tokio::select! {
            biased;
            () = cancel.cancelled() => return false,
            () = tx.closed() => return false,
            () = tokio::time::sleep_until(due) => {}
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => false,
            sent = tx.send(Ok(frame)) => sent.is_ok(),
        }
    }
}

/// The newest frames of a live sound, for a reader that may be behind.
#[derive(Debug)]
pub(crate) struct Ring {
    state: Mutex<RingState>,
    wake: Notify,
    capacity: usize,
}

#[derive(Debug, Default)]
struct RingState {
    frames: VecDeque<PlayFrame>,
    error: Option<PlayError>,
    ended: bool,
    dropped: u64,
}

impl Ring {
    pub(crate) fn new(capacity: usize) -> Self {
        Self { state: Mutex::default(), wake: Notify::new(), capacity: capacity.max(1) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, RingState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a frame, the oldest one going if the ring is full.
    pub(crate) fn push(&self, frame: PlayFrame) {
        {
            let mut state = self.state();
            if state.frames.len() >= self.capacity {
                state.frames.pop_front();
                state.dropped += 1;
            }
            state.frames.push_back(frame);
        }
        self.wake.notify_one();
    }

    pub(crate) fn fail(&self, error: PlayError) {
        self.state().error = Some(error);
        self.wake.notify_one();
    }

    /// No more frames will come.
    pub(crate) fn end(&self) {
        self.state().ended = true;
        self.wake.notify_one();
    }

    /// Frames lost to a reader that was behind.
    pub(crate) fn dropped(&self) -> u64 {
        self.state().dropped
    }

    /// The next frame, then the error, then `None`.
    pub(crate) async fn pop(&self) -> Option<Item> {
        loop {
            {
                let mut state = self.state();
                if let Some(frame) = state.frames.pop_front() {
                    return Some(Ok(frame));
                }
                if let Some(error) = state.error.take() {
                    return Some(Err(error));
                }
                if state.ended {
                    return None;
                }
            }
            self.wake.notified().await;
        }
    }
}

/// Reads `source` to its end and hands out its frames, one every 20 ms of
/// sound: on the clock, or as they come for a live sound.
pub(crate) async fn run(
    mut source: Box<dyn PcmSource>,
    sink: Sink,
    cancel: CancellationToken,
    timing: Timing,
) -> Ended {
    let Timing { rate, lead, start_timeout, idle_timeout, byte_cap } = timing;
    let frame_bytes = (rate as usize / 50).max(1) * 2;
    let mut pacer = Pacer::new(rate, lead);
    let mut pending = BytesMut::with_capacity(frame_bytes * 4);
    let mut total: u64 = 0;
    let mut samples: u64 = 0;
    loop {
        let wait = if total == 0 { start_timeout } else { idle_timeout };
        let read = tokio::select! {
            biased;
            () = cancel.cancelled() => { source.abort().await; return Ended::Done }
            () = sink.closed() => { source.abort().await; return Ended::Done }
            read = tokio::time::timeout(wait, source.read()) => read,
        };
        let piece = match read {
            Err(_) => {
                source.abort().await;
                sink.fail(if total == 0 { PlayError::NoSound(wait) } else { PlayError::Stalled(wait) }).await;
                return Ended::Failed;
            }
            Ok(Err(error)) => {
                source.abort().await;
                sink.fail(error).await;
                return Ended::Failed;
            }
            Ok(Ok(piece)) => piece,
        };
        let Some(piece) = piece else { break };
        total = total.saturating_add(piece.len() as u64);
        if total > byte_cap {
            source.abort().await;
            sink.fail(PlayError::TooMuch(byte_cap)).await;
            return Ended::Failed;
        }
        pending.extend_from_slice(&piece);
        while pending.len() >= frame_bytes {
            let pcm = pending.split_to(frame_bytes).freeze();
            let offset = Duration::from_nanos(samples.saturating_mul(1_000_000_000) / u64::from(rate.max(1)));
            if !sink.put(&cancel, &mut pacer, samples, PlayFrame { pcm, offset }).await {
                source.abort().await;
                return Ended::Done;
            }
            samples += (frame_bytes / 2) as u64;
        }
    }
    // The last piece: whole samples, shorter than a frame.
    let rest = pending.len() - pending.len() % 2;
    if rest > 0 {
        let offset = Duration::from_nanos(samples.saturating_mul(1_000_000_000) / u64::from(rate.max(1)));
        let pcm = pending.split_to(rest).freeze();
        if !sink.put(&cancel, &mut pacer, samples, PlayFrame { pcm, offset }).await {
            source.abort().await;
            return Ended::Done;
        }
    }
    let outcome = match source.finish().await {
        Ok(()) if total == 0 => Err(PlayError::NoAudio),
        other => other,
    };
    match outcome {
        Ok(()) => Ended::Done,
        Err(error) => {
            sink.fail(error).await;
            Ended::Failed
        }
    }
}

#[cfg(test)]
#[path = "play_loop_tests.rs"]
mod tests;
