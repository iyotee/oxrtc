//! Whether the hub can turn one sound into another: what a browser's
//! microphone line needs to know when it is answered, before any sound flows.

use crate::stream::Stream;
use crate::talk::TalkFormat;

impl Stream {
    /// Whether the hub's talk adapter ([`crate::Hub::set_talk_adapter`]) turns
    /// frames of `input` into frames of `speaker`. `false` with no adapter:
    /// then only a sound already in the speaker's format is taken
    /// ([`TalkFormat::same_sound`]).
    pub fn talk_can_convert(&self, input: &TalkFormat, speaker: &TalkFormat) -> bool {
        self.hub().and_then(|hub| hub.talk_adapter().map(|adapter| adapter.accepts(input, speaker))).unwrap_or(false)
    }
}
