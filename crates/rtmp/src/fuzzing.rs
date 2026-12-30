//! The invariants the fuzz targets `rtmp_handshake` and `rtmp_chunks` check,
//! each as an error naming what broke.

pub use crate::challenge::fuzzing::rejection_invariants;
pub use crate::fuzzing_client::client_bytes;
pub use crate::fuzzing_commands::commands_bytes;
pub use crate::url::fuzzing::url_invariants;

use bytes::{Bytes, BytesMut};

use crate::chunk::{CHUNK_STREAM_IDS, ChunkError, ChunkLimits, ChunkReader, ChunkWriter, MAX_HEADER};
use crate::handshake::digest::{self, Side};
use crate::handshake::{ClientHandshake, Form, HandshakeError, PACKET, SIDE_BYTES, Scheme, ServerHandshake};
use crate::message::{ABORT, Control, Message, SET_CHUNK_SIZE};

fn check(holds: bool, what: &str) -> Result<(), String> {
    if holds { Ok(()) } else { Err(what.to_owned()) }
}

/// Either side of a handshake, for the harness.
enum End {
    Server(ServerHandshake),
    Client(ClientHandshake),
}

impl End {
    fn advance(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<usize, HandshakeError> {
        match self {
            Self::Server(s) => s.advance(input, out),
            Self::Client(c) => c.advance(input, out),
        }
    }

    fn done(&self) -> bool {
        match self {
            Self::Server(s) => s.is_done(),
            Self::Client(c) => c.is_done(),
        }
    }
}

/// What a handshake fed `input` in reads of `step` bytes did.
type Outcome = (usize, usize, bool, Option<HandshakeError>);

fn drive(end: &mut End, input: &[u8], step: usize, out: &mut Vec<u8>) -> Result<Outcome, String> {
    let mut taken = 0;
    for piece in input.chunks(step.max(1)) {
        match end.advance(piece, out) {
            Ok(n) => {
                check(n <= piece.len(), "took more than it was given")?;
                check(n == piece.len() || end.done(), "left bytes of its own unread")?;
                taken += n;
            }
            Err(error) => return Ok((taken, out.len(), false, Some(error))),
        }
    }
    check(taken <= SIDE_BYTES, "read more than a version byte and two packets")?;
    check(out.len() <= SIDE_BYTES, "wrote more than a version byte and two packets")?;
    check(end.done() == (taken == SIDE_BYTES), "done and the count disagree")?;
    Ok((taken, out.len(), end.done(), None))
}

/// `data[0]` chooses the read size and whether `data`'s `C1` is signed as a
/// Flash Player's, so that the digest path is reached; the rest is what the
/// peer sends.
///
/// # Errors
///
/// The invariant that broke.
pub fn handshake_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&choice, rest)) = data.split_first() else { return Ok(()) };
    let step = usize::from(choice >> 2) * 7 + 1;
    let mut peer = rest.to_vec();
    let signed = peer.get(1..=PACKET).and_then(|c1| <[u8; PACKET]>::try_from(c1).ok()).filter(|_| choice & 1 == 1);
    if let Some(mut c1) = signed {
        if c1.get(4..8) == Some(&[0u8; 4][..])
            && let Some(version) = c1.get_mut(4)
        {
            *version = 9;
        }
        let scheme = if choice & 2 == 0 { Scheme::DigestFirst } else { Scheme::KeyFirst };
        digest::sign(&mut c1, scheme, Side::Client);
        if let Some(to) = peer.get_mut(1..=PACKET) {
            to.copy_from_slice(&c1);
        }
    }

    // The server.
    let mut outcomes = Vec::new();
    for step in [step, peer.len().max(1)] {
        let mut end = End::Server(ServerHandshake::new(1));
        let mut out = Vec::new();
        let outcome = drive(&mut end, &peer, step, &mut out)?;
        if let End::Server(server) = &end
            && let Form::Digest(scheme) = server.form()
        {
            let s1 = out.get(1..=PACKET).and_then(|s| <[u8; PACKET]>::try_from(s).ok());
            let found = s1.and_then(|s1| digest::find(&s1, Side::Server)).map(|(s, _)| s);
            // Two schemes can both verify only by a collision of HMAC-SHA256.
            check(found == Some(scheme), "the S1 digest this server wrote does not verify")?;
        }
        outcomes.push(outcome);
    }
    check(outcomes.windows(2).all(|w| w.first() == w.last()), "the server depends on how the bytes were cut")?;

    // The client, in either form.
    for digest_form in [false, true] {
        let mut outcomes = Vec::new();
        for step in [step, rest.len().max(1)] {
            let mut out = Vec::new();
            let client = if digest_form {
                ClientHandshake::digest(1, Scheme::DigestFirst, &mut out)
            } else {
                ClientHandshake::plain(1, &mut out)
            };
            let mut end = End::Client(client.map_err(|e| e.to_string())?);
            outcomes.push(drive(&mut end, rest, step, &mut out)?);
        }
        check(outcomes.windows(2).all(|w| w.first() == w.last()), "the client depends on how the bytes were cut")?;
    }
    Ok(())
}

/// What reading `wire` in reads of `step` bytes gives.
fn read_all(wire: &[u8], step: usize, limits: ChunkLimits) -> Result<(Vec<Message>, Option<ChunkError>), String> {
    let mut reader = ChunkReader::new(limits);
    let mut input = BytesMut::new();
    let mut messages = Vec::new();
    for piece in wire.chunks(step.max(1)) {
        input.extend_from_slice(piece);
        loop {
            let read = reader.read(&mut input);
            check(reader.buffered() <= limits.max_partial_bytes, "holds more than the budget")?;
            match read {
                Ok(Some(message)) => {
                    check(message.payload.len() <= limits.max_message, "a message over the cap")?;
                    check(CHUNK_STREAM_IDS.contains(&message.chunk_stream_id), "an impossible chunk stream")?;
                    messages.push(message);
                }
                Ok(None) => break,
                Err(error) => return Ok((messages, Some(error))),
            }
        }
        check(input.len() < MAX_HEADER, "left more than a header unread")?;
    }
    Ok((messages, None))
}

/// Any bytes as a chunk stream, under small bounds, whole and cut.
fn any_wire(data: &[u8]) -> Result<(), String> {
    let Some((&[a, b], wire)) = data.split_first_chunk::<2>() else { return Ok(()) };
    let limits = ChunkLimits {
        max_message: usize::from(a) * 16,
        max_partial_bytes: usize::from(a) * 16 + usize::from(b) * 16,
        max_chunk_streams: usize::from(b % 8) + 1,
    };
    let whole = read_all(wire, wire.len().max(1), limits)?;
    let cut = read_all(wire, usize::from(b >> 3) + 1, limits)?;
    check(whole == cut, "the messages depend on how the bytes were cut")
}

/// Bytes of `data` as a list of messages and chunk size changes, written and
/// read back.
fn round_trip(data: &[u8]) -> Result<(), String> {
    const IDS: [u32; 8] = [2, 3, 4, 63, 64, 319, 320, 65_599];
    let Some((&step, script)) = data.split_first() else { return Ok(()) };
    let mut writer = ChunkWriter::default();
    let mut wire = Vec::new();
    let mut expected: Vec<Message> = Vec::new();
    let mut time = 0u32;
    for &[what, jump, a, b, type_id, stream] in script.as_chunks::<6>().0.iter().take(64) {
        if what % 11 == 0 {
            let size = u32::from(u16::from_be_bytes([a, b])) + 1;
            writer.set_chunk_size(size, &mut wire).map_err(|e| e.to_string())?;
            expected.push(Control::SetChunkSize(size).message());
            continue;
        }
        time = time.wrapping_add(match jump % 5 {
            0 => 0,
            1 => u32::from(a),
            2 => 0x00ff_ffff + u32::from(a),
            3 => u32::MAX - u32::from(a),
            _ => 40,
        });
        let length = usize::from(u16::from_be_bytes([a, b])) % 1500;
        let message = Message {
            chunk_stream_id: IDS.get(usize::from(what % 8)).copied().unwrap_or(3),
            timestamp: time,
            // The two that change how what follows is read are above.
            type_id: if type_id == SET_CHUNK_SIZE || type_id == ABORT { 20 } else { type_id },
            stream_id: u32::from(stream % 3),
            payload: Bytes::from((0..length).map(|i| (i as u8).wrapping_add(what)).collect::<Vec<_>>()),
        };
        writer.write(&message, &mut wire).map_err(|e| e.to_string())?;
        expected.push(message);
    }
    let limits = ChunkLimits { max_message: 4096, max_partial_bytes: 4096, max_chunk_streams: 64 };
    let (read, error) = read_all(&wire, usize::from(step) + 1, limits)?;
    check(error.is_none(), "what the writer wrote is refused")?;
    check(read == expected, "what was written is not what is read")
}

/// `data[0]` picks the half: any bytes into the reader, or messages made from
/// the bytes through the writer and the reader.
///
/// # Errors
///
/// The invariant that broke.
pub fn chunk_bytes(data: &[u8]) -> Result<(), String> {
    match data.split_first() {
        Some((&half, rest)) if half % 2 == 0 => any_wire(rest),
        Some((_, rest)) => round_trip(rest),
        None => Ok(()),
    }
}
