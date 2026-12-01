//! The task that keeps a line open: frames from the input to the speaker
//! (through the converter when there is one), the speaker's session closed
//! when idle and opened again by the next frame, the line ended at its
//! duration, by a takeover, by its handle or its stream, or when the speaker
//! goes.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::info::TalkState;
use crate::talk::{
    TalkAdapter, TalkConverter, TalkError, TalkFormat, TalkFrame, TalkLimits, TalkOpen, TalkSendError, Talker,
};
use crate::talk_line::{TalkLine, TalkReceiver};
use crate::talk_seat::{Ending, Lease, TalkInfo};

/// An open session at the speaker: its line, its converter, its own token.
pub(crate) struct Session {
    line: TalkLine,
    converter: Option<Box<dyn TalkConverter>>,
    _guard: DropGuard,
}

impl Session {
    pub(crate) async fn open(
        talker: &Arc<dyn Talker>,
        format: &TalkFormat,
        limits: &TalkLimits,
        info: &TalkInfo,
        ending: &Ending,
        closed: &CancellationToken,
    ) -> Result<Self, TalkError> {
        // Its own token: closing an idle session ends it without ending the line.
        let token = ending.token.child_token();
        let open = TalkOpen { cancel: token.clone(), budget: limits.queue, counters: info.out.clone() };
        let opened = talker.open(format.clone(), open);
        let result = tokio::select! {
            biased;
            () = ending.token.cancelled() => Err(ending.reason().unwrap_or(TalkError::Stopped)),
            () = closed.cancelled() => Err(TalkError::Stopped),
            line = timeout(limits.open_timeout, opened) => line.unwrap_or(Err(TalkError::TimedOut(limits.open_timeout))),
        };
        match result {
            Ok(line) => Ok(Self { line, converter: None, _guard: token.drop_guard() }),
            Err(error) => {
                token.cancel();
                ending.end(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn with_converter(mut self, converter: Option<Box<dyn TalkConverter>>) -> Self {
        self.converter = converter;
        self
    }
}

enum Event {
    Ended(TalkError),
    Out(Result<TalkFrame, TalkError>),
}

async fn session_event(session: &mut Option<Session>) -> Event {
    let Some(session) = session else { return std::future::pending().await };
    match &mut session.converter {
        Some(converter) => tokio::select! {
            reason = session.line.ended() => Event::Ended(reason),
            out = converter.next() => Event::Out(out),
        },
        None => Event::Ended(session.line.ended().await),
    }
}

/// Everything a line's task owns.
pub(crate) struct Task {
    pub(crate) talker: Arc<dyn Talker>,
    pub(crate) speaker_format: TalkFormat,
    pub(crate) input_format: TalkFormat,
    pub(crate) adapter: Option<Arc<dyn TalkAdapter>>,
    pub(crate) limits: TalkLimits,
    pub(crate) input: TalkReceiver,
    pub(crate) session: Option<Session>,
    pub(crate) info: Arc<TalkInfo>,
    pub(crate) ending: Arc<Ending>,
    pub(crate) closed: CancellationToken,
    pub(crate) lease: Arc<Lease>,
    pub(crate) max_duration: Duration,
    pub(crate) source: String,
    pub(crate) stream: String,
}

impl Task {
    pub(crate) async fn run(mut self) {
        let reason = self.keep().await;
        tracing::debug!(stream = %self.stream, source = %self.source, %reason, "talk line ended");
        self.ending.end(reason);
        self.info.set(TalkState::Ended);
        self.session = None;
        self.input.end(TalkError::Stopped);
        self.lease.release();
    }

    async fn keep(&mut self) -> TalkError {
        let deadline = Instant::now() + self.max_duration;
        let mut last_frame = Instant::now();
        loop {
            let idle_at = last_frame + self.limits.idle_timeout;
            let idle = self.session.is_some();
            tokio::select! {
                biased;
                () = self.ending.token.cancelled() => return self.ending.reason().unwrap_or(TalkError::Stopped),
                () = self.closed.cancelled() => return TalkError::Stopped,
                () = sleep_until(deadline) => {
                    return TalkError::Limit(format!("a line lasts {} s at most", self.max_duration.as_secs()));
                }
                event = session_event(&mut self.session) => match event {
                    Event::Ended(reason) => return reason,
                    Event::Out(Ok(frame)) => {
                        if let Err(error) = self.forward(frame) {
                            return error;
                        }
                    }
                    Event::Out(Err(error)) => return error,
                },
                frame = self.input.recv() => {
                    let Some(frame) = frame else { return TalkError::Stopped };
                    last_frame = Instant::now();
                    if let Err(error) = self.accept(frame).await {
                        return error;
                    }
                }
                () = sleep_until(idle_at), if idle => {
                    tracing::debug!(stream = %self.stream, source = %self.source, "talk line idle: the speaker's session is closed");
                    self.session = None;
                    self.info.set(TalkState::Idle);
                }
            }
        }
    }

    /// A frame of the input: the speaker's session is opened if it was closed
    /// for idleness, then the frame goes through the converter or straight on.
    async fn accept(&mut self, frame: TalkFrame) -> Result<(), TalkError> {
        if self.session.is_none() {
            self.info.set(TalkState::Opening);
            let mut session =
                Session::open(&self.talker, &self.speaker_format, &self.limits, &self.info, &self.ending, &self.closed)
                    .await?;
            if let Some(adapter) = &self.adapter {
                session.converter = Some(adapter.converter(&self.input_format, &self.speaker_format)?);
            }
            self.session = Some(session);
            self.info.set(TalkState::Open);
        }
        let Some(session) = self.session.as_mut() else { return Ok(()) };
        match session.converter.as_mut() {
            Some(converter) => {
                converter.push(frame, Instant::now())?;
                *self.info.converter.lock().unwrap_or_else(PoisonError::into_inner) = converter.stats();
                Ok(())
            }
            None => self.forward(frame),
        }
    }

    /// A frame for the speaker. A frame the line refuses (empty, larger than
    /// its queue) is dropped; a line that ended ends this one.
    fn forward(&mut self, frame: TalkFrame) -> Result<(), TalkError> {
        let Some(session) = self.session.as_mut() else { return Ok(()) };
        match session.line.send(frame) {
            Ok(()) => {}
            Err(TalkSendError::Ended(reason)) => return Err(reason),
            Err(refused) => {
                self.info.out.dropped.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(stream = %self.stream, %refused, "a frame for the speaker was refused");
            }
        }
        if let Some(converter) = session.converter.as_ref() {
            *self.info.converter.lock().unwrap_or_else(PoisonError::into_inner) = converter.stats();
        }
        Ok(())
    }
}
