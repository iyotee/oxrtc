//! What a page's microphone is doing, as `/api/ws` tells the page (F12B2, D69).
//!
//! The WebRTC server answers an offer's microphone line and then follows it:
//! nothing heard yet, the speaker's line being opened, the page's sound
//! reaching the speaker, the line ended, or never possible. The socket that
//! carried the offer writes each change as one message,
//! `{"type":"talk","value":{"state":"active","speaker":"pcma/8000"}}`, which
//! oxrtc's own page reads and go2rtc's player and Home Assistant's card
//! ignore, as they do every type they do not know (checked in go2rtc 1.9.15's
//! `www/video-rtc.js`, whose `onmessage` looks the type up in its own table
//! and does nothing for a type it lacks).

use oxrtc_core::spec::redact;
use serde_json::{Value, json};
use tokio::sync::watch;

/// The longest reason or speaker name a message carries, in characters.
pub const MAX_TEXT_CHARS: usize = 200;

/// Where a session's microphone stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TalkState {
    /// The line is answered; nothing has arrived, so no speaker is held.
    Idle,
    /// A packet arrived and the speaker's line is being opened.
    Opening,
    /// The page's sound reaches the speaker, in this format (`pcma/8000`).
    Active {
        /// The speaker's format.
        speaker: String,
    },
    /// The line ended: taken over by another page, stopped, or the speaker
    /// went.
    Ended {
        /// Why, in words a page can show.
        reason: String,
    },
    /// The page cannot talk to this stream, and why.
    Unavailable {
        /// Why, in words a page can show.
        reason: String,
    },
}

/// What an answer made of the offer's microphone line.
#[derive(Debug, Clone)]
pub enum MicAnswer {
    /// The line is received; the receiver follows it.
    Accepted(watch::Receiver<TalkState>),
    /// The line is refused, and why.
    Refused(String),
}

impl MicAnswer {
    /// The state the page is told first: the line's own, or `unavailable`.
    pub fn first(&mut self) -> TalkState {
        match self {
            Self::Accepted(state) => state.borrow_and_update().clone(),
            Self::Refused(reason) => TalkState::Unavailable { reason: reason.clone() },
        }
    }
}

/// A text of the page's message: redacted (a camera's refusal may quote its
/// URL), cut to [`MAX_TEXT_CHARS`], with no control character.
fn clean(text: &str) -> String {
    redact(text).chars().filter(|c| !c.is_control()).take(MAX_TEXT_CHARS).collect()
}

impl TalkState {
    /// The `value` of the `talk` message: always an object with a `state`
    /// (`idle`, `opening`, `active`, `ended`, `unavailable`), a `speaker` for
    /// `active` and a `reason` for `ended` and `unavailable`. The text is the
    /// server's own, redacted and bounded; nothing the page sent is echoed.
    pub fn value(&self) -> Value {
        match self {
            Self::Idle => json!({ "state": "idle" }),
            Self::Opening => json!({ "state": "opening" }),
            Self::Active { speaker } => json!({ "state": "active", "speaker": clean(speaker) }),
            Self::Ended { reason } => json!({ "state": "ended", "reason": clean(reason) }),
            Self::Unavailable { reason } => json!({ "state": "unavailable", "reason": clean(reason) }),
        }
    }
}

#[cfg(test)]
#[path = "talk_state_tests.rs"]
mod tests;
