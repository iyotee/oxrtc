//! `GET /api/stream.y4m` (P7), go2rtc's: a stream's picture as raw video,
//! YUV4MPEG2 (`ffplay -f yuv4mpegpipe`, OpenCV, a machine-vision pipeline
//! that wants decoded frames).
//!
//! go2rtc serves it from a source that is already raw (`ffmpeg:camera#raw`,
//! its `output/raw` template, `-f yuv4mpegpipe -`): a stream whose sources are
//! the camera's H.264 answers nothing it can write. Here every stream has it:
//! one FFmpeg per reader is fed the stream's pictures on its standard input
//! (as [`crate::Stills`] feeds one keyframe: Annex B, the parameter sets before
//! a keyframe that lacks them, or Motion JPEG) and writes the pictures
//! YUV4MPEG2 on its standard output, read in chunks into a short bounded queue.
//! A reader that does not read lets the queue fill, then FFmpeg's output pipe,
//! then its input, then the subscription's own queue, which drops what it
//! cannot hold and resumes at a keyframe (`dropped` in the listing): nothing
//! grows.
//!
//! Raw video is large (a 1080p picture at 25 a second is 78 MB/s), so the
//! processes are bounded ([`MAX_READERS`] or `ffmpeg.max_processes`, whichever
//! is lower), and a reader may ask the picture scaled and turned as `frame.jpeg`
//! does ([`oxrtc_core::raw_video::RawOptions`]): the `template` `raw` of the configuration names the codec
//! (`-c:v rawvideo`).

use std::process::Stdio;
use std::sync::Arc;

use bytes::{Bytes, BytesMut};
use oxrtc_core::jpeg::with_huffman_tables;
pub use oxrtc_core::raw_video::MAX_READERS;
use oxrtc_core::raw_video::{PixelFormat, RawOptions};
use oxrtc_core::{Codec, CodecParams, ConsumerTag, Event, MediaWant, Stream, SubEnd, SubscribeError, Want};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Duration;

use crate::FfmpegConfig;
use crate::limiter::Limiter;
use crate::process::{Launch, Tail, command, drain, spawn_as};
use crate::raw_options::{filters, pix_fmt};
use crate::split::quote_split;
use crate::stills::{MAX_WIDTH, annex_b};
use crate::templates::Templates;
use crate::y4m_out::{Frames, Header, Y4mError, parse_header};

/// How much is read from FFmpeg's output at a time.
const CHUNK: usize = 256 * 1024;
/// Chunks waiting for the reader: 1 MiB at most beyond FFmpeg's pipe.
const QUEUED_CHUNKS: usize = 4;
/// Longest from the request to the first bytes of the file: the stream's
/// tracks, a keyframe, FFmpeg's start and its first picture.
pub const FIRST_BYTES: Duration = Duration::from_secs(30);

/// Why a raw stream could not be made.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RawError {
    /// The stream has no source offering a picture.
    #[error("cannot read the stream: {0}")]
    Subscribe(#[from] SubscribeError),
    /// The stream closed before a picture came.
    #[error("stream closed")]
    Closed,
    /// No picture within [`FIRST_BYTES`].
    #[error("no picture within {0:?}")]
    Timeout(Duration),
    /// A video codec FFmpeg is not fed here.
    #[error("cannot make raw video from {0}")]
    Unsupported(&'static str),
    /// A width or a height of 0 or above [`MAX_WIDTH`].
    #[error("width and height must be 1 to {MAX_WIDTH}")]
    Width,
    /// The configuration's templates cannot be used.
    #[error("ffmpeg configuration: {0}")]
    Config(String),
    /// FFmpeg could not be started.
    #[error("ffmpeg: {0}")]
    Spawn(String),
    /// FFmpeg ended with no output; its last error line, redacted.
    #[error("ffmpeg failed: {0}")]
    Ffmpeg(String),
    /// What FFmpeg wrote first is not a YUV4MPEG2 file (a `raw` template of the
    /// configuration that writes something else).
    #[error("ffmpeg did not write a YUV4MPEG2 file: {0}")]
    NotY4m(Y4mError),
    /// The picture FFmpeg wrote is over `api.y4m_max_pixels`.
    #[error("the picture is {width}x{height}, over api.y4m_max_pixels ({max})")]
    TooLarge {
        /// Pixels wide.
        width: u32,
        /// Pixels high.
        height: u32,
        /// The key's value.
        max: u64,
    },
    /// The raw readers' bound reached: [`MAX_READERS`] or
    /// `ffmpeg.max_processes`, whichever is lower.
    #[error("ffmpeg: {0} raw readers already running")]
    Busy(usize),
}

/// Makes raw video of streams.
pub struct RawVideo {
    launch: Launch,
    templates: Templates,
    limiter: Limiter,
    /// The most readers at once.
    readers: usize,
}

impl std::fmt::Debug for RawVideo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawVideo").field("launch", &self.launch).finish_non_exhaustive()
    }
}

/// A raw stream being made: its chunks, and the end of its process with it.
pub struct RawStream {
    first: Option<Bytes>,
    chunks: mpsc::Receiver<Bytes>,
    header: Header,
    frames: Frames,
    // Dropped with the stream: the task ends, FFmpeg is killed.
    task: JoinHandle<()>,
}

impl RawStream {
    /// The next chunk of the file; `None` when it ends (FFmpeg exited, the
    /// stream closed, or what FFmpeg writes stopped being frames of the header's
    /// size: the file is cut there, not passed on).
    pub async fn next(&mut self) -> Option<Bytes> {
        let (chunk, from) = match self.first.take() {
            Some(first) => (first, self.header.length),
            None => (self.chunks.recv().await?, 0),
        };
        match self.frames.feed(chunk.get(from..)?) {
            Ok(_) => Some(chunk),
            Err(error) => {
                tracing::warn!(%error, frames = self.frames.done(), "raw video: the file is cut");
                None
            }
        }
    }

    /// The file's header.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }
}

impl Drop for RawStream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RawVideo {
    /// Raw video made with `config.bin` and its `global` and `raw` templates;
    /// at most [`MAX_READERS`] at once (fewer if `max_processes` is lower).
    pub fn new(config: FfmpegConfig) -> Self {
        let readers = MAX_READERS.min(config.max_processes);
        Self {
            templates: Templates::new(&config.templates),
            limiter: Limiter::new(readers),
            readers,
            launch: Launch::new(&config),
        }
    }

    /// The stream's picture as YUV4MPEG2, shaped as `shape` asks, read through
    /// `tag`'s subscription, with the file's first chunk already there.
    pub async fn y4m(&self, stream: Arc<Stream>, asked: RawOptions, tag: ConsumerTag) -> Result<RawStream, RawError> {
        let shape = asked.shape;
        if [shape.width, shape.height].into_iter().flatten().any(|side| side == 0 || side > MAX_WIDTH) {
            return Err(RawError::Width);
        }
        let permit = self.limiter.try_acquire().map_err(|_| RawError::Busy(self.readers))?;
        let want = Want {
            video: MediaWant::OneOf(vec![Codec::H264, Codec::H265, Codec::Jpeg]),
            audio: MediaWant::Skip,
            ..Want::default()
        };
        let mut subscription = stream.subscribe(&want, tag).await?;
        let split = |name: &str, fallback: &str| {
            quote_split(self.templates.get(name).unwrap_or(fallback)).map_err(|e| RawError::Config(e.to_string()))
        };
        let (mut format, mut params) = (None, CodecParams::None);
        let first = tokio::time::timeout(FIRST_BYTES, async {
            loop {
                match subscription.recv().await {
                    Ok(Event::Tracks(tracks)) => {
                        let video = tracks.iter().find(|t| t.kind == oxrtc_core::MediaKind::Video);
                        format = Some(match video.map(|t| t.codec) {
                            Some(Codec::H264) => "h264",
                            Some(Codec::H265) => "hevc",
                            Some(Codec::Jpeg) => "mjpeg",
                            Some(other) => return Err(RawError::Unsupported(other.as_str())),
                            None => return Err(RawError::Unsupported("a stream with no picture")),
                        });
                        params = video.map(|t| t.params.clone()).unwrap_or_default();
                        break;
                    }
                    Ok(_) => {}
                    Err(SubEnd::Closed | SubEnd::NoTracks) => return Err(RawError::Closed),
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| RawError::Timeout(FIRST_BYTES))?;
        first?;
        let Some(format) = format else { return Err(RawError::Closed) };
        let mut args = split("global", "-hide_banner")?;
        // The camera's pictures are dated by when they arrive, so that the rate
        // filter makes the file's rate from real time (the bitstream has none).
        args.extend(
            ["-fflags", "nobuffer", "-flags", "low_delay", "-use_wallclock_as_timestamps", "1"].map(String::from),
        );
        args.extend(["-f", format, "-i", "pipe:0", "-vf"].map(String::from));
        args.push(filters(&asked).join(","));
        // 4:2:0 unless the request names a format; a `raw` template that names
        // one of its own is read after the default, the request's after it.
        if asked.format.is_none() {
            args.extend(["-pix_fmt".to_owned(), pix_fmt(PixelFormat::Yuv420p).to_owned()]);
        }
        args.extend(split("raw", "-c:v rawvideo")?);
        if let Some(wanted) = asked.format {
            args.extend(["-pix_fmt".to_owned(), pix_fmt(wanted).to_owned()]);
        }
        args.extend(["-f", "yuv4mpegpipe", "pipe:1"].map(String::from));
        let mut process =
            spawn_as("raw", command(&self.launch, &args, Stdio::piped(), Stdio::piped()), &self.launch.bin)
                .await
                .map_err(RawError::Spawn)?;
        let child = &mut process.child;
        let (Some(mut stdin), Some(mut stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(RawError::Spawn("no pipes".into()));
        };
        let tail = Tail::default();
        let (tx, mut rx) = mpsc::channel::<Bytes>(QUEUED_CHUNKS);
        let jpeg = format == "mjpeg";
        let codec = if format == "h264" { Codec::H264 } else { Codec::H265 };
        let log_tail = tail.clone();
        let task = tokio::spawn(async move {
            let _permit = permit;
            let drained = drain(stderr, log_tail, "y4m");
            // The pictures in, from the first keyframe on; FFmpeg's input is
            // closed when this ends (the stream closed, its tracks changed).
            let feed = async move {
                let mut started = false;
                loop {
                    match subscription.recv().await {
                        Ok(Event::Frame { frame, .. }) => {
                            started = started || frame.keyframe;
                            if !started {
                                continue;
                            }
                            let bytes =
                                if jpeg { with_huffman_tables(&frame.data) } else { annex_b(&frame, &params, codec) };
                            if stdin.write_all(&bytes).await.is_err() {
                                return;
                            }
                        }
                        Ok(Event::Tracks(tracks)) => {
                            let now = tracks.iter().find(|t| t.kind == oxrtc_core::MediaKind::Video).map(|t| t.codec);
                            if now.is_some_and(|c| c.as_str() != format_codec(format)) {
                                return;
                            }
                        }
                        Ok(Event::Discontinuity) => {}
                        Err(_) => return,
                    }
                }
            };
            // The file out: until FFmpeg ends or the reader goes.
            let pump = async move {
                loop {
                    let mut chunk = BytesMut::with_capacity(CHUNK);
                    match stdout.read_buf(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {
                            if tx.send(chunk.freeze()).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            };
            tokio::pin!(drained, feed, pump);
            let (mut fed, mut said) = (false, false);
            loop {
                tokio::select! {
                    () = &mut pump => break,
                    () = &mut feed, if !fed => fed = true,
                    () = &mut drained, if !said => said = true,
                }
            }
            process.kill();
        });
        // Nothing is answered before FFmpeg's header: a stream it cannot read is an
        // error, and so is a file that is not the one promised or is over the
        // pixels `api.y4m_max_pixels` allows (whatever the `raw` template writes).
        let header = tokio::time::timeout(FIRST_BYTES, async {
            let mut head = BytesMut::new();
            loop {
                let Some(chunk) = rx.recv().await else {
                    let why = tail.joined().unwrap_or_else(|| "no error output".into());
                    return Err(RawError::Ffmpeg(why));
                };
                head.extend_from_slice(&chunk);
                match parse_header(&head) {
                    Ok(header) => return Ok((header, head.freeze())),
                    Err(Y4mError::Incomplete) => {}
                    Err(error) => return Err(RawError::NotY4m(error)),
                }
            }
        })
        .await;
        let (header, first) = match header {
            Ok(Ok((header, first))) if header.pixels() <= asked.max_pixels => (header, first),
            Ok(Ok((header, _))) => {
                task.abort();
                return Err(RawError::TooLarge { width: header.width, height: header.height, max: asked.max_pixels });
            }
            Ok(Err(error)) => {
                task.abort();
                return Err(error);
            }
            Err(_) => {
                task.abort();
                return Err(RawError::Timeout(FIRST_BYTES));
            }
        };
        let frames = Frames::after(&header);
        Ok(RawStream { first: Some(first), chunks: rx, header, frames, task })
    }
}

/// The codec name of an FFmpeg input format.
fn format_codec(format: &str) -> &'static str {
    match format {
        "h264" => "h264",
        "hevc" => "h265",
        _ => "jpeg",
    }
}
