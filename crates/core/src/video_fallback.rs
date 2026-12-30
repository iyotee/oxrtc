//! A reader given a picture it cannot decode is given the stream's H.264
//! instead: one subscription path for every egress that knows what its reader
//! takes (WebRTC since W7, MSE since M5 item D, and every writer whose list
//! of codecs leaves the camera's out; D41, D44, D57 and CDC5).
//!
//! The reader subscribes as it asks; once the subscription has its tracks,
//! the camera's picture is held against what the reader takes
//! ([`crate::video_receiver`]: H.265's profile, tier and level, the profile of
//! VP9 and AV1). A picture it does not take sends the reader to the stream's
//! next source without that codec (openIVR's transcode): the same wish
//! without it is subscribed to, the first subscription held until that one has
//! tracks so that the camera is not let go in between. A stream with no such
//! source gets its H.264 transcode made on demand
//! ([`crate::h264_transcode`]), and so does a reader whose wish names no codec
//! the camera sends at all (a browser without H.265, or one reading a Motion
//! JPEG, MPEG-4 or MPEG-2 camera: see [`TRANSCODED`]). With the transcode off,
//! a refused picture is sent anyway, as before, and a reader of none gets the
//! rest.

use std::sync::Arc;

use crate::error::{SubEnd, SubscribeError};
use crate::h264_transcode;
use crate::h265_receiver::camera_of;
use crate::media::{Codec, MediaKind, TrackInfo};
use crate::slot;
use crate::stream::{ConsumerTag, Stream};
use crate::subscription::{Event, Subscription};
use crate::video_receiver::VideoReceivers;
use crate::want::{MediaWant, Want};

/// The picture codecs a reader that does not name them is given in H.264
/// instead. H.264 itself is what the fallback makes, and a pass-through is
/// only ever relayed.
pub const TRANSCODED: &[Codec] =
    &[Codec::H265, Codec::Jpeg, Codec::Vp8, Codec::Vp9, Codec::Av1, Codec::Mpeg4Video, Codec::Mpeg12Video];

/// A subscription with its first track list.
#[derive(Debug)]
pub struct Taken {
    /// The subscription, its track list already read.
    pub subscription: Subscription,
    /// Its tracks.
    pub tracks: Arc<[TrackInfo]>,
    /// The codec of the camera's picture the reader did not take, when it was
    /// sent the stream's H.264 instead.
    pub passed_over: Option<Codec>,
    /// Whether the picture is the stream's H.264 transcode made for such a
    /// reader ([`crate::h264_transcode`]).
    pub transcoded: bool,
}

impl Taken {
    fn new(subscription: Subscription, tracks: Arc<[TrackInfo]>) -> Self {
        Self { subscription, tracks, passed_over: None, transcoded: false }
    }
}

/// Why no subscription with tracks came.
#[derive(Debug, thiserror::Error)]
pub enum Untaken {
    /// The stream refused the wish.
    #[error(transparent)]
    Subscribe(#[from] SubscribeError),
    /// The subscription ended before its tracks.
    #[error("{0}")]
    Ended(#[from] SubEnd),
}

/// Subscribes to `stream` with `want` and waits for the track list.
pub async fn with_tracks(
    stream: &Arc<Stream>,
    want: &Want,
    tag: ConsumerTag,
) -> Result<(Subscription, Arc<[TrackInfo]>), Untaken> {
    let mut subscription = stream.subscribe(want, tag).await?;
    loop {
        match subscription.recv().await? {
            Event::Tracks(tracks) => return Ok((subscription, tracks)),
            _ => continue,
        }
    }
}

/// `want` without `codec` among its video codecs.
pub fn without(want: &Want, codec: Codec) -> Want {
    let video = match &want.video {
        MediaWant::OneOf(codecs) => {
            let rest: Vec<Codec> = codecs.iter().copied().filter(|c| *c != codec).collect();
            if rest.is_empty() { MediaWant::Skip } else { MediaWant::OneOf(rest) }
        }
        // `Any` cannot say "but this one": such a reader is not checked.
        other => other.clone(),
    };
    Want { video, ..want.clone() }
}

/// Subscribes for a reader that decodes what `receivers` say (`None`: a
/// reader that says nothing of its decoders, `stream.mp4`, which is sent what
/// comes of the codecs it asks for).
pub async fn subscribe(
    stream: &Arc<Stream>,
    want: &Want,
    receivers: Option<&VideoReceivers>,
    tag: ConsumerTag,
) -> Result<Taken, Untaken> {
    let first = match with_tracks(stream, want, tag.clone()).await {
        Ok((subscription, tracks)) => Taken::new(subscription, tracks),
        // Nothing the reader takes, not even a sound (it asked none, or the
        // camera has none): the camera's picture in H.264 may still be.
        Err(Untaken::Subscribe(SubscribeError::NoMatchingSource)) => {
            return unlisted(stream, want, tag).await.ok_or(Untaken::Subscribe(SubscribeError::NoMatchingSource));
        }
        Err(other) => return Err(other),
    };
    if !first.tracks.iter().any(|t| t.kind == MediaKind::Video) {
        return Ok(match unlisted(stream, want, tag).await {
            Some(transcoded) => transcoded,
            None => first,
        });
    }
    if let Some(receivers) = receivers
        && !matches!(want.video, MediaWant::Any)
        && let Some(codec) = receivers.refused(&first.tracks)
    {
        return Ok(passed_over(stream, want, receivers, codec, tag, first).await);
    }
    Ok(first)
}

/// A camera's picture the reader does not take: the stream's next source
/// without its codec, else its H.264 transcode, else the camera's anyway.
async fn passed_over(
    stream: &Arc<Stream>,
    want: &Want,
    receivers: &VideoReceivers,
    codec: Codec,
    tag: ConsumerTag,
    first: Taken,
) -> Taken {
    let fallback = without(want, codec);
    if !fallback.video.is_wanted() {
        return first;
    }
    let track = first.tracks.iter().find(|t| t.kind == MediaKind::Video && t.codec == codec).cloned();
    let log = |what: &str| {
        let camera = track.as_ref().and_then(camera_of);
        tracing::info!(
            stream = stream.name(),
            reader = %tag.kind,
            codec = ?codec,
            camera = ?camera,
            takes = ?receivers,
            "the reader does not take this camera's picture; sent {what}"
        );
    };
    if let Ok((subscription, tracks)) = with_tracks(stream, &fallback, tag.clone()).await
        && tracks.iter().any(|t| t.kind == MediaKind::Video)
    {
        log("the stream's next source");
        return Taken { passed_over: Some(codec), ..Taken::new(subscription, tracks) };
    }
    match h264_transcode::subscribe(stream, &fallback, tag.clone(), track.as_ref()).await {
        Some((subscription, tracks)) => {
            log("its H.264 transcode");
            Taken { passed_over: Some(codec), transcoded: true, ..Taken::new(subscription, tracks) }
        }
        None => first,
    }
}

/// A reader that was given no picture because it names none the camera sends:
/// the camera's picture in H.264, when it is one of [`TRANSCODED`]. `None`
/// otherwise, or when no transcode is made.
async fn unlisted(stream: &Arc<Stream>, want: &Want, tag: ConsumerTag) -> Option<Taken> {
    // The transcode makes H.264: a reader that does not take it gets nothing
    // from one.
    if !want.video.is_wanted() || !want.video.accepts(Codec::H264) {
        return None;
    }
    let others: Vec<Codec> = TRANSCODED.iter().copied().filter(|c| !want.video.accepts(*c)).collect();
    stream.hub()?.h264_transcode()?;
    if others.is_empty() || unreachable(stream) {
        return None;
    }
    // Held until the transcode has its tracks: the camera stays up.
    let (_camera_held, track) = h264_transcode::picture(stream, others, tag.clone()).await?;
    let (subscription, tracks) = h264_transcode::subscribe(stream, want, tag.clone(), Some(&track)).await?;
    tracing::info!(
        stream = stream.name(),
        reader = %tag.kind,
        codec = ?track.codec,
        "the reader names no codec the camera sends; sent its H.264 transcode"
    );
    Some(Taken { passed_over: Some(track.codec), transcoded: true, ..Taken::new(subscription, tracks) })
}

/// Whether the last attempt at a source failed and none holds a track: the
/// camera cannot be reached, and asking it again for another codec would only
/// wait out the deadline twice. A camera that answered and was let go has no
/// failed attempt standing, and is asked again.
fn unreachable(stream: &Stream) -> bool {
    let snapshot = stream.snapshot();
    snapshot.sources.iter().all(|s| s.tracks.is_empty()) && snapshot.sources.iter().any(|s| slot::failed(&s.state))
}
