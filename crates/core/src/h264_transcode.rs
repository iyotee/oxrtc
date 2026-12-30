//! An H.265 camera's picture encoded in H.264 for a reader that cannot
//! decode it (the owner's answer (3) of 2026-11-30, D57): a WebRTC browser
//! that offers no H.265 (Edge, Firefox; Home Assistant's own player in them),
//! an MSE page that lists none, or one whose H.265 does not take the camera's
//! profile, tier or level ([`crate::h265_receiver`]).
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
//! knows no FFmpeg). A hub with none set (`ffmpeg.h265_to_h264: false`)
//! never makes one, and such a reader gets what it got before: the sound
//! alone, or the camera's H.265 when its offer lists H.265.

use std::sync::Arc;

use crate::h265_fallback::with_tracks;
use crate::h265_receiver::{HevcCamera, camera_of};
use crate::media::{Codec, MediaKind, TrackInfo};
use crate::stream::{ConsumerTag, Stream};
use crate::subscription::Subscription;
use crate::want::{MediaWant, Want};

/// The key a stream's H.264 transcode is kept under (`<stream>#h264`).
pub const DERIVED_KEY: &str = "h264";

/// Makes the source that encodes the picture of the stream it is given the
/// name of in H.264 (`ffmpeg:<name>#video=h264`), given the camera's H.265
/// picture track when it is known: its SPS says the picture's size, which
/// sizes the encoder (a 3840x2160 camera needs more of x264's threads than a
/// 1080p one to keep up).
pub type TranscodeSource = fn(&str, Option<&TrackInfo>) -> String;

/// The sources of `stream`'s transcode: its own sound, then the picture of
/// `camera` (the stream's H.265 picture track, when known).
#[must_use]
pub fn sources(stream: &str, transcode: TranscodeSource, camera: Option<&TrackInfo>) -> [String; 2] {
    [format!("stream:{stream}?audio"), transcode(stream, camera)]
}

/// Subscribes `want` (H.265 already left out) to `stream`'s H.264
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
    let [sound, picture] = sources(stream.name(), transcode, camera);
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

/// The stream's H.265 picture, when it has one: a subscription to it alone,
/// held by the caller until the transcode has its tracks so that the camera
/// is not let go in between, its track, and the camera's profile, tier and
/// level when its SPS says them.
pub(crate) async fn h265_picture(
    stream: &Arc<Stream>,
    tag: ConsumerTag,
) -> Option<(Subscription, TrackInfo, Option<HevcCamera>)> {
    let want = Want { video: MediaWant::OneOf(vec![Codec::H265]), audio: MediaWant::Skip, ..Want::default() };
    let (subscription, tracks) = with_tracks(stream, &want, tag).await.ok()?;
    let track = h265_track(&tracks)?.clone();
    let camera = camera_of(&track);
    Some((subscription, track, camera))
}

/// The first H.265 picture track of `tracks`.
pub(crate) fn h265_track(tracks: &[TrackInfo]) -> Option<&TrackInfo> {
    tracks.iter().find(|t| t.kind == MediaKind::Video && t.codec == Codec::H265)
}
