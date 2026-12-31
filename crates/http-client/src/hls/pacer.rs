//! Frames leave at media speed: the first when it arrives, each later one as
//! long after it as their times are apart. A segment is seconds of media that
//! arrive at once, and a viewer's buffer drops what comes all at once. A frame
//! that is already late is published at once.

use std::time::Duration;

use oxrtc_core::{Frame, ProducerSink, PublishError, SourceError};
use tokio::sync::mpsc::Receiver;
use tokio::time::Instant;
use tracing::debug;

use super::feed::Out;
use super::{Shared, stall_window};

/// Publishes what `frames` brings until it closes. No media for the stall
/// window ends the run.
pub(super) async fn publish(
    sink: &ProducerSink,
    shared: &Shared,
    timeout: Duration,
    mut frames: Receiver<Out>,
) -> Result<(), SourceError> {
    // When the first frame left, and its place on the media clock.
    let mut anchor: Option<(Instant, Duration)> = None;
    loop {
        let window = stall_window(timeout, shared.target());
        let Ok(next) = tokio::time::timeout(window, frames.recv()).await else {
            return Err(shared.take_error().unwrap_or(SourceError::Stalled));
        };
        match next {
            None => return Ok(()),
            Some(Out::Tracks(tracks)) => {
                sink.set_tracks(tracks).map_err(refused)?;
            }
            Some(Out::Frame(frame)) => {
                let (start, first) = *anchor.get_or_insert((Instant::now(), frame.media_time));
                if let Some(due) = start.checked_add(frame.media_time.saturating_sub(first)) {
                    tokio::time::sleep_until(due).await;
                }
                let out = Frame::new(frame.track, frame.pts, frame.keyframe, frame.data).decoded_at(frame.dts);
                match sink.publish(out) {
                    Ok(()) => {}
                    Err(error @ (PublishError::TooLarge { .. } | PublishError::Malformed(_))) => {
                        debug!(%error, "hls: a frame is refused");
                    }
                    Err(error) => return Err(refused(error)),
                }
            }
        }
    }
}

fn refused(error: PublishError) -> SourceError {
    SourceError::Refused(error.to_string())
}
