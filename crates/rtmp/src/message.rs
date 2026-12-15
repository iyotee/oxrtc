//! Messages, and the protocol control messages (types 1 to 6).

use bytes::{BufMut, Bytes, BytesMut};

/// Set Chunk Size.
pub const SET_CHUNK_SIZE: u8 = 1;
/// Abort the partial message of a chunk stream.
pub const ABORT: u8 = 2;
/// Acknowledgement of the bytes received.
pub const ACKNOWLEDGEMENT: u8 = 3;
/// User control events.
pub const USER_CONTROL: u8 = 4;
/// Window Acknowledgement Size.
pub const WINDOW_ACK_SIZE: u8 = 5;
/// Set Peer Bandwidth.
pub const SET_PEER_BANDWIDTH: u8 = 6;
/// Audio data.
pub const AUDIO: u8 = 8;
/// Video data.
pub const VIDEO: u8 = 9;
/// Data message in AMF3 (a zero byte, then AMF0).
pub const DATA_AMF3: u8 = 15;
/// Shared object in AMF3.
pub const SHARED_OBJECT_AMF3: u8 = 16;
/// Command in AMF3 (a zero byte, then AMF0).
pub const COMMAND_AMF3: u8 = 17;
/// Data message in AMF0 (`onMetaData`).
pub const DATA_AMF0: u8 = 18;
/// Shared object in AMF0.
pub const SHARED_OBJECT_AMF0: u8 = 19;
/// Command in AMF0 (`connect`, `publish`...).
pub const COMMAND_AMF0: u8 = 20;
/// Aggregate: several messages in one.
pub const AGGREGATE: u8 = 22;

/// The chunk stream the protocol control messages are sent on.
pub const CONTROL_CHUNK_STREAM: u32 = 2;

/// One message of an RTMP connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The chunk stream it is carried on, 2 to 65599.
    pub chunk_stream_id: u32,
    /// Milliseconds, 32 bits, wrapping after 49.7 days.
    pub timestamp: u32,
    /// What the payload is ([`AUDIO`], [`COMMAND_AMF0`]...).
    pub type_id: u8,
    /// The message stream (0 for the connection's own messages).
    pub stream_id: u32,
    /// The payload, 16 MiB less a byte at most.
    pub payload: Bytes,
}

/// How hard a Set Peer Bandwidth is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitType {
    /// 0.
    Hard,
    /// 1.
    Soft,
    /// 2, and anything else a peer writes.
    Dynamic,
}

impl LimitType {
    fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Hard,
            1 => Self::Soft,
            _ => Self::Dynamic,
        }
    }

    fn byte(self) -> u8 {
        match self {
            Self::Hard => 0,
            Self::Soft => 1,
            Self::Dynamic => 2,
        }
    }
}

/// A user control event (message type 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserControl {
    /// 0: a message stream is ready.
    StreamBegin(u32),
    /// 1: the playback of a stream has ended.
    StreamEof(u32),
    /// 2: no more data on a stream for now.
    StreamDry(u32),
    /// 3: how much a player buffers, in milliseconds.
    SetBufferLength {
        /// The message stream.
        stream_id: u32,
        /// Its buffer.
        millis: u32,
    },
    /// 4: the stream is a recorded one.
    StreamIsRecorded(u32),
    /// 6: the server asks the peer to answer with this value.
    PingRequest(u32),
    /// 7: the answer.
    PingResponse(u32),
    /// An event this crate has no name for (5, or 26 and up, which some
    /// players send), with its data.
    Other {
        /// The event number.
        event: u16,
        /// What followed it.
        data: Bytes,
    },
}

/// A protocol control message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    /// The largest chunk the sender writes from now on.
    SetChunkSize(u32),
    /// Drop the partial message of this chunk stream.
    Abort(u32),
    /// The number of bytes received so far, wrapping.
    Acknowledgement(u32),
    /// A user control event.
    UserControl(UserControl),
    /// How many bytes the sender takes before it expects an acknowledgement.
    WindowAckSize(u32),
    /// Asks the peer to limit its output bandwidth.
    SetPeerBandwidth {
        /// The window, in bytes.
        size: u32,
        /// How hard.
        limit: LimitType,
    },
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes)
}

impl Control {
    /// The control message `payload` is, when `type_id` is one of 1 to 6 and
    /// the payload is long enough for it. Anything longer is read as far as the
    /// message goes, as every peer does.
    #[must_use]
    pub fn parse(type_id: u8, payload: &[u8]) -> Option<Self> {
        match type_id {
            SET_CHUNK_SIZE => u32_at(payload, 0).map(Self::SetChunkSize),
            ABORT => u32_at(payload, 0).map(Self::Abort),
            ACKNOWLEDGEMENT => u32_at(payload, 0).map(Self::Acknowledgement),
            WINDOW_ACK_SIZE => u32_at(payload, 0).map(Self::WindowAckSize),
            SET_PEER_BANDWIDTH => Some(Self::SetPeerBandwidth {
                size: u32_at(payload, 0)?,
                limit: LimitType::from_byte(payload.get(4).copied().unwrap_or(2)),
            }),
            USER_CONTROL => {
                let event = u16::from_be_bytes([*payload.first()?, *payload.get(1)?]);
                let value = u32_at(payload, 2);
                let user = match (event, value) {
                    (0, Some(v)) => UserControl::StreamBegin(v),
                    (1, Some(v)) => UserControl::StreamEof(v),
                    (2, Some(v)) => UserControl::StreamDry(v),
                    (3, Some(stream_id)) => UserControl::SetBufferLength { stream_id, millis: u32_at(payload, 6)? },
                    (4, Some(v)) => UserControl::StreamIsRecorded(v),
                    (6, Some(v)) => UserControl::PingRequest(v),
                    (7, Some(v)) => UserControl::PingResponse(v),
                    (0..=4 | 6 | 7, None) => return None,
                    (event, _) => {
                        UserControl::Other { event, data: Bytes::copy_from_slice(payload.get(2..).unwrap_or_default()) }
                    }
                };
                Some(Self::UserControl(user))
            }
            _ => None,
        }
    }

    /// The message that says this, on chunk stream 2 and message stream 0.
    #[must_use]
    pub fn message(&self) -> Message {
        let mut payload = BytesMut::new();
        let type_id = match self {
            Self::SetChunkSize(size) => {
                payload.put_u32(*size);
                SET_CHUNK_SIZE
            }
            Self::Abort(chunk_stream) => {
                payload.put_u32(*chunk_stream);
                ABORT
            }
            Self::Acknowledgement(received) => {
                payload.put_u32(*received);
                ACKNOWLEDGEMENT
            }
            Self::WindowAckSize(size) => {
                payload.put_u32(*size);
                WINDOW_ACK_SIZE
            }
            Self::SetPeerBandwidth { size, limit } => {
                payload.put_u32(*size);
                payload.put_u8(limit.byte());
                SET_PEER_BANDWIDTH
            }
            Self::UserControl(event) => {
                let (number, value) = match event {
                    UserControl::StreamBegin(v) => (0, Some(*v)),
                    UserControl::StreamEof(v) => (1, Some(*v)),
                    UserControl::StreamDry(v) => (2, Some(*v)),
                    UserControl::SetBufferLength { stream_id, .. } => (3, Some(*stream_id)),
                    UserControl::StreamIsRecorded(v) => (4, Some(*v)),
                    UserControl::PingRequest(v) => (6, Some(*v)),
                    UserControl::PingResponse(v) => (7, Some(*v)),
                    UserControl::Other { event, .. } => (*event, None),
                };
                payload.put_u16(number);
                if let Some(value) = value {
                    payload.put_u32(value);
                }
                match event {
                    UserControl::SetBufferLength { millis, .. } => payload.put_u32(*millis),
                    UserControl::Other { data, .. } => payload.put_slice(data),
                    _ => {}
                }
                USER_CONTROL
            }
        };
        Message {
            chunk_stream_id: CONTROL_CHUNK_STREAM,
            timestamp: 0,
            type_id,
            stream_id: 0,
            payload: payload.freeze(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_message_is_read_as_written() {
        let all = [
            Control::SetChunkSize(4096),
            Control::Abort(7),
            Control::Acknowledgement(u32::MAX),
            Control::WindowAckSize(2_500_000),
            Control::SetPeerBandwidth { size: 2_500_000, limit: LimitType::Dynamic },
            Control::SetPeerBandwidth { size: 1, limit: LimitType::Hard },
            Control::SetPeerBandwidth { size: 1, limit: LimitType::Soft },
            Control::UserControl(UserControl::StreamBegin(1)),
            Control::UserControl(UserControl::StreamEof(1)),
            Control::UserControl(UserControl::StreamDry(1)),
            Control::UserControl(UserControl::SetBufferLength { stream_id: 1, millis: 3000 }),
            Control::UserControl(UserControl::StreamIsRecorded(1)),
            Control::UserControl(UserControl::PingRequest(123)),
            Control::UserControl(UserControl::PingResponse(123)),
            Control::UserControl(UserControl::Other { event: 26, data: Bytes::from_static(b"ab") }),
        ];
        for control in all {
            let message = control.message();
            assert_eq!((message.chunk_stream_id, message.stream_id), (2, 0));
            assert_eq!(Control::parse(message.type_id, &message.payload), Some(control));
        }
    }

    #[test]
    fn short_payloads_and_other_types_are_not_controls() {
        for type_id in [SET_CHUNK_SIZE, ABORT, ACKNOWLEDGEMENT, WINDOW_ACK_SIZE, SET_PEER_BANDWIDTH] {
            assert_eq!(Control::parse(type_id, &[0, 0, 1]), None);
        }
        assert_eq!(Control::parse(USER_CONTROL, &[0, 6, 0]), None);
        assert_eq!(Control::parse(USER_CONTROL, &[0, 3, 0, 0, 0, 1]), None);
        assert_eq!(Control::parse(USER_CONTROL, &[0]), None);
        assert_eq!(Control::parse(VIDEO, &[0; 8]), None);
        // go2rtc and FFmpeg write five bytes; a four-byte one is taken too.
        assert_eq!(
            Control::parse(SET_PEER_BANDWIDTH, &[0, 0, 0, 9]),
            Some(Control::SetPeerBandwidth { size: 9, limit: LimitType::Dynamic })
        );
    }
}
