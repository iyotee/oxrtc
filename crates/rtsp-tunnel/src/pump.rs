//! A WebSocket tunnel run over a connection: the RTSP bytes of one side go in
//! and come out of an in-memory pipe, the frames go over the wire.
//!
//! [`websocket`] takes the connection after the upgrade (the bytes already read
//! beyond the head are the first of the frames) and returns the end of the pipe
//! the RTSP code reads and writes as if it were a plain connection. One task
//! per tunnel does the rest: it decodes what arrives, answers a ping with a
//! pong (only the latest, as RFC 6455 section 5.5.3 lets it), pings on a quiet
//! line, closes in both directions with a status code, and ends as soon as
//! either side does. A client masks every frame it writes with a fresh key
//! from the system's random source.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::watch;
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::decoder::{Control, Decoder, Side};
use crate::frame::{self, Opcode};

/// What each direction of the pipe holds before the writer waits for the reader.
pub const PIPE_BYTES: usize = 64 * 1024;

/// One read of the wire or of the pipe.
const READ_BYTES: usize = 16 * 1024;

/// A quiet line is pinged this often (the keepalive of a tunnel that RTSP's own
/// would not keep: an idle NAT forgets a connection in a few minutes).
pub const PING_EVERY: Duration = Duration::from_secs(30);

/// The time a closing frame has to be written.
const CLOSE_WITHIN: Duration = Duration::from_secs(2);

/// Which end of the WebSocket this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Writes masked frames and reads unmasked ones.
    Client,
    /// Writes unmasked frames and reads masked ones.
    Server,
}

impl Role {
    fn reads(self) -> Side {
        match self {
            Self::Client => Side::Client,
            Self::Server => Side::Server,
        }
    }
}

/// How the read half ended.
enum Ended {
    /// The peer sent a close frame.
    Closed(Option<u16>),
    /// The wire ended with no close frame.
    Eof,
    /// The wire failed, or the peer broke the protocol (the close code it earns).
    Broken(u16),
}

/// A masking key from the system's random source, or none for a server.
fn key(role: Role) -> Option<Option<[u8; 4]>> {
    match role {
        Role::Server => Some(None),
        Role::Client => {
            let mut key = [0u8; 4];
            getrandom::fill(&mut key).ok()?;
            Some(Some(key))
        }
    }
}

/// Runs a WebSocket tunnel over `wire` (past the upgrade; `leftover` is what was
/// read beyond the head) and returns the end of the pipe for the RTSP code.
/// Must be called inside a Tokio runtime.
pub fn websocket<W>(wire: W, leftover: Vec<u8>, role: Role) -> DuplexStream
where
    W: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    websocket_pinging(wire, leftover, role, PING_EVERY)
}

/// [`websocket`] with another ping period (tests).
pub fn websocket_pinging<W>(wire: W, leftover: Vec<u8>, role: Role, ping: Duration) -> DuplexStream
where
    W: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mine, theirs) = tokio::io::duplex(PIPE_BYTES);
    tokio::spawn(run(wire, leftover, role, theirs, ping));
    mine
}

async fn run<W>(wire: W, leftover: Vec<u8>, role: Role, pipe: DuplexStream, ping: Duration)
where
    W: AsyncRead + AsyncWrite + Unpin,
{
    let (mut wire_in, mut wire_out) = tokio::io::split(wire);
    let (mut pipe_in, mut pipe_out) = tokio::io::split(pipe);
    let (pong_tx, mut pong_rx) = watch::channel(None::<Vec<u8>>);
    let reader = read_wire(&mut wire_in, leftover, role.reads(), &mut pipe_out, &pong_tx);
    let writer = write_wire(&mut wire_out, &mut pipe_in, role, &mut pong_rx, ping);
    let farewell = tokio::select! {
        ended = reader => match ended {
            Ended::Closed(code) => Some(code.unwrap_or(1000)),
            Ended::Eof => None,
            Ended::Broken(code) => Some(code),
        },
        () = writer => Some(1000),
    };
    if let (Some(code), Some(key)) = (farewell, key(role)) {
        let mut out = Vec::new();
        frame::write_close(&mut out, code, key);
        let _ = timeout(CLOSE_WITHIN, async {
            wire_out.write_all(&out).await?;
            wire_out.shutdown().await
        })
        .await;
    }
    let _ = pipe_out.shutdown().await;
}

/// Wire to pipe: decodes frames, hands data on, notes the latest ping.
async fn read_wire<R, P>(
    wire: &mut R,
    leftover: Vec<u8>,
    side: Side,
    pipe: &mut P,
    pongs: &watch::Sender<Option<Vec<u8>>>,
) -> Ended
where
    R: AsyncRead + Unpin,
    P: AsyncWrite + Unpin,
{
    let mut decoder = Decoder::new(side);
    let mut buf = vec![0u8; READ_BYTES];
    let mut pending = leftover;
    let mut data = Vec::new();
    let mut controls = Vec::new();
    loop {
        if !pending.is_empty() {
            data.clear();
            controls.clear();
            let step = decoder.decode(&pending, &mut data, &mut controls);
            pending.clear();
            if !data.is_empty() && pipe.write_all(&data).await.is_err() {
                return Ended::Eof;
            }
            for control in controls.drain(..) {
                match control {
                    Control::Ping(payload) => {
                        pongs.send_replace(Some(payload));
                    }
                    Control::Pong => {}
                    Control::Close(code) => return Ended::Closed(code),
                }
            }
            if let Err(error) = step {
                return Ended::Broken(error.close_code());
            }
        }
        match wire.read(&mut buf).await {
            Ok(0) => return Ended::Eof,
            Ok(n) => pending.extend_from_slice(buf.get(..n).unwrap_or_default()),
            Err(_) => return Ended::Broken(1006),
        }
    }
}

/// Pipe to wire: frames what the RTSP code writes, answers pings, pings.
async fn write_wire<W, P>(
    wire: &mut W,
    pipe: &mut P,
    role: Role,
    pongs: &mut watch::Receiver<Option<Vec<u8>>>,
    ping: Duration,
) where
    W: AsyncWrite + Unpin,
    P: AsyncRead + Unpin,
{
    let mut buf = vec![0u8; READ_BYTES];
    let mut tick = interval(ping.max(Duration::from_millis(1)));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.tick().await;
    let mut out = Vec::new();
    loop {
        out.clear();
        tokio::select! {
            read = pipe.read(&mut buf) => match read {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    let part = buf.get(..n).unwrap_or_default();
                    let mut unkeyed = false;
                    frame::write_data(&mut out, part, || key(role).unwrap_or_else(|| {
                        unkeyed = true;
                        None
                    }));
                    // No random source: nothing is written unmasked.
                    if unkeyed {
                        return;
                    }
                }
            },
            changed = pongs.changed() => {
                if changed.is_err() {
                    return;
                }
                let payload = pongs.borrow_and_update().clone().unwrap_or_default();
                let Some(key) = key(role) else { return };
                frame::write_frame(&mut out, Opcode::Pong, true, &payload, key);
            }
            _ = tick.tick() => {
                let Some(key) = key(role) else { return };
                frame::write_frame(&mut out, Opcode::Ping, true, &[], key);
            }
        }
        if wire.write_all(&out).await.is_err() || wire.flush().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
#[path = "pump_tests.rs"]
mod tests;
