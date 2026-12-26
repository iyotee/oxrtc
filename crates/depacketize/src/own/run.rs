//! What the VP8, VP9 and AV1 depacketizers share (F30 WEB3): one picture at a
//! time, bounded in packets, and the rule that a gap costs the picture and
//! everything up to the next key frame.
//!
//! A picture is the packets of one RTP timestamp up to the marker bit. The
//! front of `TrackDepacketizer::push` already told how many packets were lost
//! before each one; this type turns that into the three things a codec needs
//! to know about a packet: whether it opens a picture, whether the picture it
//! belongs to is still whole, and whether a frame may be handed on yet.

use super::RtpIn;

/// Most packets of one picture. A 1080p key frame of a camera is a few hundred
/// at a 1200-byte payload; this is a bound, not a budget.
pub const MAX_PACKETS_PER_PICTURE: usize = 4096;

/// What the codec does with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// The packet belongs to a picture that is whole so far. `opens` is true for
    /// its first packet; `discard` is true when a picture in progress was lost
    /// to the packet's arrival (the codec clears what it holds first).
    Take {
        /// The packet is the first of its picture.
        opens: bool,
        /// What the codec held is the rest of a lost picture.
        discard: bool,
    },
    /// The packet belongs to a picture that is lost: ignore it. `discard`
    /// is as for [`Admit::Take`].
    Skip {
        /// What the codec held is the rest of a lost picture.
        discard: bool,
    },
}

/// The bookkeeping of one track.
#[derive(Debug)]
pub struct Run {
    /// The timestamp of the picture in progress.
    elapsed: Option<i64>,
    /// Packets taken into the picture in progress.
    packets: usize,
    /// The picture in progress is lost: its packets are ignored up to its end.
    skipping: bool,
    /// Nothing is handed on before a key frame: the stream has just begun, or
    /// a gap broke what the next pictures refer to.
    waiting: bool,
}

impl Default for Run {
    fn default() -> Self {
        Self::new()
    }
}

impl Run {
    /// A track that has seen nothing: it waits for its first key frame.
    pub const fn new() -> Self {
        Self { elapsed: None, packets: 0, skipping: false, waiting: true }
    }

    /// Starts over after an error: what is held is the codec's to clear. The
    /// rest of the picture the error came in is ignored, and nothing is handed
    /// on before the next key frame.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Says what to do with `packet`. An error is a picture too long in
    /// packets: the caller resets.
    pub fn admit(&mut self, packet: &RtpIn<'_>) -> Result<Admit, String> {
        let fresh = self.elapsed != Some(packet.elapsed);
        let mut discard = false;
        if fresh {
            // The marker of the picture before never came (it was lost, or the
            // peer never sets one): the picture is no use, and neither is what
            // follows until a key frame.
            if self.packets > 0 && !self.skipping {
                discard = true;
                self.waiting = true;
            }
            self.elapsed = Some(packet.elapsed);
            self.packets = 0;
            self.skipping = false;
        }
        if packet.loss > 0 {
            self.waiting = true;
            if !fresh && !self.skipping {
                // A gap inside the picture: what came before it is a fragment.
                discard = true;
                self.skipping = true;
            }
        }
        if self.skipping {
            return Ok(Admit::Skip { discard });
        }
        self.packets += 1;
        if self.packets > MAX_PACKETS_PER_PICTURE {
            return Err(format!("picture of more than {MAX_PACKETS_PER_PICTURE} packets"));
        }
        Ok(Admit::Take { opens: self.packets == 1, discard })
    }

    /// The codec cannot use the picture in progress (its first packet is not
    /// one a picture starts with): ignore the rest of it.
    pub fn lose_picture(&mut self) {
        self.skipping = true;
        self.waiting = true;
    }

    /// The picture ended (its marker bit): the next packet opens another.
    pub fn end_picture(&mut self) {
        self.elapsed = None;
        self.packets = 0;
        self.skipping = false;
    }

    /// Whether a finished picture is handed on: while the track waits for a key
    /// frame only a key frame is, and it ends the wait.
    pub fn deliver(&mut self, keyframe: bool) -> bool {
        if keyframe {
            self.waiting = false;
        }
        !self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(elapsed: i64, marker: bool, loss: u16) -> RtpIn<'static> {
        RtpIn { payload: &[], elapsed, sequence_number: 0, marker, loss }
    }

    #[test]
    fn a_picture_is_the_packets_of_one_timestamp() {
        let mut run = Run::new();
        assert_eq!(run.admit(&packet(0, false, 0)), Ok(Admit::Take { opens: true, discard: false }));
        assert_eq!(run.admit(&packet(0, true, 0)), Ok(Admit::Take { opens: false, discard: false }));
        run.end_picture();
        assert_eq!(run.admit(&packet(3000, true, 0)), Ok(Admit::Take { opens: true, discard: false }));
    }

    #[test]
    fn a_gap_inside_a_picture_loses_it_and_waits_for_a_key_frame() {
        let mut run = Run::new();
        assert!(run.deliver(true));
        run.admit(&packet(0, false, 0)).unwrap();
        assert_eq!(run.admit(&packet(0, false, 2)), Ok(Admit::Skip { discard: true }));
        // The rest of the picture is ignored, the marker included.
        assert_eq!(run.admit(&packet(0, true, 0)), Ok(Admit::Skip { discard: false }));
        run.end_picture();
        assert_eq!(run.admit(&packet(3000, true, 0)), Ok(Admit::Take { opens: true, discard: false }));
        assert!(!run.deliver(false), "a picture that is not a key frame waits");
        assert!(run.deliver(true));
        assert!(run.deliver(false));
    }

    #[test]
    fn a_gap_before_a_picture_waits_for_a_key_frame_but_keeps_the_picture() {
        let mut run = Run::new();
        assert!(run.deliver(true));
        assert_eq!(run.admit(&packet(0, true, 5)), Ok(Admit::Take { opens: true, discard: false }));
        assert!(!run.deliver(false));
    }

    #[test]
    fn a_picture_whose_marker_never_came_is_discarded() {
        let mut run = Run::new();
        assert!(run.deliver(true));
        run.admit(&packet(0, false, 0)).unwrap();
        assert_eq!(run.admit(&packet(3000, false, 0)), Ok(Admit::Take { opens: true, discard: true }));
        assert!(!run.deliver(false));
    }

    #[test]
    fn a_picture_is_bounded_in_packets() {
        let mut run = Run::new();
        for _ in 0..MAX_PACKETS_PER_PICTURE {
            assert!(run.admit(&packet(0, false, 0)).is_ok());
        }
        assert!(run.admit(&packet(0, false, 0)).is_err());
    }

    #[test]
    fn the_start_of_a_stream_waits_for_a_key_frame() {
        let mut run = Run::new();
        assert!(!run.deliver(false));
        assert!(run.deliver(true));
        run.reset();
        assert!(!run.deliver(false));
    }
}
