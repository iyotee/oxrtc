//! A connection that speaks TLS: the handshake is made by whoever reads or
//! writes first, so that a client that stalls in it holds its own connection
//! and nobody else's (the listener's `accept` is never held up), and is cut
//! after [`crate::HANDSHAKE_TIMEOUT`].

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::serve::Listener;
use oxrtc_core::Refusals;
use oxrtc_net::{Accept, ServerStream, TlsAcceptor};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Sleep;

use crate::counted::{Counted, Progress, Tracked};
use crate::listener::Bounded;
use crate::tls_sniff::{PLAIN_HTTP_ANSWER, Rewind, SNIFF_BYTES, Verdict, classify};

type Raw = Counted<TcpStream>;
/// The connection the handshake reads: the bytes the sniff took, then the rest.
type Inner = Rewind<Raw>;

enum State {
    /// The first bytes, which tell TLS from a plain HTTP request.
    Sniff {
        raw: Option<Raw>,
        seen: Vec<u8>,
    },
    /// A plain HTTP request on the HTTPS port: the `400` that says so, then the end.
    Refuse {
        raw: Raw,
        written: usize,
    },
    /// The client's hello and the rest of the handshake.
    Handshake(Box<Accept<Inner>>),
    Ready(Box<ServerStream<Inner>>),
    /// The handshake failed or timed out: nothing is read or written.
    Failed,
}

/// A TLS connection, or the handshake of one.
pub(crate) struct TlsIo {
    state: State,
    acceptor: TlsAcceptor,
    deadline: Pin<Box<Sleep>>,
    progress: Arc<Progress>,
    /// Handshakes failed, warned about once per interval.
    failures: Arc<Refusals>,
    peer: Option<SocketAddr>,
}

impl TlsIo {
    fn new(
        inner: Raw,
        acceptor: &TlsAcceptor,
        handshake: Duration,
        failures: Arc<Refusals>,
        peer: Option<SocketAddr>,
    ) -> Self {
        let progress = inner.progress();
        Self {
            state: State::Sniff { raw: Some(inner), seen: Vec::with_capacity(SNIFF_BYTES) },
            acceptor: acceptor.clone(),
            deadline: Box::pin(tokio::time::sleep(handshake)),
            progress,
            failures,
            peer,
        }
    }

    fn failed(&mut self, error: &io::Error) {
        self.state = State::Failed;
        tracing::debug!(peer = ?self.peer, "api: TLS handshake failed: {error}");
        if let Some(failed) = self.failures.refused() {
            tracing::warn!(
                failed,
                "api: TLS handshakes are failing (a client that does not speak TLS, or does not trust the certificate): {error}"
            );
        }
    }

    /// The connection has run out of time: the handshake is cut.
    fn too_slow(&mut self, cx: &mut Context<'_>) -> Option<io::Error> {
        if self.deadline.as_mut().poll(cx).is_ready() {
            let error = io::Error::new(io::ErrorKind::TimedOut, "TLS handshake too slow");
            self.failed(&error);
            return Some(error);
        }
        None
    }

    /// Drives the sniff, the handshake and the refusal until the connection is
    /// ready or has failed.
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            match &mut self.state {
                State::Ready(_) => return Poll::Ready(Ok(())),
                State::Failed => {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "TLS handshake failed")));
                }
                State::Sniff { raw, seen } => {
                    let Some(socket) = raw.as_mut() else {
                        self.state = State::Failed;
                        continue;
                    };
                    let mut chunk = [0u8; SNIFF_BYTES];
                    let mut buf = ReadBuf::new(&mut chunk);
                    match Pin::new(socket).poll_read(cx, &mut buf) {
                        Poll::Ready(Ok(())) if buf.filled().is_empty() => {
                            let error = io::Error::new(io::ErrorKind::UnexpectedEof, "closed before the handshake");
                            self.failed(&error);
                            return Poll::Ready(Err(error));
                        }
                        Poll::Ready(Ok(())) => {
                            seen.extend_from_slice(buf.filled());
                            match classify(seen) {
                                Verdict::More => {}
                                verdict => {
                                    let (Some(socket), prefix) = (raw.take(), std::mem::take(seen)) else {
                                        self.state = State::Failed;
                                        continue;
                                    };
                                    self.state = if verdict == Verdict::Http {
                                        State::Refuse { raw: socket, written: 0 }
                                    } else {
                                        State::Handshake(Box::new(self.acceptor.accept(Rewind::new(prefix, socket))))
                                    };
                                }
                            }
                        }
                        Poll::Ready(Err(error)) => {
                            self.failed(&error);
                            return Poll::Ready(Err(error));
                        }
                        Poll::Pending => {
                            return match self.too_slow(cx) {
                                Some(error) => Poll::Ready(Err(error)),
                                None => Poll::Pending,
                            };
                        }
                    }
                }
                State::Refuse { raw, written } => {
                    let rest = PLAIN_HTTP_ANSWER.get(*written..).unwrap_or_default();
                    if rest.is_empty() {
                        let error =
                            io::Error::new(io::ErrorKind::InvalidData, "a plain HTTP request on the HTTPS port");
                        self.failed(&error);
                        return Poll::Ready(Err(error));
                    }
                    match Pin::new(raw).poll_write(cx, rest) {
                        Poll::Ready(Ok(n)) => *written += n,
                        Poll::Ready(Err(error)) => {
                            self.failed(&error);
                            return Poll::Ready(Err(error));
                        }
                        Poll::Pending => {
                            return match self.too_slow(cx) {
                                Some(error) => Poll::Ready(Err(error)),
                                None => Poll::Pending,
                            };
                        }
                    }
                }
                State::Handshake(accept) => match Pin::new(&mut **accept).poll(cx) {
                    Poll::Ready(Ok(stream)) => self.state = State::Ready(Box::new(stream)),
                    Poll::Ready(Err(error)) => {
                        self.failed(&error);
                        return Poll::Ready(Err(error));
                    }
                    Poll::Pending => {
                        return match self.too_slow(cx) {
                            Some(error) => Poll::Ready(Err(error)),
                            None => Poll::Pending,
                        };
                    }
                },
            }
        }
    }

    fn ready_stream(&mut self) -> io::Result<Pin<&mut ServerStream<Inner>>> {
        match &mut self.state {
            State::Ready(stream) => Ok(Pin::new(&mut **stream)),
            _ => Err(io::Error::new(io::ErrorKind::NotConnected, "TLS handshake not done")),
        }
    }
}

impl Tracked for TlsIo {
    const TLS: bool = true;

    fn progress(&self) -> Arc<Progress> {
        self.progress.clone()
    }
}

impl AsyncRead for TlsIo {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_ready(cx))?;
        this.ready_stream()?.poll_read(cx, buf)
    }
}

impl AsyncWrite for TlsIo {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        ready!(this.poll_ready(cx))?;
        this.ready_stream()?.poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_ready(cx))?;
        this.ready_stream()?.poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.state {
            // A handshake never done has nothing to close.
            State::Sniff { .. } | State::Refuse { .. } | State::Handshake(_) | State::Failed => Poll::Ready(Ok(())),
            State::Ready(_) => this.ready_stream()?.poll_shutdown(cx),
        }
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        ready!(this.poll_ready(cx))?;
        this.ready_stream()?.poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        match &self.state {
            State::Ready(stream) => stream.is_write_vectored(),
            _ => false,
        }
    }
}

/// A TCP listener whose connections speak TLS.
pub(crate) struct Secured {
    pub(crate) inner: Bounded<tokio::net::TcpListener>,
    pub(crate) acceptor: TlsAcceptor,
    pub(crate) handshake: Duration,
    pub(crate) failures: Arc<Refusals>,
}

impl axum::serve::Listener for Secured {
    type Io = TlsIo;
    type Addr = Option<SocketAddr>;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (io, addr) = self.inner.accept().await;
        (TlsIo::new(io, &self.acceptor, self.handshake, self.failures.clone(), addr), addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Listener::local_addr(&self.inner)
    }
}
