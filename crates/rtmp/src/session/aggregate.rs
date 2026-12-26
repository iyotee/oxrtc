//! Aggregate messages (type 22): several messages in one.
//!
//! The body is a run of FLV-tag-like records, each: type (1 byte), size (3),
//! timestamp (3, then 1 more byte for its top eight bits), message stream id
//! (3), the body, and a 4-byte back pointer. The timestamps of the records are
//! on the time line of the first one; the message's own timestamp says where
//! that is on the connection's, so each record is moved by the difference.
//! The stream id of a record is ignored, as the specification says: the
//! aggregate's own is used.

#[cfg(test)]
use bytes::Bytes;

use crate::message::{AGGREGATE, Message};

const HEADER: usize = 11;
const BACK_POINTER: usize = 4;

/// The messages an aggregate holds, at most `max` of them, and whether the
/// whole body was read: a record cut short or a count over `max` ends the
/// reading and says `false` (what was read before it is returned).
#[must_use]
pub fn split(aggregate: &Message, max: usize) -> (Vec<Message>, bool) {
    let body = &aggregate.payload;
    let mut messages = Vec::new();
    let mut at = 0;
    let mut shift: Option<u32> = None;
    while at < body.len() {
        let Some(header) = body.get(at..at + HEADER) else {
            return (messages, false);
        };
        let [type_id, s0, s1, s2, t0, t1, t2, t3, ..] = *header else {
            return (messages, false);
        };
        let size = u32::from_be_bytes([0, s0, s1, s2]) as usize;
        let timestamp = u32::from_be_bytes([t3, t0, t1, t2]);
        let start = at + HEADER;
        let Some(end) = start.checked_add(size) else {
            return (messages, false);
        };
        if body.get(start..end).is_none() || messages.len() >= max {
            return (messages, false);
        }
        // The first record's time is the aggregate's.
        let base = *shift.get_or_insert_with(|| aggregate.timestamp.wrapping_sub(timestamp));
        if type_id != AGGREGATE {
            messages.push(Message {
                chunk_stream_id: aggregate.chunk_stream_id,
                timestamp: timestamp.wrapping_add(base),
                type_id,
                stream_id: aggregate.stream_id,
                payload: body.slice(start..end),
            });
        }
        // Without a back pointer (some encoders leave it out of the last
        // record) the next record, if any, follows directly.
        at = if body.len() >= end + BACK_POINTER { end + BACK_POINTER } else { end };
    }
    (messages, true)
}

#[cfg(test)]
mod tests {
    use bytes::BufMut;

    use super::*;
    use crate::message::{AUDIO, VIDEO};

    fn record(out: &mut Vec<u8>, type_id: u8, timestamp: u32, body: &[u8]) {
        out.push(type_id);
        out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes()[1..]);
        out.extend_from_slice(&timestamp.to_be_bytes()[1..]);
        out.push(timestamp.to_be_bytes()[0]);
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(body);
        out.put_u32(u32::try_from(body.len() + HEADER).unwrap());
    }

    fn aggregate(timestamp: u32, body: Vec<u8>) -> Message {
        Message { chunk_stream_id: 4, timestamp, type_id: AGGREGATE, stream_id: 1, payload: Bytes::from(body) }
    }

    #[test]
    fn records_are_split_and_moved_onto_the_connections_clock() {
        let mut body = Vec::new();
        record(&mut body, VIDEO, 1000, b"abc");
        record(&mut body, AUDIO, 1023, b"de");
        let (messages, whole) = split(&aggregate(5000, body), 8);
        assert!(whole);
        let times: Vec<_> = messages.iter().map(|m| (m.type_id, m.timestamp, m.stream_id)).collect();
        assert_eq!(times, [(VIDEO, 5000, 1), (AUDIO, 5023, 1)]);
        assert_eq!(&messages[0].payload[..], b"abc");
    }

    #[test]
    fn the_extended_byte_and_a_wrap_are_read() {
        let mut body = Vec::new();
        record(&mut body, VIDEO, 0x0100_0000, b"x");
        let (messages, whole) = split(&aggregate(0x0100_0000, body), 8);
        assert!(whole);
        assert_eq!(messages[0].timestamp, 0x0100_0000);
        let mut body = Vec::new();
        record(&mut body, VIDEO, 10, b"x");
        record(&mut body, VIDEO, 30, b"y");
        let (messages, _) = split(&aggregate(u32::MAX - 4, body), 8);
        assert_eq!((messages[0].timestamp, messages[1].timestamp), (u32::MAX - 4, 15));
    }

    #[test]
    fn a_short_record_a_count_over_the_bound_and_a_missing_last_pointer_are_handled() {
        let mut body = Vec::new();
        record(&mut body, VIDEO, 0, b"abc");
        record(&mut body, VIDEO, 1, b"def");
        let mut cut = body.clone();
        cut.truncate(cut.len() - 5);
        let (messages, whole) = split(&aggregate(0, cut), 8);
        assert_eq!((messages.len(), whole), (1, false), "the second record is cut short");
        let (messages, whole) = split(&aggregate(0, body.clone()), 1);
        assert_eq!((messages.len(), whole), (1, false), "over the bound");
        body.truncate(body.len() - BACK_POINTER);
        let (messages, whole) = split(&aggregate(0, body), 8);
        assert_eq!((messages.len(), whole), (2, true), "no pointer after the last record");
        assert_eq!(split(&aggregate(0, vec![9; 5]), 8), (Vec::new(), false));
    }

    #[test]
    fn a_size_that_overflows_is_refused() {
        let mut body = Vec::new();
        record(&mut body, VIDEO, 0, b"a");
        body[1] = 0xff;
        body[2] = 0xff;
        body[3] = 0xff;
        assert_eq!(split(&aggregate(0, body), 8), (Vec::new(), false));
    }
}
