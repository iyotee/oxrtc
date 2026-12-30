//! What a reader says, given to a source's sink: the one mapping every driver
//! of FLV tags uses (RTMP pull; HTTP-FLV after it).

use oxrtc_core::{ProducerSink, PublishError};

use crate::events::Event;

/// Publishes the events in `events`, which is left empty. Returns how many
/// frames the sink took.
///
/// A frame over the sink's size limit or whose bytes are not what its codec
/// says is counted by the sink and passed over; the stream goes on.
///
/// # Errors
///
/// The sink refuses the track list, or a frame for another reason: the source
/// cannot go on.
pub fn publish(events: &mut Vec<Event>, sink: &ProducerSink) -> Result<usize, PublishError> {
    let mut frames = 0;
    for event in events.drain(..) {
        match event {
            Event::Tracks(tracks) | Event::TracksChanged(tracks) => sink.set_tracks(tracks)?,
            Event::Frame(frame) => match sink.publish(frame) {
                Ok(()) => frames += 1,
                Err(PublishError::TooLarge { .. } | PublishError::Malformed(_)) => {}
                Err(other) => return Err(other),
            },
            Event::Metadata(_) | Event::Refused(_) | Event::End => {}
        }
    }
    Ok(frames)
}
