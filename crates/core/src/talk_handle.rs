//! The handle of an open line: what the caller of [`Stream::open_talk`] holds.

use std::sync::Arc;

use crate::info::TalkState;
use crate::talk::{ConverterStats, TalkError, TalkFormat, TalkFrame, TalkSendError};
use crate::talk_line::{LineStats, TalkLine};
use crate::talk_seat::{Ending, Lease, TalkInfo};

/// An open line: frames of the input's format go in through [`Self::send`].
/// Dropping the handle ends the line and frees its place at the speaker.
pub struct TalkHandle {
    input: TalkLine,
    ending: Arc<Ending>,
    info: Arc<TalkInfo>,
    lease: Arc<Lease>,
    input_format: TalkFormat,
    speaker_format: TalkFormat,
}

impl std::fmt::Debug for TalkHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkHandle")
            .field("source", &self.info.source)
            .field("input", &self.info.input)
            .field("speaker", &self.info.speaker)
            .field("state", &self.state())
            .finish()
    }
}

/// What a line has carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TalkStats {
    /// Frames of the input accepted, and the bytes of them.
    pub input: LineStats,
    /// Frames the speaker's session was given, bytes, and those lost to its bound.
    pub packets_out: u64,
    /// Bytes given to the speaker's session.
    pub bytes_out: u64,
    /// Frames lost on the way to the speaker's session.
    pub dropped_out: u64,
    /// The converter's own counts.
    pub converter: ConverterStats,
}

impl TalkHandle {
    pub(crate) fn new(
        input: TalkLine,
        ending: Arc<Ending>,
        info: Arc<TalkInfo>,
        lease: Arc<Lease>,
        input_format: TalkFormat,
        speaker_format: TalkFormat,
    ) -> Self {
        Self { input, ending, info, lease, input_format, speaker_format }
    }

    /// Queues a frame of the input's format. Never blocks: a line that falls
    /// behind loses its oldest frames, which [`Self::stats`] counts.
    pub fn send(&self, frame: TalkFrame) -> Result<(), TalkSendError> {
        if let Some(reason) = self.ending.reason() {
            return Err(TalkSendError::Ended(reason));
        }
        self.input.send(frame)
    }

    /// The format the input's frames are in.
    pub fn input_format(&self) -> &TalkFormat {
        &self.input_format
    }

    /// The format the speaker takes.
    pub fn speaker_format(&self) -> &TalkFormat {
        &self.speaker_format
    }

    /// The source whose speaker this is, redacted.
    pub fn source(&self) -> &str {
        &self.info.source
    }

    /// Where the line stands.
    pub fn state(&self) -> TalkState {
        self.info.state()
    }

    /// What the line has carried.
    pub fn stats(&self) -> TalkStats {
        let snapshot = self.info.snapshot();
        TalkStats {
            input: self.input.stats(),
            packets_out: snapshot.packets_out,
            bytes_out: snapshot.bytes_out,
            dropped_out: snapshot.dropped_out,
            converter: snapshot.converter,
        }
    }

    /// Why the line ended, if it did.
    pub fn end_reason(&self) -> Option<TalkError> {
        self.ending.reason()
    }

    /// Resolves, with the reason, when the line ends.
    pub async fn ended(&self) -> TalkError {
        self.ending.token.cancelled().await;
        self.ending.reason().unwrap_or(TalkError::Stopped)
    }

    /// Ends the line now (`TalkError::Stopped`).
    pub fn stop(&self) {
        self.ending.end(TalkError::Stopped);
        self.lease.release();
    }
}

impl Drop for TalkHandle {
    fn drop(&mut self) {
        self.stop();
    }
}
