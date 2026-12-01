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

type Inner = Counted<TcpStream>;

enum State {
    /// The client's hello and the rest of the handshake.
    Handshake(Box<Accept<Inner>>),
    Ready(Box<ServerStream<Inner>>),
    /// The handshake failed or timed out: nothing is read or written.
    Failed,
}

/// A TLS connection, or the handshake of one.
pub(crate) struct TlsIo {
    state: State,
    deadline: Pin<Box<Sleep>>,
    progress: Arc<Progress>,
    /// Handshakes failed, warned about once per interval.
    failures: Arc<Refusals>,
    peer: Option<SocketAddr>,
}

impl TlsIo {
    fn new(
        inner: Inner,
        acceptor: &TlsAcceptor,
        handshake: Duration,
        failures: Arc<Refusals>,
        peer: Option<SocketAddr>,
    ) -> Self {
        let progress = inner.progress();
        Self {
            state: State::Handshake(Box::new(acceptor.accept(inner))),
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

    /// Drives the handshake until it is done.
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            match &mut self.state {
                State::Ready(_) => return Poll::Ready(Ok(())),
                State::Failed => {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "TLS handshake failed")));
                }
                State::Handshake(accept) => match Pin::new(&mut **accept).poll(cx) {
                    Poll::Ready(Ok(stream)) => self.state = State::Ready(Box::new(stream)),
                    Poll::Ready(Err(error)) => {
                        self.failed(&error);
                        return Poll::Ready(Err(error));
                    }
                    Poll::Pending => {
                        if self.deadline.as_mut().poll(cx).is_ready() {
                            let error = io::Error::new(io::ErrorKind::TimedOut, "TLS handshake too slow");
                            self.failed(&error);
                            return Poll::Ready(Err(error));
                        }
                        return Poll::Pending;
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
            State::Handshake(_) | State::Failed => Poll::Ready(Ok(())),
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
