//! A reader of a camera's H.265 that does not decode it is given the
//! stream's H.264 instead (W7 for WebRTC, M5 item D for MSE; D41, D44): one
//! subscription path for every egress that knows what its reader decodes.
//!
//! The reader subscribes as it asks; once the subscription has its tracks,
//! the camera's SPS is held against what the reader takes
//! ([`crate::h265_receiver::refused`]). A picture it does not take sends the
//! reader to the stream's next source without H.265 (openIVR's transcode):
//! the same wish without H.265 is subscribed to, the first subscription held
//! until that one has tracks so that the camera is not let go in between.
//! A stream with no such source gets its H.264 transcode made on demand
//! ([`crate::h264_transcode`], D57), and so does a reader that lists no
//! H.265 at all of a stream whose only picture is H.265 (a WebRTC browser
//! without H.265, which got the sound alone). With the transcode off, the
//! camera's H.265 is sent anyway, as before, and the reader without H.265
//! gets the rest.

use std::sync::Arc;

use crate::error::{SubEnd, SubscribeError};
use crate::h264_transcode;
use crate::h265_receiver::{HevcCamera, HevcReceiver, refused};
use crate::media::{Codec, MediaKind, TrackInfo};
use crate::stream::{ConsumerTag, Stream};
use crate::subscription::{Event, Subscription};
use crate::want::{MediaWant, Want};

/// A subscription with its first track list.
#[derive(Debug)]
pub struct Taken {
    /// The subscription, its track list already read.
    pub subscription: Subscription,
    /// Its tracks.
    pub tracks: Arc<[TrackInfo]>,
    /// The camera's picture the reader did not take, when it was sent the
    /// stream's H.264 instead; the reader's wish then had its H.265 taken out.
    pub passed_over: Option<HevcCamera>,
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

/// `want` without H.265 among its video codecs.
pub fn without_h265(want: &Want) -> Want {
    let video = match &want.video {
        MediaWant::OneOf(codecs) => {
            let rest: Vec<Codec> = codecs.iter().copied().filter(|c| *c != Codec::H265).collect();
            if rest.is_empty() { MediaWant::Skip } else { MediaWant::OneOf(rest) }
        }
        // `Any` cannot say "but H.265": such a reader is not checked.
        other => other.clone(),
    };
    Want { video, audio: want.audio.clone() }
}

/// Subscribes for a reader that decodes what `receivers` say (`None`: a
/// reader that says nothing, `stream.mp4`, which is sent what comes).
pub async fn subscribe(
    stream: &Arc<Stream>,
    want: &Want,
    receivers: Option<&[HevcReceiver]>,
    tag: ConsumerTag,
) -> Result<Taken, Untaken> {
    let first = match with_tracks(stream, want, tag.clone()).await {
        Ok((subscription, tracks)) => Taken::new(subscription, tracks),
        // Nothing the reader takes, not even a sound (it asked none, or the
        // camera has none): the camera's H.265 in H.264 may still be. A
        // reader that says nothing of what it decodes (`stream.mp4`,
        // `stream.ts`) is in the same case when its own `video=h264` leaves
        // out the H.265 it was offered.
        Err(Untaken::Subscribe(SubscribeError::NoMatchingSource)) => {
            return unlisted(stream, want, tag).await.ok_or(Untaken::Subscribe(SubscribeError::NoMatchingSource));
        }
        Err(other) => return Err(other),
    };
    let Some(receivers) = receivers else {
        // Said nothing of what it decodes, but asked for a picture without
        // H.265 and was given the sound alone from an H.265 camera.
        if !first.tracks.iter().any(|t| t.kind == MediaKind::Video)
            && let Some(transcoded) = unlisted(stream, want, tag).await
        {
            return Ok(transcoded);
        }
        return Ok(first);
    };
    if matches!(want.video, MediaWant::Any) {
        return Ok(first);
    }
    if let Some(camera) = refused(receivers, &first.tracks) {
        return Ok(passed_over(stream, want, receivers, camera, tag, first).await);
    }
    if !first.tracks.iter().any(|t| t.kind == MediaKind::Video)
        && let Some(transcoded) = unlisted(stream, want, tag).await
    {
        return Ok(transcoded);
    }
    Ok(first)
}

/// A camera's H.265 the reader does not take: the stream's next source
/// without H.265, else its H.264 transcode, else the camera's H.265 anyway.
async fn passed_over(
    stream: &Arc<Stream>,
    want: &Want,
    receivers: &[HevcReceiver],
    camera: HevcCamera,
    tag: ConsumerTag,
    first: Taken,
) -> Taken {
    let fallback = without_h265(want);
    if !fallback.video.is_wanted() {
        return first;
    }
    let log = |what: &str| {
        tracing::info!(
            stream = stream.name(),
            reader = %tag.kind,
            profile = camera.profile,
            tier = u8::from(camera.tier),
            level = camera.level,
            takes = ?receivers,
            "the reader does not take this camera's H.265; sent {what}"
        );
    };
    if let Ok((subscription, tracks)) = with_tracks(stream, &fallback, tag.clone()).await
        && tracks.iter().any(|t| t.kind == MediaKind::Video)
    {
        log("the stream's H.264");
        return Taken { passed_over: Some(camera), ..Taken::new(subscription, tracks) };
    }
    let track = h264_transcode::h265_track(&first.tracks).cloned();
    match h264_transcode::subscribe(stream, &fallback, tag.clone(), track.as_ref()).await {
        Some((subscription, tracks)) => {
            log("its H.264 transcode");
            Taken { passed_over: Some(camera), transcoded: true, ..Taken::new(subscription, tracks) }
        }
        None => first,
    }
}

/// A reader that lists no H.265 and was given no picture: when the stream's
/// picture is H.265, its H.264 transcode. `None` otherwise, or when no
/// transcode is made.
async fn unlisted(stream: &Arc<Stream>, want: &Want, tag: ConsumerTag) -> Option<Taken> {
    if !want.video.is_wanted() || want.video.accepts(Codec::H265) {
        return None;
    }
    stream.hub()?.h264_transcode()?;
    // Held until the transcode has its tracks: the camera stays up.
    let (_camera_held, track, camera) = h264_transcode::h265_picture(stream, tag.clone()).await?;
    let (subscription, tracks) = h264_transcode::subscribe(stream, want, tag.clone(), Some(&track)).await?;
    tracing::info!(
        stream = stream.name(),
        reader = %tag.kind,
        "the reader lists no H.265 and the camera sends nothing else; sent its H.264 transcode"
    );
    Some(Taken { passed_over: camera, transcoded: true, ..Taken::new(subscription, tracks) })
}
