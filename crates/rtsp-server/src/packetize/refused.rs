//! Frames a payloader does not send because its codec's parser does not read
//! them (a source that hands on damaged frames: MPEG-TS, RTMP, WHIP).

/// The count of refused frames of one track of one reader.
#[derive(Debug, Default)]
pub(super) struct Refused(u64);

impl Refused {
    /// Counts one refused frame of `what` and says so at the first, second,
    /// fourth, eighth... so that a broken source cannot fill the log. Returns
    /// the packets written for it: none.
    pub(super) fn note(&mut self, what: &str) -> usize {
        self.0 = self.0.saturating_add(1);
        if self.0.is_power_of_two() {
            tracing::warn!(codec = what, refused = self.0, "rtsp: a frame that does not parse is not sent");
        }
        0
    }

    /// Frames refused so far.
    #[cfg(test)]
    pub(super) fn count(&self) -> u64 {
        self.0
    }
}
