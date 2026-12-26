//! A page's microphone, from the WebRTC server's words to the API's: the
//! state a session's microphone line is in ([`MicState`]) as the state
//! `/api/ws` tells the page ([`TalkState`], F12B2), and the line's outcome as
//! what an answer carries ([`MicAnswer`]).

use oxrtc_api::{MicAnswer, TalkState};
use oxrtc_webrtc::{MicOutcome, MicState};
use tokio::sync::watch;

/// The state of the page's microphone as the API tells it.
pub fn talk_state(state: &MicState) -> TalkState {
    match state {
        MicState::Waiting => TalkState::Idle,
        MicState::Opening => TalkState::Opening,
        MicState::Active { speaker } => TalkState::Active { speaker: speaker.clone() },
        MicState::Ended { reason } => TalkState::Ended { reason: reason.clone() },
        MicState::Unavailable { reason } => TalkState::Unavailable { reason: reason.clone() },
    }
}

/// What an answer made of the offer's microphone line, for the API: a refused
/// line with its reason, an accepted one followed by a task that carries each
/// change of the session's state across. The task ends with the session (its
/// sender dropped) or when nothing follows any more.
pub fn mic_answer(outcome: MicOutcome) -> MicAnswer {
    match outcome {
        MicOutcome::Refused(reason) => MicAnswer::Refused(reason),
        MicOutcome::Accepted { state: mut source, .. } => {
            let (tx, rx) = watch::channel(talk_state(&source.borrow_and_update()));
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        () = tx.closed() => return,
                        changed = source.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            tx.send_replace(talk_state(&source.borrow_and_update()));
                        }
                    }
                }
            });
            MicAnswer::Accepted(rx)
        }
    }
}

#[cfg(test)]
#[path = "backends_talk_tests.rs"]
mod tests;
