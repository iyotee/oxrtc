//! WebSocket frames written (RFC 6455 section 5).
//!
//! The RTSP byte stream goes out as **whole binary messages of one frame**:
//! go2rtc 1.9.15's reader knows no other kind of frame (no continuation, no
//! ping, no close: each ends its connection), so a longer write is cut into
//! several messages rather than fragmented. A client masks every frame it
//! sends with a key the caller draws; a server masks none (section 5.1).

/// The most payload of one data frame, written or read.
pub const MAX_FRAME: usize = 64 * 1024;

/// A frame's kind (section 5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    /// The next part of a fragmented message.
    Continuation,
    /// A text message.
    Text,
    /// A binary message.
    Binary,
    /// The closing handshake.
    Close,
    /// A ping.
    Ping,
    /// A pong.
    Pong,
}

impl Opcode {
    /// Its four bits.
    pub fn bits(self) -> u8 {
        match self {
            Self::Continuation => 0x0,
            Self::Text => 0x1,
            Self::Binary => 0x2,
            Self::Close => 0x8,
            Self::Ping => 0x9,
            Self::Pong => 0xA,
        }
    }

    /// The kind of four bits; `None` for the reserved ones.
    pub fn of(bits: u8) -> Option<Self> {
        [Self::Continuation, Self::Text, Self::Binary, Self::Close, Self::Ping, Self::Pong]
            .into_iter()
            .find(|op| op.bits() == bits)
    }

    /// Whether it is a control frame (125 bytes at most, never fragmented).
    pub fn is_control(self) -> bool {
        self.bits() >= 0x8
    }
}

/// Applies a masking key, from `offset` bytes into the payload (section 5.3).
pub(crate) fn mask(bytes: &mut [u8], key: [u8; 4], offset: usize) {
    let mut key = key;
    key.rotate_left(offset % 4);
    for chunk in bytes.chunks_mut(4) {
        for (byte, k) in chunk.iter_mut().zip(key) {
            *byte ^= k;
        }
    }
}

/// Appends one frame. A control frame's payload is cut at 125 bytes.
pub fn write_frame(out: &mut Vec<u8>, opcode: Opcode, fin: bool, payload: &[u8], key: Option<[u8; 4]>) {
    let payload = if opcode.is_control() { payload.get(..125).unwrap_or(payload) } else { payload };
    out.reserve(payload.len() + 14);
    out.push(u8::from(fin) << 7 | opcode.bits());
    let masked = u8::from(key.is_some()) << 7;
    match (u8::try_from(payload.len()), u16::try_from(payload.len())) {
        (Ok(short), _) if short < 126 => out.push(masked | short),
        (_, Ok(medium)) => {
            out.push(masked | 126);
            out.extend_from_slice(&medium.to_be_bytes());
        }
        _ => {
            out.push(masked | 127);
            out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    if let Some(key) = key {
        out.extend_from_slice(&key);
    }
    let at = out.len();
    out.extend_from_slice(payload);
    if let (Some(key), Some(written)) = (key, out.get_mut(at..)) {
        mask(written, key, 0);
    }
}

/// Appends bytes of the RTSP stream as binary messages of [`MAX_FRAME`] bytes
/// at most. `keys` gives each frame its masking key (`None` for a server).
pub fn write_data(out: &mut Vec<u8>, bytes: &[u8], mut keys: impl FnMut() -> Option<[u8; 4]>) {
    for part in bytes.chunks(MAX_FRAME) {
        write_frame(out, Opcode::Binary, true, part, keys());
    }
}

/// Appends a close frame with a status code (section 7.4).
pub fn write_close(out: &mut Vec<u8>, code: u16, key: Option<[u8; 4]>) {
    write_frame(out, Opcode::Close, true, &code.to_be_bytes(), key);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of RFC 6455 section 5.7.
    #[test]
    fn the_rfc_examples_are_written_byte_for_byte() {
        let key = [0x37, 0xfa, 0x21, 0x3d];
        let write = |op, fin, payload: &[u8], key| {
            let mut out = Vec::new();
            write_frame(&mut out, op, fin, payload, key);
            out
        };
        assert_eq!(write(Opcode::Text, true, b"Hello", None), [0x81, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]);
        assert_eq!(
            write(Opcode::Text, true, b"Hello", Some(key)),
            [0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58]
        );
        assert_eq!(write(Opcode::Text, false, b"Hel", None), [0x01, 0x03, 0x48, 0x65, 0x6c]);
        assert_eq!(write(Opcode::Continuation, true, b"lo", None), [0x80, 0x02, 0x6c, 0x6f]);
        assert_eq!(write(Opcode::Ping, true, b"Hello", None), [0x89, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]);
        assert_eq!(write(Opcode::Binary, true, &[7; 256], None)[..4], [0x82, 0x7E, 0x01, 0x00]);
        assert_eq!(write(Opcode::Binary, true, &vec![7; 65536], None)[..10], [0x82, 0x7F, 0, 0, 0, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn a_long_write_is_whole_messages_not_fragments() {
        let mut out = Vec::new();
        write_data(&mut out, &vec![1; MAX_FRAME + 3], || None);
        assert_eq!(out[..10], [0x82, 0x7F, 0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(out[10 + MAX_FRAME..], [0x82, 3, 1, 1, 1]);
    }

    #[test]
    fn each_frame_of_a_client_takes_its_own_key() {
        let mut next = 0;
        let mut out = Vec::new();
        write_data(&mut out, &vec![0; MAX_FRAME + 1], || {
            next += 1;
            Some([next; 4])
        });
        assert_eq!(next, 2);
        assert_eq!(out[out.len() - 7..], [0x82, 0x81, 2, 2, 2, 2, 2]);
    }

    #[test]
    fn a_control_frame_never_exceeds_125_bytes() {
        let mut out = Vec::new();
        write_frame(&mut out, Opcode::Ping, true, &[1; 200], None);
        assert_eq!((out.len(), out[1]), (127, 125));
        out.clear();
        write_close(&mut out, 1000, None);
        assert_eq!(out, [0x88, 2, 0x03, 0xE8]);
    }

    #[test]
    fn a_mask_applied_in_pieces_is_the_mask_applied_whole() {
        let key = [1, 2, 3, 4];
        let mut whole = (0..23).collect::<Vec<u8>>();
        let mut pieces = whole.clone();
        mask(&mut whole, key, 0);
        let mut at = 0;
        for size in [1, 5, 2, 7, 8] {
            mask(&mut pieces[at..at + size], key, at);
            at += size;
        }
        assert_eq!(whole, pieces);
    }
}
