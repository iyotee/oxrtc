//! One stream's recorder: a consumer of the stream, of the recorder class,
//! whose events the segmenter turns into what its sink writes.
//!
//! It holds an on-demand source open (MediaMTX 1.21.3 records only a path
//! that is already up). A subscription that fails or ends is made again after
//! a pause that doubles from 2 s to 30 s. A sink that fails loses the open
//! segment: the recorder goes on reading and starts a new run after the same
//! pause. A source silent for 10 s has its segment closed, so that the file
//! is complete while the camera is away.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use oxrtc_core::backoff::Backoff;
use oxrtc_core::queue::ConsumerClass;
use oxrtc_core::{CancellationToken, ConsumerTag, Event, Refusals, Stream, Subscription, Want};
use tokio::time::Instant;

use crate::section::RecordSettings;
use crate::segmenter::{Action, Segmenter, Taken};
use crate::sink::{EndReason, SegmentSink, SinkError};
use crate::status::{Board, SegmentSummary, State};

/// The recorder's `type` in the stream's consumers, and its `remote_addr`.
pub const CONSUMER_KIND: &str = "record";

/// The recorder's pauses.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pauses {
    /// A source silent this long has its segment closed.
    pub(crate) idle: Duration,
    /// A part is closed this long after `part_ms` when no frame closed it.
    pub(crate) slack: Duration,
    /// The first pause before a retry.
    pub(crate) retry: Duration,
    /// The longest.
    pub(crate) retry_max: Duration,
    /// A run that held this long makes the next pause the first one again.
    pub(crate) healthy: Duration,
}

impl Default for Pauses {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(10),
            slack: Duration::from_millis(500),
            retry: Duration::from_secs(2),
            retry_max: Duration::from_secs(30),
            healthy: Duration::from_secs(60),
        }
    }
}

/// How often a sink that keeps failing is said.
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// What a recorder is made of.
pub(crate) struct Recorder {
    pub(crate) stream: Arc<Stream>,
    pub(crate) settings: RecordSettings,
    /// The wall time of the hub's epoch.
    pub(crate) epoch_wall: SystemTime,
    pub(crate) sink: Box<dyn SegmentSink>,
    pub(crate) board: Board,
    pub(crate) cancel: CancellationToken,
    pub(crate) pauses: Pauses,
}

/// The run of one subscription.
struct Run {
    segmenter: Segmenter,
    actions: Vec<Action>,
    /// When the latest frame came.
    heard: Instant,
    /// Since when samples have waited for their part to be closed.
    waiting: Option<Instant>,
    /// The sink failed: nothing is written before this.
    paused: Option<Instant>,
    /// The open segment: number, wall time and bytes.
    open: Option<(u64, SystemTime, u64)>,
    /// Since when the sink has taken everything.
    since: Instant,
}

impl Recorder {
    /// Records until it is cancelled or its stream is removed.
    pub(crate) async fn run(mut self) {
        let want = match Want::from_query(&self.settings.want) {
            Ok(want) => want,
            Err(error) => {
                self.board.error(format!("record.want: {error}"));
                self.board.state(State::Error);
                return;
            }
        };
        let tag = ConsumerTag::new(CONSUMER_KIND).with_class(ConsumerClass::Recorder).with_remote(CONSUMER_KIND);
        let mut backoff = Backoff::new(self.pauses.retry, self.pauses.retry_max);
        let mut failures = Refusals::every(REPORT_EVERY);
        let cancel = self.cancel.clone();
        let stream = self.stream.clone();
        loop {
            self.board.state(State::Starting);
            let subscribed = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                subscribed = stream.subscribe(&want, tag.clone()) => subscribed,
            };
            match subscribed {
                Ok(subscription) => self.read(subscription, &mut backoff, &mut failures).await,
                Err(error) => {
                    self.board.error(error.to_string());
                    self.board.state(State::Error);
                }
            }
            if cancel.is_cancelled() || stream.is_closed() {
                break;
            }
            self.board.restart();
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(backoff.next_delay()) => {}
            }
        }
        self.board.state(State::Stopped);
    }

    /// Reads one subscription until it ends or the recorder is cancelled.
    async fn read(&mut self, mut subscription: Subscription, backoff: &mut Backoff, failures: &mut Refusals) {
        let mut run = Run {
            segmenter: Segmenter::new(&self.settings, self.epoch_wall),
            actions: Vec::new(),
            heard: Instant::now(),
            waiting: None,
            paused: None,
            open: None,
            since: Instant::now(),
        };
        self.board.state(State::Waiting);
        let cancel = self.cancel.clone();
        loop {
            let silent_at = run.open.map(|_| run.heard + self.pauses.idle);
            let flush_at = run.waiting.map(|since| since + self.settings.part + self.pauses.slack);
            let mut end = false;
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    run.segmenter.finish(EndReason::Stopped, &mut run.actions);
                    end = true;
                }
                event = subscription.recv() => match event {
                    Ok(Event::Tracks(tracks)) => {
                        let taken = run.segmenter.tracks(&tracks, &mut run.actions);
                        self.tracks_taken(&taken, &run.segmenter);
                    }
                    Ok(Event::Frame { track, frame }) => {
                        run.heard = Instant::now();
                        if run.paused.is_none_or(|until| run.heard >= until) {
                            run.paused = None;
                            run.segmenter.frame(track, frame, &mut run.actions);
                        }
                    }
                    Ok(Event::Discontinuity) => {
                        self.board.hole();
                        run.segmenter.finish(EndReason::Lost, &mut run.actions);
                    }
                    Err(why) => {
                        run.segmenter.finish(EndReason::SourceEnded, &mut run.actions);
                        self.board.error(why.to_string());
                        end = true;
                    }
                },
                () = sleep_until(silent_at) => {
                    run.segmenter.finish(EndReason::Idle, &mut run.actions);
                    self.board.state(State::Waiting);
                }
                () = sleep_until(flush_at) => run.segmenter.flush_part(&mut run.actions),
            }
            if let Err(error) = self.write(&mut run).await {
                self.sink.abandon().await;
                run.segmenter.abandon();
                run.actions.clear();
                run.open = None;
                run.paused = Some(Instant::now() + backoff.next_delay());
                if let Some(failed) = failures.refused() {
                    tracing::warn!(stream = self.stream.name(), failed, "record: cannot write: {error}");
                }
                self.board.sink_failed(error.to_string());
                self.board.state(State::Error);
            } else if run.open.is_some() && run.since.elapsed() >= self.pauses.healthy {
                backoff.reset();
            }
            if run.segmenter.pending() {
                run.waiting.get_or_insert_with(Instant::now);
            } else {
                run.waiting = None;
            }
            if end {
                return;
            }
        }
    }

    fn tracks_taken(&self, taken: &Taken, segmenter: &Segmenter) {
        if *taken == Taken::Same {
            return;
        }
        let skipped = segmenter.skipped_codecs();
        self.board.skipped(skipped);
        if !skipped.is_empty() {
            let skipped = skipped.join(",");
            tracing::warn!(stream = self.stream.name(), %skipped, "record: codecs that cannot be written are left out");
        }
        match taken {
            Taken::Unsupported => self.board.state(State::Unsupported),
            _ => self.board.state(State::Waiting),
        }
    }

    /// Hands the sink what the segmenter made.
    async fn write(&mut self, run: &mut Run) -> Result<(), SinkError> {
        let stream = self.stream.name();
        for action in std::mem::take(&mut run.actions) {
            match action {
                Action::Open(start) => {
                    self.sink.open(&start).await?;
                    self.board.opened(start.init.len());
                    self.board.state(State::Recording);
                    run.open = Some((start.number, start.wall, start.init.len() as u64));
                    tracing::debug!(stream, segment = start.number, "record: segment opened");
                }
                Action::Part(part) => {
                    let bytes = part.bytes.len();
                    self.sink.write(part).await?;
                    self.board.part(bytes);
                    // What comes after this part has waited since now.
                    run.waiting = None;
                    if let Some(open) = run.open.as_mut() {
                        open.2 += bytes as u64;
                    }
                }
                Action::Close(end) => {
                    self.sink.close(end).await?;
                    if let Some((number, wall, bytes)) = run.open.take() {
                        let (duration, reason) = (end.duration, end.reason);
                        self.board.closed(SegmentSummary { number, wall, duration, bytes, reason });
                        tracing::info!(
                            stream,
                            segment = number,
                            milliseconds = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
                            bytes,
                            reason = reason.as_str(),
                            "record: segment closed"
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
