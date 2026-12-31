//! One open line to a camera's speaker (F12A3): DESCRIBE, SETUP of the
//! sending stream only, PLAY, then the frames of the line sent as they come.
//!
//! The session is the speaker's own and ends with its line: the core's token
//! fires when the line is dropped, taken over or abandoned, and dropping the
//! session makes retina send its TEARDOWN in the background. Keepalives and
//! RTCP sender reports are retina's, and they need the session read: the
//! camera's side of the connection is drained by a future of its own, so a
//! camera that stops reading what is sent cannot starve it, and what a camera
//! floods back on the line is read and thrown away under retina's own bound.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use oxrtc_core::{CancellationToken, TalkError, TalkFormat, TalkLine, TalkOpen, TalkReceiver};
use retina::client::{Described, InitialTimestampPolicy, PlayOptions, Playing, Session, SetupOptions};
use retina::rtp::SendingPacket;
use tokio::time::timeout;
use tracing::debug;

use crate::talk::{Speaker, lines_of, talk_error};

/// Largest payload RTSP's interleaved framing carries after the RTP header.
const MAX_PAYLOAD: usize = 65_535 - 12;

/// Opens the line: the camera has answered PLAY when this returns.
pub(crate) async fn open(speaker: Arc<Speaker>, format: TalkFormat, open: TalkOpen) -> Result<TalkLine, TalkError> {
    if let Some(session) = speaker.kept() {
        match start(&speaker, session, &format).await {
            Ok((playing, index)) => return Ok(line_of(speaker, playing, index, &format, open)),
            // The camera closed it in the meantime: a session of the line's own.
            Err(TalkError::Unreachable(_)) => {}
            Err(error) => return Err(error),
        }
    }
    let session = speaker.describe().await?;
    let (playing, index) = start(&speaker, session, &format).await?;
    Ok(line_of(speaker, playing, index, &format, open))
}

/// SETUP of the sending stream in `format`, and PLAY.
async fn start(
    speaker: &Speaker,
    mut session: Session<Described>,
    format: &TalkFormat,
) -> Result<(Session<Playing>, usize), TalkError> {
    let Some((index, _)) = lines_of(session.streams()).into_iter().find(|(_, offered)| offered.same_sound(format))
    else {
        return Err(TalkError::NoSpeaker(format!("the camera no longer offers {format} on its speaker")));
    };
    speaker.step("SETUP", session.setup(index, SetupOptions::default())).await?;
    let play = PlayOptions::default().initial_timestamp(InitialTimestampPolicy::Permissive);
    let playing = speaker.step("PLAY", session.play(play)).await?;
    speaker.gate.accepted();
    Ok((playing, index))
}

/// The line of a session that plays, and the task that serves it.
fn line_of(
    speaker: Arc<Speaker>,
    playing: Session<Playing>,
    index: usize,
    format: &TalkFormat,
    open: TalkOpen,
) -> TalkLine {
    let (line, receiver) = open.line();
    debug!(source = %speaker.label, %format, "speaker line open");
    tokio::spawn(run(speaker, playing, receiver, index, open.cancel));
    line
}

/// Sends what the line carries until it ends, whoever ends it.
async fn run(
    speaker: Arc<Speaker>,
    playing: Session<Playing>,
    receiver: TalkReceiver,
    stream: usize,
    cancel: CancellationToken,
) {
    let (mut sink, mut camera) = playing.split();
    let stall = speaker.target.talk.timeout;
    let heard = async {
        loop {
            match camera.next().await {
                None => return TalkError::Unreachable("the camera ended the session".to_owned()),
                Some(Err(error)) => return talk_error("the session", &error),
                Some(Ok(_)) => {}
            }
        }
    };
    let spoken = async {
        while let Some(frame) = receiver.recv().await {
            if frame.payload.len() > MAX_PAYLOAD {
                debug!(source = %speaker.label, size = frame.payload.len(), "a frame too large for RTSP was dropped");
                continue;
            }
            // The RTP timestamp wraps; retina adds its own random offset.
            let timestamp = u32::try_from(frame.pts.rem_euclid(1 << 32)).unwrap_or_default();
            let packet = SendingPacket::new(stream, timestamp, frame.payload).mark(frame.marker);
            match timeout(stall, sink.send(packet)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return talk_error("the speaker line", &error),
                Err(_) => {
                    return TalkError::Unreachable(format!(
                        "the camera did not read its speaker line for {} s",
                        stall.as_secs()
                    ));
                }
            }
        }
        TalkError::Stopped
    };
    let reason = tokio::select! {
        biased;
        () = cancel.cancelled() => TalkError::Stopped,
        reason = heard => reason,
        reason = spoken => reason,
    };
    debug!(source = %speaker.label, %reason, "speaker line ended");
    receiver.end(reason);
}
