//! The framing of ICE-TCP (RFC 4571): each STUN, DTLS or RTP packet on the
//! stream has its length in front, 16 bits. One reader and one writer of it
//! for both sides: the passive listener ([`crate::tcp`]) and the connections
//! a pulled session opens ([`crate::client`]).

/// The most bytes read from a connection at once.
pub(crate) const CHUNK: usize = 4096;

/// Cuts a byte stream into its frames, however the reads cut it. It holds at
/// most one unfinished frame (under 64 KiB) plus what the last read brought,
/// as long as every whole frame is taken before the next [`Self::push`].
#[derive(Debug, Default)]
pub(crate) struct Deframer {
    buf: Vec<u8>,
    /// Bytes of `buf` already handed out.
    taken: usize,
}

impl Deframer {
    /// Adds what a read brought.
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.buf.drain(..self.taken);
        self.taken = 0;
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole frame, without its length; `None` until more is read.
    pub(crate) fn frame(&mut self) -> Option<&[u8]> {
        let rest = self.buf.get(self.taken..)?;
        let length = usize::from(u16::from_be_bytes([*rest.first()?, *rest.get(1)?]));
        let start = self.taken + 2;
        let end = start + length;
        if end > self.buf.len() {
            return None;
        }
        self.taken = end;
        self.buf.get(start..end)
    }

    /// Bytes held and not handed out yet.
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn held(&self) -> usize {
        self.buf.len() - self.taken
    }
}

/// `data` with its length in front; `None` when it is longer than a frame can
/// say.
pub(crate) fn framed(data: &[u8]) -> Option<Vec<u8>> {
    let length = u16::try_from(data.len()).ok()?;
    let mut out = Vec::with_capacity(2 + data.len());
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(data);
    Some(out)
}

/// The fuzz harness of the framer (`rfc4571_stream`): the first byte says how
/// the reads cut the rest. The frames must be those of the whole stream read
/// at once, and what is held must stay under one frame and one read.
#[cfg(any(test, feature = "fuzzing"))]
pub fn rfc4571_stream(data: &[u8]) {
    let Some((&first, stream)) = data.split_first() else { return };
    let step = usize::from(first).max(1);
    let mut whole = Deframer::default();
    whole.push(stream);
    let mut cut = Deframer::default();
    for chunk in stream.chunks(step) {
        cut.push(chunk);
        while let Some(frame) = cut.frame() {
            assert_eq!(whole.frame(), Some(frame), "the frames depend on the reads");
        }
        assert!(cut.held() < 2 + usize::from(u16::MAX) + step, "more is held than one frame");
    }
    assert_eq!(whole.frame(), None, "a frame was lost");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(deframer: &mut Deframer) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(frame) = deframer.frame() {
            out.push(frame.to_vec());
        }
        out
    }

    #[test]
    fn frames_cut_anywhere_come_out_whole() {
        let sent: [&[u8]; 4] = [b"abc", b"", &[7; 5000], b"z"];
        let stream: Vec<u8> = sent.iter().flat_map(|f| framed(f).unwrap_or_default()).collect();
        for step in [1, 2, 3, 7, CHUNK, stream.len()] {
            let mut deframer = Deframer::default();
            let mut got = Vec::new();
            for chunk in stream.chunks(step) {
                deframer.push(chunk);
                got.extend(frames(&mut deframer));
            }
            assert_eq!(got, sent.map(<[u8]>::to_vec), "read {step} bytes at a time");
            assert_eq!(deframer.held(), 0);
        }
    }

    proptest::proptest! {
        #[test]
        fn any_stream_cut_any_way_gives_the_same_frames(data: Vec<u8>) {
            rfc4571_stream(&data);
        }
    }

    #[test]
    fn the_longest_frame_fits_and_a_longer_one_is_not_framed() {
        let longest = vec![1u8; usize::from(u16::MAX)];
        let mut deframer = Deframer::default();
        deframer.push(&framed(&longest).unwrap_or_default());
        assert_eq!(deframer.frame().map(<[u8]>::len), Some(longest.len()));
        assert_eq!(framed(&vec![0u8; usize::from(u16::MAX) + 1]), None);
    }
}
