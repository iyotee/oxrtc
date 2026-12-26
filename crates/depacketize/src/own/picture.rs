//! Pictures out of packets, for the two video families whose payload is a
//! slice of the elementary stream (MP4V-ES, RFC 3016, and MPV, RFC 2250): the
//! packets of one RTP timestamp, up to the marker, are one picture.
//!
//! The loss rule is the same for both and stricter than "drop the picture":
//! a picture that lost a packet is dropped, and so is everything after it up
//! to the next intra picture, because the pictures that follow refer to the
//! one that is gone ([`Gate`]).

use super::RtpIn;

/// A whole picture, as the packets of one timestamp made it.
pub(super) struct Unit {
    /// The timestamp since the first packet, in clock units.
    pub pts: i64,
    /// The elementary stream bytes of the picture.
    pub bytes: Vec<u8>,
    /// Whether a packet or a picture was lost since the previous unit came out.
    pub after_loss: bool,
}

/// Collects the packets of a picture.
#[derive(Default)]
pub(super) struct Assembler {
    held: Vec<u8>,
    pts: i64,
    damaged: bool,
    /// A loss happened since the last unit that came out.
    lossy: bool,
    seen: bool,
}

impl Assembler {
    /// Bytes held for the picture in progress.
    pub fn pending(&self) -> usize {
        self.held.len()
    }

    /// Forgets the picture in progress; what comes next is a fresh start.
    pub fn reset(&mut self) {
        self.held.clear();
        self.damaged = false;
        self.lossy = true;
    }

    /// Feeds one packet. `data` is the payload without the family's header and
    /// `starts_unit` whether it begins where a picture can begin (a start
    /// code): a packet that follows a gap and does not is the middle of a
    /// picture whose start is gone.
    pub fn push(&mut self, packet: &RtpIn<'_>, data: &[u8], starts_unit: bool, out: &mut Vec<Unit>) {
        if !self.held.is_empty() && packet.elapsed != self.pts {
            // The marker of the picture in progress never came: with nothing lost
            // it is the camera that sets none, and the picture is whole.
            if packet.loss > 0 {
                self.damaged = true;
            }
            self.finish(out);
        }
        if self.held.is_empty() {
            self.pts = packet.elapsed;
            self.damaged = !starts_unit && (packet.loss > 0 || !self.seen);
        } else if packet.loss > 0 {
            self.damaged = true;
        }
        if packet.loss > 0 {
            self.lossy = true;
        }
        self.seen = true;
        self.held.extend_from_slice(data);
        if packet.marker {
            self.finish(out);
        }
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        let bytes = std::mem::take(&mut self.held);
        if self.damaged || bytes.is_empty() {
            self.lossy = true;
            self.damaged = false;
            return;
        }
        out.push(Unit { pts: self.pts, bytes, after_loss: std::mem::take(&mut self.lossy) });
    }
}

/// Lets pictures through from the first intra picture on, and again from the
/// next one after a loss.
pub(super) struct Gate {
    need_key: bool,
}

impl Default for Gate {
    fn default() -> Self {
        Self { need_key: true }
    }
}

impl Gate {
    /// Whether the picture goes out: `key` is whether decoding can start at it.
    pub fn admit(&mut self, after_loss: bool, key: bool) -> bool {
        if after_loss {
            self.need_key = true;
        }
        if key {
            self.need_key = false;
        }
        !self.need_key
    }

    /// A reset: wait for an intra picture.
    pub fn reset(&mut self) {
        self.need_key = true;
    }
}

/// Whether `data` begins with a start code prefix.
pub(super) fn starts_with_start_code(data: &[u8]) -> bool {
    data.starts_with(&[0, 0, 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(elapsed: i64, marker: bool, loss: u16) -> RtpIn<'static> {
        RtpIn { payload: &[], elapsed, sequence_number: 0, marker, loss }
    }

    fn feed(a: &mut Assembler, p: &RtpIn<'_>, data: &[u8], start: bool) -> Vec<Unit> {
        let mut out = Vec::new();
        a.push(p, data, start, &mut out);
        out
    }

    #[test]
    fn packets_of_one_timestamp_up_to_the_marker_are_one_picture() {
        let mut a = Assembler::default();
        assert!(feed(&mut a, &pkt(0, false, 0), &[0, 0, 1, 0xB6, 1], true).is_empty());
        assert_eq!(a.pending(), 5);
        let out = feed(&mut a, &pkt(0, true, 0), &[2, 3], false);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].bytes, [0, 0, 1, 0xB6, 1, 2, 3]);
        assert!(!out[0].after_loss);
        assert_eq!(a.pending(), 0);
    }

    #[test]
    fn a_picture_that_lost_a_packet_is_dropped_and_the_next_says_so() {
        let mut a = Assembler::default();
        feed(&mut a, &pkt(0, false, 0), &[0, 0, 1, 0xB6], true);
        assert!(feed(&mut a, &pkt(0, true, 1), &[9], false).is_empty());
        let out = feed(&mut a, &pkt(3600, true, 0), &[0, 0, 1, 0xB6], true);
        assert_eq!(out.len(), 1);
        assert!(out[0].after_loss);
    }

    #[test]
    fn a_picture_whose_start_is_lost_is_dropped() {
        let mut a = Assembler::default();
        assert!(feed(&mut a, &pkt(100, true, 2), &[5, 5], false).is_empty());
        // The first packet of a track that is not a start was joined in the middle.
        let mut b = Assembler::default();
        assert!(feed(&mut b, &pkt(0, true, 0), &[5, 5], false).is_empty());
    }

    #[test]
    fn a_camera_with_no_marker_ends_a_picture_at_the_next_timestamp() {
        let mut a = Assembler::default();
        feed(&mut a, &pkt(0, false, 0), &[0, 0, 1, 0xB6, 7], true);
        let out = feed(&mut a, &pkt(3600, false, 0), &[0, 0, 1, 0xB6, 8], true);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].pts, 0);
        assert_eq!(a.pending(), 5);
    }

    #[test]
    fn a_missing_marker_after_a_loss_drops_the_picture() {
        let mut a = Assembler::default();
        feed(&mut a, &pkt(0, false, 0), &[0, 0, 1, 0xB6, 7], true);
        assert!(feed(&mut a, &pkt(3600, false, 1), &[0, 0, 1, 0xB6, 8], true).is_empty());
    }

    #[test]
    fn the_gate_waits_for_an_intra_picture_at_the_start_and_after_a_loss() {
        let mut g = Gate::default();
        assert!(!g.admit(false, false));
        assert!(g.admit(false, true));
        assert!(g.admit(false, false));
        assert!(!g.admit(true, false));
        assert!(!g.admit(false, false));
        assert!(g.admit(false, true));
        g.reset();
        assert!(!g.admit(false, false));
    }
}
