//! Playing a sound: the audio player on FFmpeg (F12C1, D65).
//!
//! [`AudioPlayer::play`] starts FFmpeg (an argument vector, see
//! `play_args.rs`) on one checked [`PlayInput`] and answers a [`PlayStream`]
//! of frames of PCM (S16LE, mono, the speaker's rate) paced in real time, 20 ms
//! each. A WAV that oxrtc reads itself (`ffmpeg.native_audio`) is played with no
//! FFmpeg at all, the same frames at the same pace.
//!
//! Bounded: one process counted in `ffmpeg.max_processes` per sound, a duration
//! (`-t`) and a byte cap, a start timeout and an idle timeout, a bounded queue
//! of frames. Dropping the stream, or cancelling its token, kills FFmpeg (and
//! on Windows everything it started) within a second.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::CancellationToken;
use thiserror::Error;
use tokio::sync::mpsc;

use crate::FfmpegConfig;
use crate::limiter::Limiter;
use crate::native::AudioHttp;
use crate::play_args::{PlayLimits, play_args};
use crate::play_input::PlayInput;
use crate::play_loop::{Item, Ring, Sink, Timing, run};
use crate::play_native::NativeSource;
use crate::play_process::ProcessSource;
use crate::process::{Launch, command, spawn_as};

/// Frames waiting for a reader; a slow reader holds FFmpeg through its pipe.
const QUEUE: usize = 8;

/// One piece of the sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayFrame {
    /// S16LE mono PCM at the stream's rate: 20 ms, the last frame less.
    pub pcm: Bytes,
    /// The time of its first sample in the sound.
    pub offset: Duration,
}

/// Why a sound did not play, or stopped.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlayError {
    /// A rate, volume or duration outside what a sound may be.
    #[error("cannot play: {0}")]
    Limits(String),
    /// `ffmpeg.max_processes` sounds and transcodes are running already.
    #[error("{0}")]
    Busy(String),
    /// FFmpeg did not start.
    #[error("{0}")]
    Spawn(String),
    /// Nothing came within the start timeout.
    #[error("no sound within {0:?}")]
    NoSound(Duration),
    /// The sound stopped coming.
    #[error("the sound stopped for {0:?}")]
    Stalled(Duration),
    /// More sound than the duration allows.
    #[error("more than {0} bytes of sound")]
    TooMuch(u64),
    /// The input has no sound.
    #[error("the input holds no sound")]
    NoAudio,
    /// FFmpeg failed: its exit and last error lines, redacted.
    #[error("ffmpeg failed: {0}")]
    Failed(String),
    /// The input could not be read.
    #[error("{0}")]
    Read(String),
    /// The caller cancelled before the sound began.
    #[error("cancelled")]
    Cancelled,
}

/// A sound being played: its frames, one at a time, on the clock.
#[derive(Debug)]
pub struct PlayStream {
    frames: Frames,
    cancel: CancellationToken,
    rate: u32,
    native: bool,
}

/// Where a stream's frames wait for its reader.
#[derive(Debug)]
enum Frames {
    /// A sound on the clock.
    Channel(mpsc::Receiver<Item>),
    /// A live sound: the newest frames.
    Ring(Arc<Ring>),
}

impl PlayStream {
    /// The next frame, at its time (a live sound's as it was made); an error
    /// once (the last item); `None` when the sound ended or was cancelled.
    pub async fn next(&mut self) -> Option<Result<PlayFrame, PlayError>> {
        match &mut self.frames {
            Frames::Channel(frames) => frames.recv().await,
            Frames::Ring(ring) => ring.pop().await,
        }
    }

    /// Frames of a live sound lost because the reader was behind: the oldest
    /// go, so that what is heard is never more than `PlayLimits::backlog` old.
    /// Always 0 for a sound on the clock, which waits for its reader.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        match &self.frames {
            Frames::Channel(_) => 0,
            Frames::Ring(ring) => ring.dropped(),
        }
    }

    /// The rate of the PCM, in samples a second.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Whether the sound is decoded by oxrtc itself, with no FFmpeg.
    #[must_use]
    pub fn is_native(&self) -> bool {
        self.native
    }

    /// Ends the sound: FFmpeg is killed.
    pub fn stop(&self) {
        self.cancel.cancel();
    }
}

impl Drop for PlayStream {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Plays sounds: one FFmpeg per sound, or none for a WAV read natively.
pub struct AudioPlayer {
    launch: Launch,
    limiter: Limiter,
    native_audio: bool,
    http: Option<Arc<dyn AudioHttp>>,
}

impl std::fmt::Debug for AudioPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioPlayer").field("launch", &self.launch).finish_non_exhaustive()
    }
}

impl AudioPlayer {
    /// A player with its own process cap (`config.max_processes`); the binary
    /// takes [`FfmpegFactory::audio_player`](crate::FfmpegFactory::audio_player)
    /// instead, which shares the sources' cap.
    #[must_use]
    pub fn new(config: &FfmpegConfig) -> Self {
        Self::with_launch(Launch::new(config), Limiter::new(config.max_processes), config.native_audio)
    }

    pub(crate) fn with_launch(launch: Launch, limiter: Limiter, native_audio: bool) -> Self {
        Self { launch, limiter, native_audio, http: None }
    }

    /// The same player, reading a WAV over HTTP itself with `http` (the
    /// webcams' client, which the binary hands over).
    #[must_use]
    pub fn with_audio_http(mut self, http: Arc<dyn AudioHttp>) -> Self {
        self.http = Some(http);
        self
    }

    /// Starts `input`: `Ok` once FFmpeg runs (or the native reader has its
    /// first bytes to read), the frames then arrive on the stream. Cancelling
    /// `cancel`, or dropping the stream, ends it.
    ///
    /// # Errors
    ///
    /// The limits are not playable, the process cap is reached, or FFmpeg
    /// cannot be started (the message names `ffmpeg.bin`).
    pub async fn play(
        &self,
        input: PlayInput,
        limits: PlayLimits,
        cancel: CancellationToken,
    ) -> Result<PlayStream, PlayError> {
        limits.check().map_err(PlayError::Limits)?;
        let cancel = cancel.child_token();
        let timing = Timing {
            rate: limits.rate,
            lead: limits.lead,
            start_timeout: limits.start_timeout,
            idle_timeout: limits.idle_timeout,
            byte_cap: limits.byte_cap(),
        };
        // Opening a WAV over HTTP waits for the server: a cancel is heard then too.
        let opened = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(PlayError::Cancelled),
            opened = self.native(&input, &limits) => opened,
        };
        let (source, native): (Box<dyn crate::play_loop::PcmSource>, bool) = match opened {
            Some(source) => (Box::new(source), true),
            None => (Box::new(self.process(&input, &limits).await?), false),
        };
        let token = cancel.clone();
        let frames = if input.realtime() {
            let (tx, frames) = mpsc::channel(QUEUE);
            tokio::spawn(async move {
                let ended = run(source, Sink::Paced(tx), token, timing).await;
                tracing::debug!(?ended, "play: ended");
            });
            Frames::Channel(frames)
        } else {
            // A live input is not held to the clock: its frames go out as they
            // come, and a reader that is behind loses the oldest.
            let ring = Arc::new(Ring::new(limits.backlog_frames()));
            let (sink, task_ring) = (Sink::Live(ring.clone()), ring.clone());
            tokio::spawn(async move {
                let ended = run(source, sink, token, timing).await;
                task_ring.end();
                tracing::debug!(?ended, "play: ended");
            });
            Frames::Ring(ring)
        };
        Ok(PlayStream { frames, cancel, rate: limits.rate, native })
    }

    /// The native reader for `input`, when it is a WAV oxrtc takes.
    async fn native(&self, input: &PlayInput, limits: &PlayLimits) -> Option<NativeSource> {
        if !self.native_audio {
            return None;
        }
        NativeSource::open(input, limits, self.http.clone()).await
    }

    /// FFmpeg on `input`, started.
    async fn process(&self, input: &PlayInput, limits: &PlayLimits) -> Result<ProcessSource, PlayError> {
        let permit = self.limiter.try_acquire().map_err(|e| PlayError::Busy(e.to_string()))?;
        let args = play_args(input, limits);
        let launch = match input.path() {
            Some(path) => self.launch.reading(path),
            None => self.launch.clone(),
        };
        let command = command(&launch, &args, std::process::Stdio::null(), std::process::Stdio::piped());
        let process = spawn_as("play", command, &launch.bin)
            .await
            .map_err(|e| PlayError::Spawn(format!("{e}: the ffmpeg.bin key names the FFmpeg executable")))?;
        Ok(ProcessSource::new(process, permit, input.to_string()))
    }
}

#[cfg(test)]
#[path = "play_tests.rs"]
mod tests;
