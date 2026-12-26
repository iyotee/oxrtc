//! WebSocket frames read, from reads cut anywhere.
//!
//! [`Decoder::decode`] appends the payload of the data frames to the caller's
//! buffer as it arrives (the tunnel is a byte stream: message boundaries mean
//! nothing to RTSP, and MediaMTX 1.21.3 puts two requests in one frame as well
//! as one in two) and reports the control frames apart. It holds a frame
//! header and a control payload, 139 bytes at most, whatever the peer
//! announces: a data frame over [`MAX_FRAME`](crate::frame::MAX_FRAME) bytes or
//! a message over [`MAX_MESSAGE`] is refused at its header.
//!
//! Text messages are read like binary ones. Interleaved RTP is not UTF-8 and
//! nothing here reads the bytes as text; go2rtc 1.9.15 ends the connection on a
//! text frame, and a peer that labels its RTSP replies "text" costs nothing to
//! understand.

use crate::frame::{MAX_FRAME, Opcode, mask};

/// The most payload of one message, over all its fragments.
pub const MAX_MESSAGE: usize = 256 * 1024;

/// A header's longest form: two bytes, eight of length, four of key.
const MAX_HEADER: usize = 14;

/// Which side of the connection is reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Reading what a client sends: every frame must be masked.
    Server,
    /// Reading what a server sends: no frame may be masked.
    Client,
}

/// A control frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// To be answered by a pong with the same payload. Only the latest needs an
    /// answer (RFC 6455 section 5.5.3), which bounds what a flood of pings can
    /// make a peer write.
    Ping(Vec<u8>),
    /// The answer to a ping of ours.
    Pong,
    /// The peer is closing, with its status code if it gave one. Nothing after
    /// it is read.
    Close(Option<u16>),
}

/// Why the stream is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WsError {
    /// A reserved bit or opcode.
    #[error("a WebSocket frame with reserved bits or opcode")]
    Reserved,
    /// A client's frame not masked, or a server's frame masked.
    #[error("a WebSocket frame masked the wrong way round")]
    Mask,
    /// A control frame fragmented or over 125 bytes, a close of one byte.
    #[error("a malformed WebSocket control frame")]
    Control,
    /// A continuation with nothing to continue, or a message inside another.
    #[error("WebSocket fragments out of order")]
    Sequence,
    /// A frame over [`MAX_FRAME`] or a message over [`MAX_MESSAGE`].
    #[error("a WebSocket frame or message too big")]
    TooBig,
}

impl WsError {
    /// The status code a close frame answers it with (RFC 6455 section 7.4).
    pub fn close_code(self) -> u16 {
        match self {
            Self::TooBig => 1009,
            _ => 1002,
        }
    }
}

/// The frame whose payload is being read.
#[derive(Debug, Clone, Copy)]
struct Payload {
    opcode: Opcode,
    fin: bool,
    left: usize,
    key: Option<[u8; 4]>,
    at: usize,
}

/// The decoder of one direction of a connection.
#[derive(Debug, Clone)]
pub struct Decoder {
    side: Side,
    header: Vec<u8>,
    payload: Option<Payload>,
    control: Vec<u8>,
    /// The bytes of the fragmented message so far, while one is open.
    message: Option<usize>,
    closed: bool,
}

impl Decoder {
    /// A decoder of what the other side sends, from the byte after the upgrade.
    pub fn new(side: Side) -> Self {
        Self { side, header: Vec::new(), payload: None, control: Vec::new(), message: None, closed: false }
    }

    /// Whether a close frame has been read.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// The bytes held between two calls: a header and a control payload.
    pub fn held(&self) -> usize {
        self.header.len() + self.control.len()
    }

    /// Reads the next bytes: data payload is appended to `data`, control frames
    /// to `controls`.
    ///
    /// # Errors
    ///
    /// [`WsError`]: close with [`WsError::close_code`] and give the connection
    /// up. What preceded the bad frame has been appended.
    pub fn decode(&mut self, mut input: &[u8], data: &mut Vec<u8>, controls: &mut Vec<Control>) -> Result<(), WsError> {
        while !self.closed {
            if let Some(mut payload) = self.payload {
                let take = payload.left.min(input.len());
                let (part, rest) = input.split_at_checked(take).unwrap_or((input, &[]));
                input = rest;
                let into = if payload.opcode.is_control() { &mut self.control } else { &mut *data };
                let start = into.len();
                into.extend_from_slice(part);
                if let (Some(key), Some(written)) = (payload.key, into.get_mut(start..)) {
                    mask(written, key, payload.at);
                }
                payload.left -= part.len();
                payload.at += part.len();
                if payload.left > 0 {
                    self.payload = Some(payload);
                    return Ok(());
                }
                self.payload = None;
                self.finish(payload, controls)?;
                continue;
            }
            let Some((&byte, rest)) = input.split_first() else { return Ok(()) };
            input = rest;
            self.header.push(byte);
            if let Some(payload) = self.read_header()? {
                self.header.clear();
                self.payload = Some(payload);
            }
        }
        Ok(())
    }

    /// The frame the header announces, once all of it is in.
    fn read_header(&mut self) -> Result<Option<Payload>, WsError> {
        let (Some(&first), Some(&second)) = (self.header.first(), self.header.get(1)) else { return Ok(None) };
        let opcode = Opcode::of(first & 0x0F).filter(|_| first & 0x70 == 0).ok_or(WsError::Reserved)?;
        let fin = first & 0x80 != 0;
        let masked = second & 0x80 != 0;
        if masked != (self.side == Side::Server) {
            return Err(WsError::Mask);
        }
        let short = second & 0x7F;
        if opcode.is_control() && (!fin || short > 125) {
            return Err(WsError::Control);
        }
        let extended = match short {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let size = 2 + extended + if masked { 4 } else { 0 };
        debug_assert!(size <= MAX_HEADER);
        if self.header.len() < size {
            return Ok(None);
        }
        let length = if extended == 0 {
            u64::from(short)
        } else {
            self.header.iter().skip(2).take(extended).fold(0u64, |n, &b| n << 8 | u64::from(b))
        };
        let length = usize::try_from(length).ok().filter(|&n| n <= MAX_FRAME).ok_or(WsError::TooBig)?;
        if !opcode.is_control() {
            let so_far = match (opcode, self.message) {
                (Opcode::Continuation, Some(so_far)) => so_far,
                (Opcode::Continuation, None) | (_, Some(_)) => return Err(WsError::Sequence),
                (_, None) => 0,
            };
            let total = so_far + length;
            if total > MAX_MESSAGE {
                return Err(WsError::TooBig);
            }
            self.message = (!fin).then_some(total);
        }
        // A masked header ends with its key; an unmasked one may be 2 bytes long.
        let key = size.checked_sub(4).filter(|_| masked).and_then(|at| match self.header.get(at..size) {
            Some(&[a, b, c, d]) => Some([a, b, c, d]),
            _ => None,
        });
        Ok(Some(Payload { opcode, fin, left: length, key, at: 0 }))
    }

    /// A frame's last byte is in.
    fn finish(&mut self, payload: Payload, controls: &mut Vec<Control>) -> Result<(), WsError> {
        debug_assert!(payload.fin || !payload.opcode.is_control());
        match payload.opcode {
            Opcode::Ping => controls.push(Control::Ping(std::mem::take(&mut self.control))),
            Opcode::Pong => {
                self.control.clear();
                controls.push(Control::Pong);
            }
            Opcode::Close => {
                let code = match *self.control.as_slice() {
                    [] => None,
                    [a, b, ..] => Some(u16::from_be_bytes([a, b])),
                    [_] => return Err(WsError::Control),
                };
                self.control.clear();
                self.closed = true;
                controls.push(Control::Close(code));
            }
            Opcode::Continuation | Opcode::Text | Opcode::Binary => {}
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "decoder_tests.rs"]
mod tests;
