//! A camera's picture encoded in H.264 for a reader that cannot decode it
//! (the owner's answer (3) of 2026-11-30 for H.265, D57; every picture codec
//! since CDC5): a browser that offers no H.265 (Edge, Firefox; Home
//! Assistant's own player in them), an MSE page that lists none, one whose
//! decoder does not take the camera's profile ([`crate::video_receiver`]), and
//! any reader of a Motion JPEG, MPEG-4 or MPEG-2 camera.
//!
//! The transcode is a derived stream of the camera's stream
//! ([`crate::derived`], key [`DERIVED_KEY`]): one per stream, shared by
//! every such reader, started by the first and stopped after a transcode's
//! idle grace once the last has gone, an ordinary source in every other
//! respect (its FFmpeg counted in `ffmpeg.max_processes`, restarted on its
//! backoff). Its sources are the stream's own sound (`stream:<name>?audio`,
//! an alias: the reader's sound is chosen among the stream's sources exactly
//! as it would be without the transcode) and then the transcode itself,
//! whose source the application makes ([`TranscodeSource`]: the core
//! knows no FFmpeg). A hub with none set (`ffmpeg.video_fallback: false`)
//! never makes one, and such a reader gets what it got before: the sound
//! alone, or the camera's picture when it names its codec.

use std::sync::Arc;

use crate::media::{Codec, MediaKind, TrackInfo};
use crate::stream::{ConsumerTag, Stream};
use crate::subscription::Subscription;
use crate::video_fallback::with_tracks;
use crate::want::{MediaWant, Want};

/// The key a stream's H.264 transcode is kept under (`<stream>#h264`).
pub const DERIVED_KEY: &str = "h264";

/// Makes the source that encodes the picture of the stream it is given the
/// name of in H.264 (`ffmpeg:<name>#video=h264`), given the camera's picture
/// track when it is known: its codec, and its parameters, which say the
/// picture's size and so size the encoder (a 3840x2160 camera needs more of
/// x264's threads than a 1080p one to keep up). `None` when this codec cannot
/// be transcoded here (the relay FFmpeg reads does not serve it).
pub type TranscodeSource = fn(&str, Option<&TrackInfo>) -> Option<String>;

/// The sources of `stream`'s transcode: its own sound, then the picture of
/// `camera` (the stream's picture track, when known). `None` when `transcode`
/// makes none for it.
#[must_use]
pub fn sources(stream: &str, transcode: TranscodeSource, camera: Option<&TrackInfo>) -> Option<[String; 2]> {
    Some([format!("stream:{stream}?audio"), transcode(stream, camera)?])
}

/// Subscribes `want` (the refused codec already left out) to `stream`'s H.264
/// transcode of `camera` and waits for its track list: the picture from the
/// transcode, the sound from the stream's own sources. `None` when the hub makes no
/// transcode, it cannot be made, or it gave no picture before the
/// subscription's deadline (FFmpeg absent, refused past
/// `ffmpeg.max_processes`): the caller then keeps what it had.
pub(crate) async fn subscribe(
    stream: &Arc<Stream>,
    want: &Want,
    tag: ConsumerTag,
    camera: Option<&TrackInfo>,
) -> Option<(Subscription, Arc<[TrackInfo]>)> {
    let hub = stream.hub()?;
    let transcode = hub.h264_transcode()?;
    let Some([sound, picture]) = sources(stream.name(), transcode, camera) else {
        tracing::debug!(stream = stream.name(), "no H.264 transcode: this camera's codec cannot be transcoded");
        return None;
    };
    let derived = match hub.derived_with(stream, DERIVED_KEY, &[sound.as_str(), picture.as_str()]) {
        Ok(derived) => derived,
        Err(error) => {
            tracing::debug!(stream = stream.name(), %error, "no H.264 transcode for this stream");
            return None;
        }
    };
    match with_tracks(&derived, want, tag).await {
        Ok((subscription, tracks)) if tracks.iter().any(|t| t.kind == MediaKind::Video) => Some((subscription, tracks)),
        Ok(_) => {
            tracing::warn!(stream = stream.name(), "the H.264 transcode gave no picture; the reader gets the rest");
            None
        }
        Err(error) => {
            tracing::warn!(stream = stream.name(), %error, "the H.264 transcode did not start; the reader gets the rest");
            None
        }
    }
}

/// The stream's picture among `codecs`, when it has one: a subscription to it
/// alone, held by the caller until the transcode has its tracks so that the
/// camera is not let go in between, and its track.
pub(crate) async fn picture(
    stream: &Arc<Stream>,
    codecs: Vec<Codec>,
    tag: ConsumerTag,
) -> Option<(Subscription, TrackInfo)> {
    let want = Want { video: MediaWant::OneOf(codecs), audio: MediaWant::Skip, ..Want::default() };
    let (subscription, tracks) = with_tracks(stream, &want, tag).await.ok()?;
    let track = tracks.iter().find(|t| t.kind == MediaKind::Video && want.video.accepts(t.codec))?.clone();
    Some((subscription, track))
}
