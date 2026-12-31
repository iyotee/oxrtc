//! What the API delegates to the protocol crates, through traits the binary
//! implements (the API depends on neither WebRTC nor FFmpeg).

use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use oxrtc_core::jpeg::Shape;
use oxrtc_core::raw_video::RawOptions;
use oxrtc_core::{BoxFuture, ConsumerTag, Start, Stream};
use thiserror::Error;

use crate::config::IceServer;

/// What a replacement of the ICE servers kept of what it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IceSummary {
    /// TURN servers in use.
    pub turn: usize,
    /// STUN servers in use.
    pub stun: usize,
}

/// The WebRTC egress behind `/api/webrtc`: answers a WHEP offer for a stream,
/// and takes new ICE servers while it runs.
pub trait WebRtcAnswerer: Send + Sync + 'static {
    /// Replaces `webrtc.ice_servers` for the sessions made from now on,
    /// without restarting anything or cutting a session (a TURN credential
    /// that rotates). A URL that cannot be used is left out and warned about.
    fn set_ice_servers(&self, servers: Vec<IceServer>) -> IceSummary;

    /// The complete SDP answer to `offer_sdp`, from a viewer at `remote` when
    /// known, whose request said `user_agent` (the session is listed by it,
    /// as go2rtc does), with the id of the session's resource. `talk_off` is
    /// the reason a page's microphone line is refused for this offer when the
    /// API's `api.allow_talk` is off (`None`: the line is decided as the
    /// stream and `webrtc.allow_microphone` say); the answer carries what was
    /// made of the line ([`Answered::mic`]).
    fn answer(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        remote: Option<SocketAddr>,
        user_agent: Option<String>,
        talk_off: Option<String>,
    ) -> BoxFuture<'static, Result<Answered, AnswerError>>;

    /// Adds the candidates of an `application/trickle-ice-sdpfrag` body to
    /// the session of resource `resource` (`PATCH`). `Some` is an ICE restart:
    /// the fragment carried new credentials, and the session answers with its
    /// own.
    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>>;

    /// Ends the session of resource `resource` (`DELETE`), returning once its
    /// consumer has left the stream.
    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>>;
}

/// An answered offer: the SDP, and the id of the session resource the client
/// finds in `Location`.
#[derive(Debug, Clone)]
pub struct Answered {
    /// The complete SDP answer.
    pub sdp: String,
    /// The opaque id of the session resource.
    pub resource: String,
    /// What was made of the offer's microphone line (oxrtc only, F12B2):
    /// `None` when the offer had none. `/api/ws` tells the page, and follows
    /// the line while the socket is open.
    pub mic: Option<crate::MicAnswer>,
}

/// What a `PATCH` that restarted a session's ICE is answered with (`200`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceRestart {
    /// The `application/trickle-ice-sdpfrag` body: the server's new
    /// credentials and its candidates.
    pub fragment: String,
    /// The server's new user name fragment, the answer's `ETag`.
    pub ufrag: String,
}

/// Why a request on a session resource was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ResourceError {
    /// No such session (`404`).
    #[error("session not found")]
    NotFound,
    /// The body cannot be used (`400`).
    #[error("{0}")]
    Bad(String),
    /// What is asked is not done by this server (`501`).
    #[error("{0}")]
    Unsupported(String),
}

/// Why no answer was produced.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AnswerError {
    /// The offer cannot be parsed or used (`400`).
    #[error("bad offer: {0}")]
    BadOffer(String),
    /// The offer shares no codec with the stream, or its video none the
    /// stream's picture can be sent in (`400`); the reason names both sides
    /// (`streams: codecs not matched: video:H264 => video:VP8`, D43).
    #[error("{0}")]
    NoMatchingCodec(String),
    /// No source of the stream could be opened (`500 streams: ...`).
    #[error("{0}")]
    Unavailable(String),
    /// Too many sessions (`503`).
    #[error("too many sessions")]
    Busy,
    /// Anything else (`500`).
    #[error("internal error: {0}")]
    Internal(String),
}

/// How a publisher's offer reached the server: what its session is listed
/// as (go2rtc's `protocol`: `http+udp` for a `POST`, `ws+udp` for the
/// socket's `?dst=`, measured on 1.9.15 fed by Edge).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishVia {
    /// `POST /api/webrtc?dst=`: WHIP.
    Http,
    /// `/api/ws?dst=`: go2rtc's WebSocket dialect (WHIPR2).
    WebSocket,
}

/// The WebRTC ingest behind WHIP and `/api/ws?dst=`: answers a publisher's
/// offer, so that what it sends becomes the stream's picture. The engine
/// (WHIPE2) implements it; until then the binary answers `501`.
pub trait PublisherAnswerer: Send + Sync + 'static {
    /// The complete SDP answer to a publisher's `offer_sdp` for `stream`,
    /// from `remote` when known, whose request said `user_agent`, with the
    /// id of the session's resource. The answer is made without waiting for
    /// every candidate (the socket sends them after it).
    fn accept(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        remote: Option<SocketAddr>,
        user_agent: Option<String>,
        via: PublishVia,
    ) -> BoxFuture<'static, Result<Answered, PublishError>>;

    /// Adds the candidates of an `application/trickle-ice-sdpfrag` body to
    /// the publisher session of resource `resource`.
    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>>;

    /// Ends the publisher session of resource `resource`, returning once its
    /// publication has left the stream.
    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>>;
}

/// Why a publisher's offer was not answered.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PublishError {
    /// The offer cannot be parsed or used (`400`).
    #[error("bad offer: {0}")]
    BadOffer(String),
    /// None of the offer's tracks can be taken, or more than the limit (`406`).
    #[error("{0}")]
    NoUsableTrack(String),
    /// The stream has a publisher and `publish.override` is off (`409`).
    #[error("stream already has a publisher")]
    AlreadyPublishing,
    /// Too many publishers (`503`).
    #[error("too many publishers")]
    Busy,
    /// The server does not take publishers yet (`501`).
    #[error("{0}")]
    Unsupported(String),
    /// Anything else (`500`).
    #[error("internal error: {0}")]
    Internal(String),
}

/// Produces a still picture of a stream.
pub trait Snapshotter: Send + Sync + 'static {
    /// A JPEG of one of the stream's keyframes, shaped as `shape` asks
    /// (scaled, then turned; a side given alone keeps the picture's shape):
    /// with [`Start::Cached`] its latest keyframe, at once when the source
    /// runs; with [`Start::NextKeyframe`] the first one published after
    /// the call (`frame.jpeg?start=next`), up to one group of pictures later.
    fn jpeg(&self, stream: Arc<Stream>, shape: Shape, start: Start)
    -> BoxFuture<'static, Result<Bytes, SnapshotError>>;
}

/// Produces a stream's picture as raw video (`GET /api/stream.y4m`).
pub trait RawVideo: Send + Sync + 'static {
    /// The stream's picture as YUV4MPEG2, made as `options` ask, read
    /// through `tag`'s subscription; resolves once the file's first bytes
    /// are there, and ends with the chunks (dropping them ends the process).
    fn y4m(
        &self,
        stream: Arc<Stream>,
        options: RawOptions,
        tag: ConsumerTag,
    ) -> BoxFuture<'static, Result<Box<dyn RawChunks>, RawVideoError>>;
}

/// The chunks of a raw file as they are made.
pub trait RawChunks: Send {
    /// The next chunk; `None` once the file has ended.
    fn next(&mut self) -> BoxFuture<'_, Option<Bytes>>;
}

/// Why no raw video was produced.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RawVideoError {
    /// The stream has no picture to give (`500`).
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// As many raw readers as the server allows are running (`503`).
    #[error("too many raw readers")]
    Busy,
    /// Anything else (`500`).
    #[error("internal error: {0}")]
    Internal(String),
}

/// Why no picture was produced.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SnapshotError {
    /// The stream has no picture to give (`500`).
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// Anything else (`500`).
    #[error("internal error: {0}")]
    Internal(String),
}

/// The hooks engine, as the API asks it (F23 HKB1): its statistics, its ring
/// of deliveries, its catalogue of events, a synthetic delivery and a flush.
/// The binary implements it over the engine of `oxrtc-hooks`; the API depends
/// on neither it nor HTTP clients. Nothing it returns holds a secret (an
/// endpoint's URL is redacted to its host), and the API checks that again.
pub trait HooksBackend: Send + Sync + 'static {
    /// Every endpoint and the totals.
    fn status(&self) -> crate::hooks_model::HooksStatus;
    /// The ring's deliveries, newest first, of one endpoint or of all, at most
    /// `limit` of them (the API bounds it).
    fn deliveries(
        &self,
        endpoint: Option<&str>,
        limit: usize,
    ) -> Result<Vec<crate::hooks_model::DeliveryView>, crate::hooks_model::HooksError>;
    /// Every kind of event the engine knows.
    fn catalog(&self) -> Vec<crate::hooks_model::CatalogEntry>;
    /// Makes one synthetic event (`data.test: true`), sends it to the one
    /// endpoint and answers how it ended.
    fn test(
        &self,
        request: crate::hooks_model::TestRequest,
    ) -> BoxFuture<'static, Result<crate::hooks_model::TestOutcome, crate::hooks_model::HooksError>>;
    /// Drops the events waiting for one endpoint or for all, counting them.
    fn flush(&self, endpoint: Option<&str>)
    -> Result<crate::hooks_model::FlushOutcome, crate::hooks_model::HooksError>;
}

/// One row of a listing the web interface turns into a source: go2rtc's
/// `{"name", "info", "url"}` (F16 FFAPI1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Listing {
    /// What the row is called (a device, `OK` or `ERROR`, a file).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// What is known of it (a size and a date, a device's modes, an encoder's
    /// error); go2rtc leaves it out of the hardware rows.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub info: String,
    /// The source text that reads it (`ffmpeg:...`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
}

/// What `GET /api/ffmpeg` says of the FFmpeg this server runs: the facts the
/// start-up line logs, so a page shows why `#video=h264` is refused or
/// `drawtext` fails (F16 FFAPI2).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct FfmpegSummary {
    /// The release word of `-version`; `None` when FFmpeg did not answer.
    pub version: Option<String>,
    /// libavformat's `major.minor`.
    pub libavformat: Option<String>,
    /// The transcode and hardware encoders that are present.
    pub encoders: Vec<String>,
    /// The filters and input device the sources of `#drawtext` and `virtual`
    /// need.
    pub filters: FfmpegFilters,
    /// The input devices of `-devices`.
    pub indevs: Vec<String>,
    /// What the file allows `ffmpeg:` sources to touch.
    pub allow: FfmpegAllow,
    /// FFmpeg processes now and at most.
    pub processes: FfmpegProcesses,
    /// `off`, `auto` or the engine the hardware key names.
    pub hardware: String,
    /// The `ffmpeg:` source forms this build reads: what a page may offer.
    pub inputs: FfmpegInputs,
}

/// The `ffmpeg:` inputs, beyond a stream and a network address, that this
/// build plans.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct FfmpegInputs {
    /// `ffmpeg:/path/to/clip.mp4`, a file under `ffmpeg.allow_files`.
    pub files: bool,
    /// `ffmpeg:virtual?video=...`, a test pattern.
    #[serde(rename = "virtual")]
    pub test_pattern: bool,
    /// `#drawtext=` on a transcode, with the filter in FFmpeg.
    pub drawtext: bool,
}

/// Whether the filters and device a transcode needs exist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct FfmpegFilters {
    /// The `drawtext` filter.
    pub drawtext: bool,
    /// The `flite` filter (a voice).
    pub flite: bool,
    /// The `lavfi` input device (the virtual sources).
    pub lavfi: bool,
}

/// The access policy of `ffmpeg:` sources, as the file states it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct FfmpegAllow {
    /// Roots under which files may be read (`ffmpeg.allow_files`).
    pub files: usize,
    /// Cameras and microphones (`ffmpeg.allow_devices`).
    pub devices: bool,
    /// The screen (`ffmpeg.allow_screen`).
    pub screen: bool,
    /// Inputs that listen on a port (`ffmpeg.allow_listen`).
    pub listen: bool,
}

/// FFmpeg processes running and the cap (`ffmpeg.max_processes`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct FfmpegProcesses {
    /// Running now, stills and probes included.
    pub running: usize,
    /// The cap.
    pub max: usize,
}

/// Why a listing was not made.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProbeError {
    /// The file does not allow it (`403`): the key to set.
    #[error("disabled by configuration: set {0} in the file")]
    Disabled(&'static str),
    /// Anything else (`500`).
    #[error("internal error: {0}")]
    Internal(String),
}

/// What the FFmpeg routes ask of the binary (F16 FFAPI1, FFAPI2): the cameras
/// and microphones of the machine, the encoders it probed, the media files
/// under the allowed roots and what its FFmpeg can do. The API bounds the
/// callers (one probe at a time, a deadline) and cleans what comes back; the
/// binary decides whether the file allows each listing.
pub trait FfmpegProbes: Send + Sync + 'static {
    /// The cameras and microphones; an empty list is `404`.
    fn devices(&self) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>>;
    /// The encoder rows, probed or from the last probe; `refresh` asks again.
    fn hardware(&self, refresh: bool) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>>;
    /// The media files under the allowed roots, bounded.
    fn files(&self) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>>;
    /// What this FFmpeg can do and what the file allows it.
    fn summary(&self) -> BoxFuture<'static, FfmpegSummary>;
}
