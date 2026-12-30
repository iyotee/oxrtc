//! The harness of `rtmp_client_replies`: what a server sends a player, any
//! bytes. Two readings of one input: as the chunk stream after the handshake,
//! and as a list of messages, which random bytes reach far more often.

use bytes::{Bytes, BytesMut};

use crate::chunk::{ChunkLimits, ChunkReader, ChunkWriter};
use crate::message::{AGGREGATE, Message};
use crate::session::{ClientAction, ClientConfig, ClientEvent, ClientSession};

fn check(holds: bool, what: &str) -> Result<(), String> {
    if holds { Ok(()) } else { Err(what.to_owned()) }
}

/// The session under test and what it has been seen to do.
struct Player {
    session: ClientSession,
    writer: ChunkWriter,
    plays: usize,
    ends: usize,
}

impl Player {
    fn new() -> Self {
        let session = ClientSession::new(ClientConfig {
            app: "live".to_owned(),
            tc_url: "rtmp://cam/live".to_owned(),
            flash_ver: "FMLE/3.0".to_owned(),
            swf_url: None,
            page_url: None,
            stream: "the-key".to_owned(),
            four_cc: vec!["hvc1".to_owned()],
            buffer_ms: 3000,
        });
        Self { session, writer: ChunkWriter::default(), plays: 0, ends: 0 }
    }

    fn take(&mut self, message: &Message) -> Result<(), String> {
        let ended = self.ends > 0;
        let mut actions = Vec::new();
        self.session.on_message(message, &mut actions);
        check(!ended || actions.is_empty(), "something was said after the end")?;
        // One message calls for four actions at most, unless it holds others.
        check(message.type_id == AGGREGATE || actions.len() <= 4, "too many actions for one message")?;
        let mut wire = Vec::new();
        for action in &actions {
            match action {
                ClientAction::Send(sent) => {
                    check(self.writer.write(sent, &mut wire).is_ok(), "an unwritable message")?;
                    self.plays += usize::from(sent.payload.starts_with(b"\x02\x00\x04play"));
                }
                ClientAction::Event(
                    ClientEvent::Rejected(text) | ClientEvent::Refused(text) | ClientEvent::Failed(text),
                ) => {
                    self.ends += 1;
                    check(text.chars().count() <= 512, "a server's text was not cut")?;
                }
                ClientAction::Event(ClientEvent::Ended) => self.ends += 1,
                ClientAction::Event(_) => {}
            }
        }
        check(self.plays <= 1, "play was sent twice")?;
        check(self.ends <= 1, "the session ended twice")?;
        if self.session.connect_unread() {
            let again = self.session.connect_without_codecs();
            check(self.writer.write(&again, &mut wire).is_ok(), "an unwritable connect")?;
            check(!self.session.connect_unread(), "asked to connect again twice")?;
        }
        Ok(())
    }
}

/// The input as the server's bytes, in reads of the length its first byte says.
fn as_wire(step: usize, data: &[u8]) -> Result<(), String> {
    let limits = ChunkLimits { max_message: 4096, max_partial_bytes: 8192, max_chunk_streams: 8 };
    let mut reader = ChunkReader::new(limits);
    let mut player = Player::new();
    let mut input = BytesMut::new();
    for part in data.chunks(step) {
        input.extend_from_slice(part);
        player.session.received(part.len());
        loop {
            match reader.read(&mut input) {
                Ok(Some(message)) => player.take(&message)?,
                Ok(None) => break,
                Err(_) => return Ok(()),
            }
        }
    }
    Ok(())
}

/// The input as messages: a type, a message stream, a length of two bytes,
/// then the body.
fn as_messages(mut data: &[u8]) -> Result<(), String> {
    let mut player = Player::new();
    while let Some((&[type_id, stream, high, low], rest)) = data.split_first_chunk::<4>() {
        let length = usize::from(u16::from_be_bytes([high, low])).min(rest.len());
        let (body, after) = rest.split_at_checked(length).unwrap_or((rest, &[]));
        data = after;
        let message = Message {
            chunk_stream_id: 3,
            timestamp: 0,
            type_id,
            stream_id: u32::from(stream),
            payload: Bytes::copy_from_slice(body),
        };
        player.take(&message)?;
    }
    Ok(())
}

/// Any bytes from a server: bounded, `play` once at most, nothing after an
/// end.
///
/// # Errors
///
/// The rule that broke.
pub fn client_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&first, rest)) = data.split_first() else { return Ok(()) };
    as_wire(usize::from(first).max(1), rest)?;
    as_messages(rest)
}
