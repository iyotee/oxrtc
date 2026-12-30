//! One connection: the handshake, then messages into a
//! [`ServerSession`] and its actions out, each step under its deadline.

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::{Buf, BytesMut};
use oxrtc_core::SilentEntry;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};

use crate::chunk::{ChunkLimits, ChunkReader, ChunkWriter};
use crate::handshake::ServerHandshake;
use crate::session::{Action, CloseReason, Event, Refusal, ServerSession, SessionConfig};

use super::redact;
use super::registry::Registration;
use super::{Counter, SETUP_MAX_MESSAGE, Shared};

/// Bytes read at once.
const READ: usize = 8 * 1024;

/// The socket and what is owed to the peer.
struct Link<'a> {
    socket: TcpStream,
    writer: ChunkWriter,
    registration: &'a Registration,
    shared: &'a Shared,
}

impl Link<'_> {
    /// Reads more into `input`; the cause when nothing more will come.
    async fn read(&mut self, input: &mut BytesMut) -> Result<usize, Counter> {
        input.reserve(READ);
        match self.socket.read_buf(input).await {
            Ok(0) | Err(_) => Err(Counter::PeerClosed),
            Ok(n) => {
                self.registration.read(n);
                self.shared.stats.add(Counter::InboundBytes, n as u64);
                Ok(n)
            }
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), Counter> {
        match timeout(self.shared.config.write_timeout, self.socket.write_all(bytes)).await {
            Ok(Ok(())) => {
                self.registration.wrote(bytes.len());
                self.shared.stats.add(Counter::OutboundBytes, bytes.len() as u64);
                Ok(())
            }
            Ok(Err(_)) => Err(Counter::PeerClosed),
            Err(_) => Err(Counter::WriteTimeout),
        }
    }

    /// The handshake; what the peer sent behind it stays in `input`.
    async fn handshake(&mut self, input: &mut BytesMut) -> Result<(), Counter> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u32);
        let mut handshake = ServerHandshake::new(time);
        let mut out = Vec::new();
        while !handshake.is_done() {
            self.read(input).await?;
            out.clear();
            let used = handshake.advance(input, &mut out).map_err(|error| {
                tracing::debug!(id = self.registration.id(), "rtmp: handshake refused: {error}");
                Counter::HandshakeFailed
            })?;
            input.advance(used.min(input.len()));
            if !out.is_empty() {
                self.write(&out).await?;
            }
        }
        Ok(())
    }

    /// Carries out `actions`, in order, and those they lead to.
    async fn apply(&mut self, session: &mut ServerSession, actions: Vec<Action>) -> Result<(), Counter> {
        let mut queue = std::collections::VecDeque::from(actions);
        let mut out = Vec::new();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Send(message) => {
                    // A message the writer refuses is ours to have got wrong.
                    self.writer.write(&message, &mut out).map_err(|_| Counter::Protocol)?;
                }
                Action::SetChunkSize(size) => {
                    self.writer.set_chunk_size(size, &mut out).map_err(|_| Counter::Protocol)?;
                }
                Action::Event(event) => queue.extend(self.event(session, event)),
                Action::Close(reason) => {
                    self.write(&out).await?;
                    let _ = timeout(self.shared.config.write_timeout, self.socket.shutdown()).await;
                    return Err(self.closed(reason));
                }
            }
        }
        if !out.is_empty() {
            self.write(&out).await?;
        }
        Ok(())
    }

    fn closed(&self, reason: CloseReason) -> Counter {
        match reason {
            CloseReason::Protocol(rule) => {
                tracing::debug!(id = self.registration.id(), "rtmp: closing: {rule}");
                Counter::Protocol
            }
            CloseReason::TooManyCommands => Counter::TooManyCommands,
            CloseReason::Refused => Counter::Refused,
        }
    }

    /// What an event of the session leads to.
    fn event(&mut self, session: &mut ServerSession, event: Event) -> Vec<Action> {
        match event {
            Event::Connected(info) => {
                self.shared.stats.add(Counter::Connected, 1);
                self.registration.describe(|d| {
                    d.user_agent = redact::printable(&info.flash_ver);
                    d.query = redact::query(&info.tc_url);
                });
                Vec::new()
            }
            Event::Publish { stream_id, .. } => {
                self.unserved("publishing");
                let why = Refusal::Failed("publishing over RTMP is not served by this version".to_owned());
                session.publish_refused(stream_id, &why)
            }
            Event::Play { stream_id, .. } => {
                self.unserved("playing");
                let why = Refusal::Failed("playing over RTMP is not served by this version".to_owned());
                session.play_refused(stream_id, &why)
            }
            // Nothing else follows a refused publish or play.
            _ => Vec::new(),
        }
    }

    fn unserved(&self, what: &str) {
        if let Some(refused) = self.shared.unserved.refused() {
            tracing::warn!(refused, "rtmp: {what} is not served by this version, the client is told so");
        }
    }

    /// Messages in, actions out, until something ends the connection.
    async fn session(&mut self, mut input: BytesMut, silent: &mut SilentEntry) -> Counter {
        let max_message = self.shared.config.max_message.min(SETUP_MAX_MESSAGE);
        let mut reader =
            ChunkReader::new(ChunkLimits { max_message, max_partial_bytes: 2 * max_message, ..ChunkLimits::default() });
        let mut session = ServerSession::new(SessionConfig::default());
        // One deadline for everything that leads to a `publish` or a `play`: a
        // peer that keeps sending something else does not keep its place.
        let deadline = Instant::now() + self.shared.config.read_timeout;
        silent.spoke();
        let mut fresh = input.len();
        loop {
            let done = timeout_at(deadline, async {
                let owed = session.received(fresh);
                self.apply(&mut session, owed).await?;
                loop {
                    let message = reader.read(&mut input).map_err(|error| {
                        tracing::debug!(id = self.registration.id(), "rtmp: closing: {error}");
                        Counter::Protocol
                    })?;
                    let Some(message) = message else { break };
                    let actions = session.on_message(message);
                    self.apply(&mut session, actions).await?;
                }
                self.read(&mut input).await
            })
            .await;
            match done {
                Ok(Ok(read)) => fresh = read,
                Ok(Err(cause)) => return cause,
                Err(_) => return Counter::SetupTimeout,
            }
        }
    }
}

/// Serves one accepted socket; says why it ended.
pub(super) async fn serve(
    socket: TcpStream,
    peer: SocketAddr,
    registration: &Registration,
    shared: &Shared,
    mut silent: SilentEntry,
) -> Counter {
    let mut link = Link { socket, writer: ChunkWriter::default(), registration, shared };
    let mut input = BytesMut::with_capacity(READ);
    let handshake = tokio::select! {
        handshake = timeout(shared.config.handshake_timeout, link.handshake(&mut input)) => handshake,
        // Let go for a client that waits: the listener is full.
        () = silent.evicted() => return Counter::HandshakeTimeout,
    };
    let cause = match handshake {
        Ok(Ok(())) => None,
        Ok(Err(cause)) => Some(cause),
        Err(_) => Some(Counter::HandshakeTimeout),
    };
    if let Some(cause) = cause {
        if let Some(failed) = shared.failed.refused() {
            tracing::warn!(%peer, failed, "rtmp: handshakes are failing (the last one: {cause:?})");
        }
        return cause;
    }
    link.session(input, &mut silent).await
}
