use bytes::{BufMut, Bytes, BytesMut};

use super::*;
use crate::message::{AUDIO, Control, Message, VIDEO};

fn message(id: u32, timestamp: u32, type_id: u8, stream_id: u32, length: usize) -> Message {
    let payload: Vec<u8> = (0..length).map(|i| (i * 7 + length) as u8).collect();
    Message { chunk_stream_id: id, timestamp, type_id, stream_id, payload: Bytes::from(payload) }
}

fn write(writer: &mut ChunkWriter, messages: &[Message]) -> Vec<u8> {
    let mut out = Vec::new();
    for m in messages {
        writer.write(m, &mut out).unwrap();
    }
    out
}

/// Every message in `wire`, given to the reader `step` bytes at a time.
fn read(reader: &mut ChunkReader, wire: &[u8], step: usize) -> Result<Vec<Message>, ChunkError> {
    let mut input = BytesMut::new();
    let mut out = Vec::new();
    for piece in wire.chunks(step) {
        input.extend_from_slice(piece);
        while let Some(message) = reader.read(&mut input)? {
            out.push(message);
        }
        assert!(input.len() < MAX_HEADER, "{} bytes left unread", input.len());
    }
    Ok(out)
}

fn reader() -> ChunkReader {
    ChunkReader::new(ChunkLimits::default())
}

/// A format 0 chunk written by hand, its payload not split.
fn raw0(id: u8, time: u32, length: u32, type_id: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![id];
    out.extend_from_slice(&time.to_be_bytes()[1..]);
    out.extend_from_slice(&length.to_be_bytes()[1..]);
    out.push(type_id);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn what_is_written_is_read_whatever_the_reads() {
    // Ids of one, two and three header bytes, both ends of each; lengths
    // around the chunk size; every header format the writer uses.
    let ids = [2, 3, 63, 64, 319, 320, 65_599];
    let mut messages = Vec::new();
    for (n, &id) in ids.iter().enumerate() {
        let n = n as u32;
        for length in [0, 1, 127, 128, 129, 1000] {
            messages.push(message(id, 1000 + n, VIDEO, 1, length));
        }
        messages.push(message(id, 1040 + n, VIDEO, 1, 1000)); // format 2
        messages.push(message(id, 1080 + n, AUDIO, 1, 20)); // format 1
        messages.push(message(id, 1080 + n, AUDIO, 2, 20)); // format 0: another message stream
        messages.push(message(id, 5, AUDIO, 2, 20)); // format 0: back in time
    }
    let wire = write(&mut ChunkWriter::default(), &messages);
    for step in [1, 2, 3, 17, 129, wire.len()] {
        let mut reader = reader();
        assert_eq!(read(&mut reader, &wire, step).unwrap(), messages, "{step}");
        assert_eq!(reader.buffered(), 0);
        let stats = reader.stats();
        assert_eq!(stats.messages as usize, messages.len());
        assert!(stats.chunks.iter().all(|&n| n > 0), "{stats:?}");
    }
}

#[test]
fn the_chunk_size_announced_changes_both_ends() {
    let mut writer = ChunkWriter::default();
    let mut wire = write(&mut writer, &[message(4, 0, VIDEO, 1, 500)]);
    writer.set_chunk_size(OUR_CHUNK_SIZE, &mut wire).unwrap();
    assert_eq!(writer.chunk_size(), 4096);
    let before = wire.len();
    writer.write(&message(4, 40, VIDEO, 1, 8192), &mut wire).unwrap();
    // 8192 bytes in two chunks: a format 1 header and one format 3 byte.
    assert_eq!(wire.len() - before, 8 + 8192 + 1);
    let mut reader = reader();
    let messages = read(&mut reader, &wire, 100).unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1], Control::SetChunkSize(4096).message());
    assert_eq!(reader.chunk_size(), 4096);
    assert_eq!(messages[2], message(4, 40, VIDEO, 1, 8192));
    assert_eq!(writer.set_chunk_size(0, &mut wire), Err(ChunkError::ChunkSize(0)));
    assert_eq!(writer.set_chunk_size(MAX_CHUNK_SIZE + 1, &mut wire), Err(ChunkError::ChunkSize(MAX_CHUNK_SIZE + 1)));
}

#[test]
fn a_chunk_size_out_of_range_ends_the_stream() {
    for size in [0, MAX_CHUNK_SIZE + 1, 0x8000_0000, u32::MAX] {
        let wire = write(&mut ChunkWriter::default(), &[Control::SetChunkSize(size).message()]);
        assert_eq!(read(&mut reader(), &wire, 100), Err(ChunkError::ChunkSize(size)));
    }
    let wire = write(&mut ChunkWriter::default(), &[Control::SetChunkSize(MAX_CHUNK_SIZE).message()]);
    assert_eq!(read(&mut reader(), &wire, 100).unwrap().len(), 1);
}

#[test]
fn extended_timestamps_are_on_every_chunk_of_their_message() {
    let times = [0x00ff_fffe, 0x00ff_ffff, 0x0100_0000, 0xffff_fff0, 24, 0x0200_0000];
    let messages: Vec<_> = times.iter().map(|&t| message(6, t, VIDEO, 1, 300)).collect();
    let mut writer = ChunkWriter::default();
    let mut wire = Vec::new();
    writer.write(&messages[0], &mut wire).unwrap();
    assert_eq!(wire.len(), 12 + 300 + 2, "below the mark: no extended field");
    let start = wire.len();
    writer.write(&message(6, 0x0200_0000, AUDIO, 1, 300), &mut wire).unwrap();
    // A format 1 delta over the mark: 4 extended bytes on all three chunks.
    assert_eq!(wire.len() - start, 8 + 4 + 300 + 2 * 5);
    assert_eq!(read(&mut reader(), &wire, 7).unwrap().last().unwrap().timestamp, 0x0200_0000);

    let wire = write(&mut ChunkWriter::default(), &messages);
    let read_back = read(&mut reader(), &wire, 11).unwrap();
    // The last two cross the 32-bit wrap and then jump by more than 24 bits.
    assert_eq!(read_back, messages);
}

/// The clock goes round after 49.7 days: a difference is still a difference.
#[test]
fn the_timestamp_wraps() {
    let messages = [message(6, u32::MAX - 10, VIDEO, 1, 5), message(6, 30, VIDEO, 1, 5)];
    let wire = write(&mut ChunkWriter::default(), &messages);
    // The first message: 12 header bytes, 4 extended ones, 5 of payload.
    assert_eq!(wire[21], 0x86, "a format 2 header across the wrap");
    assert_eq!(read(&mut reader(), &wire, 100).unwrap(), messages);
}

/// FFmpeg starts a message with a format 3 header when it is as long as the
/// last, of its type and as far apart: the difference is added again.
#[test]
fn a_format_3_header_that_starts_a_message_adds_the_last_difference() {
    let mut wire = raw0(5, 100, 2, AUDIO, b"ab");
    wire.push(0xc5); // after format 0, the "difference" is its time
    wire.extend_from_slice(b"cd");
    wire.push(0x85); // format 2, difference 23
    wire.extend_from_slice(&[0, 0, 23]);
    wire.extend_from_slice(b"ef");
    wire.push(0xc5);
    wire.extend_from_slice(b"gh");
    let times: Vec<u32> = read(&mut reader(), &wire, 1).unwrap().iter().map(|m| m.timestamp).collect();
    assert_eq!(times, [100, 200, 223, 246]);
}

#[test]
fn two_messages_interleaved_are_both_put_together() {
    let video: Vec<u8> = vec![1; 200];
    let audio: Vec<u8> = vec![2; 200];
    let mut wire = raw0(4, 10, 200, VIDEO, &video[..128]);
    wire.extend_from_slice(&raw0(5, 12, 200, AUDIO, &audio[..128]));
    wire.push(0xc4);
    wire.extend_from_slice(&video[128..]);
    wire.push(0xc5);
    wire.extend_from_slice(&audio[128..]);
    let messages = read(&mut reader(), &wire, 13).unwrap();
    assert_eq!((messages[0].type_id, messages[0].payload.as_ref()), (VIDEO, video.as_slice()));
    assert_eq!((messages[1].type_id, messages[1].payload.as_ref()), (AUDIO, audio.as_slice()));
}

#[test]
fn a_message_over_the_cap_is_read_past_without_being_kept() {
    let limits = ChunkLimits { max_message: 1000, max_partial_bytes: 4000, max_chunk_streams: 64 };
    let messages = [message(4, 0, VIDEO, 1, 1000), message(4, 40, VIDEO, 1, 1001), message(4, 80, VIDEO, 1, 3)];
    let wire = write(&mut ChunkWriter::default(), &messages);
    let mut reader = ChunkReader::new(limits);
    let mut input = BytesMut::from(wire.as_slice());
    assert_eq!(reader.read(&mut input).unwrap(), Some(messages[0].clone()));
    assert_eq!(reader.read(&mut input).unwrap(), Some(messages[2].clone()));
    assert_eq!(reader.stats().too_long, 1);
    // Fed a byte at a time, nothing of the long one is ever held.
    let mut reader = ChunkReader::new(limits);
    let wire = write(&mut ChunkWriter::default(), &[message(4, 0, VIDEO, 1, MAX_MESSAGE)]);
    let mut input = BytesMut::new();
    for piece in wire.chunks(65_536) {
        input.extend_from_slice(piece);
        assert_eq!(reader.read(&mut input).unwrap(), None);
        assert_eq!(reader.buffered(), 0);
    }
}

#[test]
fn partial_messages_share_one_budget() {
    let limits = ChunkLimits { max_message: 1000, max_partial_bytes: 250, max_chunk_streams: 64 };
    let mut reader = ChunkReader::new(limits);
    // Two messages of 200 bytes, interleaved: the second does not fit.
    let mut wire = raw0(4, 0, 200, VIDEO, &[1; 128]);
    wire.extend_from_slice(&raw0(5, 0, 200, AUDIO, &[2; 128]));
    wire.push(0xc4);
    wire.extend_from_slice(&[1; 72]);
    wire.push(0xc5);
    wire.extend_from_slice(&[2; 72]);
    // And the room is free again afterwards.
    wire.extend_from_slice(&raw0(5, 5, 100, AUDIO, &[3; 100]));
    let mut input = BytesMut::new();
    let mut out = Vec::new();
    for &byte in &wire {
        input.put_u8(byte);
        out.extend(reader.read(&mut input).unwrap());
        assert!(reader.buffered() <= 250);
    }
    assert_eq!(out.iter().map(|m| (m.chunk_stream_id, m.payload.len())).collect::<Vec<_>>(), [(4, 200), (5, 100)]);
    assert_eq!(reader.stats().over_budget, 1);
    assert_eq!(reader.buffered(), 0);
}

#[test]
fn an_abort_drops_the_partial_message_of_its_stream() {
    let mut wire = raw0(4, 0, 200, VIDEO, &[1; 128]);
    wire.extend_from_slice(&write(&mut ChunkWriter::default(), &[Control::Abort(4).message()]));
    // The next chunk of stream 4 starts a message: the old one is gone.
    wire.extend_from_slice(&raw0(4, 9, 3, VIDEO, b"new"));
    let mut reader = reader();
    let messages = read(&mut reader, &wire, 9).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].payload.as_ref(), b"new");
    assert_eq!((reader.stats().dropped, reader.buffered()), (1, 0));
}

#[test]
fn a_new_header_gives_up_the_message_in_progress() {
    let mut wire = raw0(4, 0, 200, VIDEO, &[1; 128]);
    wire.extend_from_slice(&raw0(4, 40, 3, VIDEO, b"new"));
    let mut reader = reader();
    let messages = read(&mut reader, &wire, 50).unwrap();
    assert_eq!((messages.len(), messages[0].payload.as_ref()), (1, b"new".as_slice()));
    assert_eq!((reader.stats().dropped, reader.buffered()), (1, 0));
}

#[test]
fn chunk_stream_ids_are_bounded() {
    let mut writer = ChunkWriter::default();
    let messages: Vec<_> = (0..64).map(|i| message(3 + i, 0, AUDIO, 1, 1)).collect();
    let mut wire = write(&mut writer, &messages);
    let mut reader = reader();
    assert_eq!(read(&mut reader, &wire, 1000).unwrap().len(), 64);
    wire = write(&mut writer, &[message(200, 0, AUDIO, 1, 1)]);
    assert_eq!(read(&mut reader, &wire, 1000), Err(ChunkError::TooManyStreams(64)));
}

#[test]
fn a_header_that_needs_one_before_it_is_refused() {
    for (first, format) in [(0x84u8, 2), (0xc4, 3)] {
        let wire = [first, 0, 0, 1, 9];
        assert_eq!(read(&mut reader(), &wire, 5), Err(ChunkError::NoHeader { id: 4, format }));
    }
    // A format 1 header first is taken, on message stream 0.
    let wire = [0x44, 0, 0, 7, 0, 0, 1, AUDIO, b'x'];
    let messages = read(&mut reader(), &wire, 2).unwrap();
    assert_eq!((messages[0].stream_id, messages[0].timestamp, messages[0].payload.as_ref()), (0, 7, &b"x"[..]));
}

#[test]
fn what_cannot_be_written_is_refused_and_writes_nothing() {
    let mut out = Vec::new();
    let mut writer = ChunkWriter::default();
    for id in [0, 1, 65_600, u32::MAX] {
        assert_eq!(writer.write(&message(id, 0, AUDIO, 1, 1), &mut out), Err(ChunkError::StreamId(id)));
    }
    let long = message(4, 0, AUDIO, 1, MAX_MESSAGE + 1);
    assert_eq!(writer.write(&long, &mut out), Err(ChunkError::TooLong(MAX_MESSAGE + 1)));
    assert!(out.is_empty());
}

/// The longest message there is, in chunks of the largest size.
#[test]
fn a_16_mib_message() {
    let limits = ChunkLimits { max_message: MAX_MESSAGE, max_partial_bytes: MAX_MESSAGE, max_chunk_streams: 4 };
    let long = message(4, 0, VIDEO, 1, MAX_MESSAGE);
    for size in [128, MAX_CHUNK_SIZE] {
        let mut writer = ChunkWriter::default();
        let mut wire = Vec::new();
        writer.set_chunk_size(size, &mut wire).unwrap();
        writer.write(&long, &mut wire).unwrap();
        let messages = read(&mut ChunkReader::new(limits), &wire, 65_536).unwrap();
        assert!(messages[1] == long, "chunk size {size}");
    }
}
