//! A connection with the clocks of the listener on it: idle, request head,
//! and the two-step close (`linger.rs`); and what a request is told of it.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::extract::{ConnectInfo, Request};
use axum::middleware::Next;
use axum::response::Response;
use oxrtc_core::{CancellationToken, SilentEntry};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

use crate::linger::{self, Held};
use crate::listener::{Bounded, ServeLimits};

/// The peer of a connection accepted by [`serve`], as `ConnectInfo<PeerAddr>`,
/// and where the connection's request in flight is.
#[derive(Debug, Clone)]
pub(crate) struct PeerAddr {
    /// The address the requests of the connection are counted under: the
    /// socket's peer, or the client a trusted proxy names (`forwarded.rs`);
    /// none for a Unix socket's.
    pub(crate) addr: Option<SocketAddr>,
    /// The socket's own peer: what a proxy is, whatever it says.
    pub(crate) socket: Option<SocketAddr>,
    progress: Arc<Progress>,
    /// Whether the connection is TLS: the cookie of a login is `Secure`.
    pub(crate) tls: bool,
}

impl PeerAddr {
    /// The connection is now a WebSocket: its bytes are frames, which no
    /// request-head clock times.
    pub(crate) fn upgraded(&self) {
        self.progress.upgraded.store(true, Ordering::Release);
    }

    /// The same connection, its requests counted under `addr`.
    pub(crate) fn counted_as(&self, addr: SocketAddr) -> Self {
        Self { addr: Some(addr), ..self.clone() }
    }
}

/// A connection the listener tracks: its request in flight, and whether it is
/// TLS.
pub(crate) trait Tracked {
    /// Whether the bytes are TLS.
    const TLS: bool;
    /// Where the connection's request in flight is.
    fn progress(&self) -> Arc<Progress>;
}

impl PeerAddr {
    /// The peer of a connection `io` accepted from `addr`.
    fn of<T: Tracked>(io: &T, addr: Option<SocketAddr>) -> Self {
        Self { addr, socket: addr, progress: io.progress(), tls: T::TLS }
    }
}

// One impl a listener type (not one for every listener): axum's own impl for
// its `TapIo` would overlap a generic one.
impl<L: crate::listener::Source> axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, Bounded<L>>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, Bounded<L>>) -> Self {
        Self::of(stream.io(), *stream.remote_addr())
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, crate::tls_io::Secured>> for PeerAddr {
    fn connect_info(stream: axum::serve::IncomingStream<'_, crate::tls_io::Secured>) -> Self {
        Self::of(stream.io(), *stream.remote_addr())
    }
}

/// What the router has done with a connection's request in flight, which the
/// connection's reads and writes cannot see themselves.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    /// The router has the request: its head is complete.
    served: AtomicBool,
    /// The router has its answer: what is written now is the answer, not an
    /// interim `100 Continue`.
    answered: AtomicBool,
    /// The connection was handed to a WebSocket (`/api/ws`): it carries no
    /// more requests.
    upgraded: AtomicBool,
}

/// The first layer a request meets: hyper calls the router once a request's
/// head is complete, which stops that request's head clock; the answer the
/// router returns is what hyper writes next.
pub(crate) async fn track(request: Request, next: Next) -> Response {
    let progress = request.extensions().get::<ConnectInfo<PeerAddr>>().map(|ConnectInfo(peer)| peer.progress.clone());
    if let Some(progress) = &progress {
        progress.served.store(true, Ordering::Release);
    }
    let response = next.run(request).await;
    if let Some(progress) = progress {
        progress.answered.store(true, Ordering::Release);
    }
    response
}

/// Where a connection is between two requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Nothing read since the last answer.
    Idle,
    /// A request's first bytes read, its head not yet complete: the head
    /// clock runs.
    Head,
    /// The router has the request; its routes' deadlines bound the rest.
    Served,
}

/// A connection, failing its reads once it has been idle for the timeout, or
/// once a request's head has taken longer than [`ServeLimits::head_timeout`]
/// to arrive. Dropped, it hands its socket and its slots to `linger.rs`, which
/// closes it in two steps.
pub(crate) struct Counted<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> {
    /// The socket and its slots: there until the drop.
    held: Option<Held<S>>,
    linger: Duration,
    cancel: CancellationToken,
    idle: Pin<Box<Sleep>>,
    idle_timeout: Duration,
    head: Pin<Box<Sleep>>,
    head_timeout: Duration,
    phase: Phase,
    /// Set by [`track`] for the request in flight.
    progress: Arc<Progress>,
    /// Silent until the first byte: a full listener may let it go.
    silent: SilentEntry,
    /// Fires when the listener lets this silent connection go.
    evicted: Pin<Box<oxrtc_core::silent::Evicted>>,
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Drop for Counted<S> {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            // A connection that never sent a byte has no answer to protect
            // (the linger below keeps a peer from losing one): its slots go
            // back at once, which a listener that is full needs.
            if self.silent.is_silent() {
                return;
            }
            linger::close(held, self.linger, self.cancel.clone());
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Counted<S> {
    /// A connection on `held`, timed by these bounds.
    pub(crate) fn new(held: Held<S>, limits: &ServeLimits, cancel: CancellationToken, silent: SilentEntry) -> Self {
        Self {
            held: Some(held),
            linger: limits.linger,
            cancel,
            // Until its first byte a connection has the shorter time.
            idle: Box::pin(tokio::time::sleep(limits.first_byte_timeout.min(limits.idle_timeout))),
            evicted: Box::pin(silent.evicted_owned()),
            silent,
            idle_timeout: limits.idle_timeout,
            head: Box::pin(tokio::time::sleep(limits.head_timeout)),
            head_timeout: limits.head_timeout,
            phase: Phase::Idle,
            progress: Arc::new(Progress::default()),
        }
    }

    /// Polls the socket through `poll`.
    fn socket<T>(&mut self, poll: impl FnOnce(Pin<&mut S>) -> Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        match self.held.as_mut() {
            Some(held) => poll(Pin::new(&mut held.stream)),
            None => Poll::Ready(Err(io::Error::new(io::ErrorKind::NotConnected, "connection closed"))),
        }
    }

    fn active(&mut self) {
        self.idle.as_mut().reset(Instant::now() + self.idle_timeout);
    }

    fn expired(&mut self, cx: &mut Context<'_>) -> bool {
        self.idle.as_mut().poll(cx).is_ready()
    }

    /// Bytes read: the first ones after an answer start a request's head
    /// clock.
    fn read_some(&mut self) {
        self.silent.spoke();
        self.active();
        if self.phase == Phase::Idle && !self.progress.upgraded.load(Ordering::Acquire) {
            self.phase = Phase::Head;
            self.progress.served.store(false, Ordering::Release);
            self.progress.answered.store(false, Ordering::Release);
            self.head.as_mut().reset(Instant::now() + self.head_timeout);
        }
    }

    /// Whether the request in progress has taken too long to show its head.
    fn head_too_slow(&mut self, cx: &mut Context<'_>) -> bool {
        if self.phase != Phase::Head {
            return false;
        }
        if self.progress.served.load(Ordering::Acquire) {
            self.phase = Phase::Served;
            return false;
        }
        self.head.as_mut().poll(cx).is_ready()
    }

    /// A write's outcome: progress keeps the connection alive; a peer that
    /// stops reading (the write stays pending) is cut once idle for the
    /// timeout, like one that stops writing.
    fn wrote(&mut self, result: Poll<io::Result<usize>>, cx: &mut Context<'_>) -> Poll<io::Result<usize>> {
        match result {
            Poll::Ready(Ok(n)) if n > 0 => {
                self.active();
                // An answer: what is read next is another request. A
                // `100 Continue` is written before the router answers, and
                // what follows it is the same request's body.
                if self.progress.answered.load(Ordering::Acquire) {
                    self.phase = Phase::Idle;
                }
                Poll::Ready(Ok(n))
            }
            Poll::Pending if self.expired(cx) => Poll::Ready(Err(idle_error())),
            other => other,
        }
    }
}

fn idle_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "idle connection")
}

fn evicted_error() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "silent connection let go for a newcomer")
}

fn head_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "request head too slow")
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> AsyncRead for Counted<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        match this.socket(|stream| stream.poll_read(cx, buf)) {
            Poll::Ready(result) => {
                if buf.filled().len() > before {
                    this.read_some();
                }
                Poll::Ready(result)
            }
            Poll::Pending if this.silent.is_silent() && this.evicted.as_mut().poll(cx).is_ready() => {
                Poll::Ready(Err(evicted_error()))
            }
            Poll::Pending if this.head_too_slow(cx) => Poll::Ready(Err(head_error())),
            Poll::Pending if this.expired(cx) => Poll::Ready(Err(idle_error())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> AsyncWrite for Counted<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = this.socket(|stream| stream.poll_write(cx, buf));
        this.wrote(result, cx)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.socket(|stream| stream.poll_flush(cx)) {
            Poll::Pending if this.expired(cx) => Poll::Ready(Err(idle_error())),
            other => other,
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().socket(|stream| stream.poll_shutdown(cx))
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = this.socket(|stream| stream.poll_write_vectored(cx, bufs));
        this.wrote(result, cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.held.as_ref().is_some_and(|held| held.stream.is_write_vectored())
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Tracked for Counted<S> {
    const TLS: bool = false;

    fn progress(&self) -> Arc<Progress> {
        self.progress.clone()
    }
}
