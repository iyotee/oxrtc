//! Playing a sound on a speaker (F12C): the traits the binary implements with
//! FFmpeg's audio player, and the routes that start a playback
//! (`POST /api/ffmpeg`, `POST /api/streams?dst=&src=`) use. The API names no codec and
//! starts no process: it asks for a sound and reads its PCM frames.

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::tts::SpeechRequest;
use oxrtc_core::{BoxFuture, CancellationToken};
use thiserror::Error;

/// How a sound is read: the rate of the input says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackPacing {
    /// A file at its own rate, another stream of this server as it comes.
    #[default]
    Auto,
    /// At the rate of the sound (go2rtc's `#input=file`).
    Realtime,
    /// As it is made; what the reader is behind by is dropped, never queued.
    Live,
}

/// One sound to play.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackRequest {
    /// A URL or a file of the media directories: checked by the player, never
    /// by the route, and never logged raw.
    pub input: String,
    /// A phrase to speak instead of `input`, which is then empty.
    pub speech: Option<SpeechRequest>,
    /// How it is paced.
    pub pacing: PlaybackPacing,
    /// Samples a second of the PCM wanted (the speaker's rate).
    pub rate: u32,
    /// A gain, 0 to 4.
    pub volume: Option<f32>,
    /// A local file again and again, until `max_duration`.
    pub looped: bool,
    /// The longest sound played.
    pub max_duration: Duration,
    /// The input is this server's own RTSP address of one of its streams (the
    /// route built it from a stream name that exists): the policy that bars a
    /// loopback address or a URL does not apply to it.
    pub own: bool,
}

/// 20 ms of sound: S16LE, mono, at the stream's rate (the last one less).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackFrame {
    /// The samples.
    pub pcm: Bytes,
    /// The time of the first one in the sound.
    pub offset: Duration,
}

/// Why a sound did not play. Each says what the route answers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlaybackError {
    /// The input is not one the server plays (`400`).
    #[error("{0}")]
    Invalid(String),
    /// The policy refuses it; the text names the key (`403`).
    #[error("{0}")]
    Forbidden(String),
    /// No such file (`404`).
    #[error("{0}")]
    NotFound(String),
    /// Every slot is taken (`503`).
    #[error("{0}")]
    Busy(String),
    /// Anything else: FFmpeg missing or failed, an input with no sound (`500`).
    #[error("{0}")]
    Failed(String),
}

/// A sound being played: PCM frames on the clock (a live one as it is made).
pub trait PlaybackStream: Send {
    /// The next frame; an error once, as the last item; `None` at the end.
    fn next(&mut self) -> BoxFuture<'_, Option<Result<PlaybackFrame, PlaybackError>>>;
    /// The rate of the PCM.
    fn rate(&self) -> u32;
    /// Frames of a live sound dropped for a reader that was behind.
    fn dropped(&self) -> u64;
}

/// Plays sounds: implemented by the binary over FFmpeg's audio player.
pub trait AudioPlayback: Send + Sync + 'static {
    /// Starts `request`; the stream ends with `cancel` or when it is dropped, its
    /// process killed within a second.
    fn play(
        &self,
        request: PlaybackRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<Box<dyn PlaybackStream>, PlaybackError>>;
}
