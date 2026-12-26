//! The HTTP tunnel (QuickTime's) run over its two connections, as
//! [`pump`](crate::pump) runs the WebSocket one: one end of an in-memory pipe
//! for the RTSP code, one task for the wire.
//!
//! The client reads the server's bytes as they are from the `GET`'s answer and
//! writes its own, each write encoded on its own in base64, into the `POST`'s
//! body ([`client`]). The server does the opposite ([`server`]). The base64 is
//! decoded as it arrives, with a state of three bytes at most.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};

use crate::base64_stream::Base64Stream;
use crate::pump::PIPE_BYTES;
use crate::quicktime;

/// One read of the wire or of the pipe.
const READ_BYTES: usize = 16 * 1024;

/// The client's end: `down` is the `GET`'s connection read past its answer's
/// head (`leftover` is what was read beyond it), `up` the `POST`'s connection,
/// whose head has been written. Must be called inside a Tokio runtime.
pub fn client<D, U>(down: D, leftover: Vec<u8>, up: U) -> DuplexStream
where
    D: AsyncRead + Unpin + Send + 'static,
    U: AsyncWrite + Unpin + Send + 'static,
{
    let (mine, theirs) = tokio::io::duplex(PIPE_BYTES);
    tokio::spawn(async move {
        let (mut from_pipe, mut to_pipe) = tokio::io::split(theirs);
        let reading = async {
            let mut down = down;
            if !leftover.is_empty() && to_pipe.write_all(&leftover).await.is_err() {
                return;
            }
            copy(&mut down, &mut to_pipe).await;
        };
        let writing = async {
            let mut up = up;
            let mut buf = vec![0u8; READ_BYTES];
            let mut out = Vec::new();
            loop {
                match from_pipe.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        out.clear();
                        quicktime::write_body(&mut out, buf.get(..n).unwrap_or_default());
                        if up.write_all(&out).await.is_err() || up.flush().await.is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = up.shutdown().await;
        };
        tokio::select! { () = reading => {}, () = writing => {} }
        let _ = to_pipe.shutdown().await;
    });
    mine
}

/// The server's end: `down` is the `GET`'s connection, whose answer has been
/// written, `up` the `POST`'s connection read past its head (`leftover` is what
/// was read beyond it). Must be called inside a Tokio runtime.
pub fn server<D, U>(down: D, up: U, leftover: Vec<u8>) -> DuplexStream
where
    D: AsyncWrite + Unpin + Send + 'static,
    U: AsyncRead + Unpin + Send + 'static,
{
    let (mine, theirs) = tokio::io::duplex(PIPE_BYTES);
    tokio::spawn(async move {
        let (mut from_pipe, mut to_pipe) = tokio::io::split(theirs);
        let reading = async {
            let mut up = up;
            let mut decoder = Base64Stream::new();
            let mut buf = vec![0u8; READ_BYTES];
            let mut pending = leftover;
            let mut plain = Vec::new();
            loop {
                if !pending.is_empty() {
                    plain.clear();
                    let step = decoder.decode(&pending, &mut plain);
                    pending.clear();
                    if !plain.is_empty() && to_pipe.write_all(&plain).await.is_err() {
                        return;
                    }
                    if step.is_err() {
                        return;
                    }
                }
                match up.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => pending.extend_from_slice(buf.get(..n).unwrap_or_default()),
                }
            }
        };
        let writing = async {
            let mut down = down;
            copy(&mut from_pipe, &mut down).await;
            let _ = down.shutdown().await;
        };
        tokio::select! { () = reading => {}, () = writing => {} }
        let _ = to_pipe.shutdown().await;
    });
    mine
}

/// Copies until either end ends.
async fn copy<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(from: &mut R, to: &mut W) {
    let mut buf = vec![0u8; READ_BYTES];
    loop {
        match from.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if to.write_all(buf.get(..n).unwrap_or_default()).await.is_err() || to.flush().await.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "pump_http_tests.rs"]
mod tests;
