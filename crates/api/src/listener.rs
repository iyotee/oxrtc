//! Serving the router with a bounded number of open connections.

use std::future::{Future, IntoFuture};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use oxrtc_core::{CancellationToken, PerIpLimit, Refusals, SilentLedger};
use oxrtc_net::TrustedProxies;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::counted::{Counted, PeerAddr, Tracked};
use crate::linger::{Held, LINGER_TIMEOUT};

/// Most connections [`serve`] keeps open at once; further clients wait in the
/// kernel's accept queue until one closes (reaching it is logged, at most once
/// per [`oxrtc_core::refusals::REPORT_EVERY`]).
pub const MAX_CONNECTIONS: usize = 256;

/// Most connections one peer address keeps open at once (an IPv6 peer counts
/// for its `/64`; loopback is not exempt): half of [`MAX_CONNECTIONS`], so that
/// one address never takes every slot. A connection beyond it is closed as
/// soon as it is accepted.
pub const MAX_CONNECTIONS_PER_IP: usize = 128;

/// A connection that neither reads nor writes for this long is closed. Longer
/// than the slowest request deadline, so that a waiting request is never cut;
/// short enough that idle or trickling clients cannot hold every slot.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(75);

/// A connection must send its first byte within this long of being accepted: a
/// client that connects and says nothing (a flood of them, X01) holds a slot
/// and a socket for nothing, and go2rtc lets such a connection go after about
/// five seconds. After its first byte the connection has [`IDLE_TIMEOUT`] and
/// each request its [`HEAD_TIMEOUT`].
pub const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(5);

/// How old a silent connection is before a listener that is full lets it go
/// for a client waiting to be accepted ([`oxrtc_core::SilentLedger`]).
pub const SILENT_MIN_AGE: Duration = Duration::from_secs(1);

/// How often a listener that is full asks to let the oldest silent connection go.
const EVICT_EVERY: Duration = Duration::from_millis(250);

/// A request's head (request line and headers) must arrive within this long
/// of its first byte. The idle timeout restarts at every byte, so without it
/// a peer trickling headers holds its connection for as long as hyper's
/// header buffer lasts (hundreds of KiB); the body and the answer are under
/// the routes' own deadlines ([`crate::QUICK_TIMEOUT`], [`crate::SLOW_TIMEOUT`]).
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// A TLS handshake must finish within this long of the connection's first
/// byte: a handshake is a few round trips, and a peer that starts one and
/// stalls holds its connection slot (and the memory of the handshake) for no
/// more than this.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Once cancelled, [`serve`] lets requests in flight finish for this long at
/// most: a preload waits up to 30 s and a WebRTC answer up to 60 s, while the
/// process must stop within 5 s of `SIGTERM` (docs/COMPATIBILITY.md).
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// The bounds of [`serve_with_limits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServeLimits {
    /// Most connections open at once (at least 1).
    pub max_connections: usize,
    /// Most connections one peer address keeps open at once (at least 1).
    pub max_connections_per_ip: usize,
    /// A connection idle for this long is closed.
    pub idle_timeout: Duration,
    /// A connection that has sent nothing for this long is closed
    /// ([`FIRST_BYTE_TIMEOUT`]).
    pub first_byte_timeout: Duration,
    /// How old a silent connection is before a full listener lets it go for a
    /// newcomer ([`SILENT_MIN_AGE`]).
    pub silent_min_age: Duration,
    /// A request whose head takes longer than this to arrive closes its
    /// connection.
    pub head_timeout: Duration,
    /// Once cancelled, how long requests in flight may still finish before
    /// [`serve_with_limits`] returns anyway.
    pub shutdown_grace: Duration,
    /// How long a connection the API is done with is still read, so that its
    /// answer is not lost to a reset, before its socket is closed
    /// ([`LINGER_TIMEOUT`], `linger.rs`).
    pub linger: Duration,
    /// A TLS handshake that takes longer than this from the connection's
    /// first byte closes it (`api.tls_listen`; [`HANDSHAKE_TIMEOUT`]).
    pub handshake_timeout: Duration,
}

impl Default for ServeLimits {
    fn default() -> Self {
        Self {
            max_connections: MAX_CONNECTIONS,
            max_connections_per_ip: MAX_CONNECTIONS_PER_IP,
            idle_timeout: IDLE_TIMEOUT,
            first_byte_timeout: FIRST_BYTE_TIMEOUT,
            silent_min_age: SILENT_MIN_AGE,
            head_timeout: HEAD_TIMEOUT,
            shutdown_grace: SHUTDOWN_GRACE,
            linger: LINGER_TIMEOUT,
            handshake_timeout: HANDSHAKE_TIMEOUT,
        }
    }
}

/// Pause after a failed `accept` (out of file descriptors, typically).
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// Where connections come from: a TCP listener, or a Unix socket's.
pub(crate) trait Source: Send + 'static {
    /// What a client's connection is.
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;

    /// The next connection, and its peer's address (none for a Unix socket).
    fn accept(&self) -> impl Future<Output = io::Result<(Self::Stream, Option<SocketAddr>)>> + Send;

    /// Where it listens.
    fn local_addr(&self) -> io::Result<Option<SocketAddr>>;
}

impl Source for TcpListener {
    type Stream = TcpStream;

    async fn accept(&self) -> io::Result<(TcpStream, Option<SocketAddr>)> {
        let (stream, addr) = TcpListener::accept(self).await?;
        let _ = stream.set_nodelay(true);
        Ok((stream, Some(addr)))
    }

    fn local_addr(&self) -> io::Result<Option<SocketAddr>> {
        TcpListener::local_addr(self).map(Some)
    }
}

#[cfg(unix)]
impl Source for tokio::net::UnixListener {
    type Stream = tokio::net::UnixStream;

    async fn accept(&self) -> io::Result<(tokio::net::UnixStream, Option<SocketAddr>)> {
        let (stream, _) = tokio::net::UnixListener::accept(self).await?;
        Ok((stream, None))
    }

    fn local_addr(&self) -> io::Result<Option<SocketAddr>> {
        Ok(None)
    }
}

/// A listener that hands a connection on only once it holds a free permit
/// (one connection at most waits for it, the others wait in the kernel's
/// queue; a full listener lets its oldest silent connection go meanwhile), and
/// keeps a connection only if its peer address is under its own bound (a trusted
/// proxy's is counted in the total alone: every client behind it has this
/// address, and the routes' own per-address bounds count them by theirs).
pub(crate) struct Bounded<L: Source> {
    inner: L,
    permits: Arc<Semaphore>,
    /// The bound `permits` holds, for the log.
    max: usize,
    /// Times every permit was taken, reported once per interval.
    full: Refusals,
    per_ip: PerIpLimit,
    /// The peers the per-address bound does not count.
    exempt: TrustedProxies,
    limits: ServeLimits,
    /// The connections that have sent nothing yet: a full listener lets the
    /// oldest go for a client that is waiting.
    silent: SilentLedger,
    /// Fires when the server stops: no closed connection lingers past it.
    cancel: CancellationToken,
}

impl<L: Source> Bounded<L> {
    pub(crate) fn new(inner: L, limits: ServeLimits, exempt: TrustedProxies, cancel: CancellationToken) -> Self {
        Self {
            inner,
            // A configured total (`api.max_connections`) above what a
            // semaphore holds is the most it holds, never a panic.
            permits: Arc::new(Semaphore::new(limits.max_connections.clamp(1, Semaphore::MAX_PERMITS))),
            max: limits.max_connections.clamp(1, Semaphore::MAX_PERMITS),
            full: Refusals::new(),
            per_ip: PerIpLimit::new(limits.max_connections_per_ip),
            exempt,
            silent: SilentLedger::new(limits.silent_min_age),
            limits,
            cancel,
        }
    }
}

impl<L: Source> axum::serve::Listener for Bounded<L> {
    type Io = Counted<L::Stream>;
    type Addr = Option<SocketAddr>;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (stream, addr) = match self.inner.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    tracing::warn!("api: accept failed: {error}");
                    tokio::time::sleep(ACCEPT_RETRY).await;
                    continue;
                }
            };
            let address = match addr {
                Some(addr) if !self.exempt.contains(addr.ip()) => {
                    let Some(address) = self.per_ip.try_acquire(addr.ip()) else {
                        if let Some(refused) = self.per_ip.refused() {
                            tracing::warn!(
                                peer = %addr,
                                limit = self.per_ip.max_per_ip(),
                                refused,
                                "api: per-address connection limit reached, closing"
                            );
                        }
                        drop(stream);
                        continue;
                    };
                    Some(address)
                }
                _ => None,
            };
            let permit = match self.permits.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    // Nothing is refused: a client over the total waits here, and the ones
                    // behind it in the accept queue. Said like the refusals, so that a
                    // saturated API is seen in the log without one line per connection.
                    if let Some(reached) = self.full.refused() {
                        tracing::warn!(
                            limit = self.max,
                            reached,
                            "api: connection limit reached, new connections wait"
                        );
                    }
                    // A client is waiting, so the oldest connection that has said nothing (and is
                    // a second old) is let go for it, and again every EVICT_EVERY while it waits:
                    // a flood of silent connections does not lock the clients that speak out of
                    // the listener (X01).
                    let permits = self.permits.clone();
                    let acquire = permits.acquire_owned();
                    tokio::pin!(acquire);
                    self.silent.evict_oldest();
                    loop {
                        tokio::select! {
                            biased;
                            permit = &mut acquire => {
                                let Ok(permit) = permit else {
                                    // The semaphore is never closed.
                                    return std::future::pending().await;
                                };
                                break permit;
                            }
                            () = tokio::time::sleep(EVICT_EVERY) => {
                                self.silent.evict_oldest();
                            }
                        }
                    }
                }
            };
            let held = Held { stream, address, permit };
            let silent = self.silent.enter();
            return (Counted::new(held, &self.limits, self.cancel.clone(), silent), addr);
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// Serves `router` on `listener` until `cancel` fires, with at most
/// [`MAX_CONNECTIONS`] connections open ([`MAX_CONNECTIONS_PER_IP`] per peer
/// address), each closed after [`IDLE_TIMEOUT`] of silence or when a request's
/// head takes more than [`HEAD_TIMEOUT`], in two steps ([`LINGER_TIMEOUT`]);
/// returns at most [`SHUTDOWN_GRACE`] after `cancel`.
pub async fn serve(listener: TcpListener, router: Router, cancel: CancellationToken) -> io::Result<()> {
    serve_with_limits(listener, router, cancel, ServeLimits::default()).await
}

/// [`serve`] with other bounds.
pub async fn serve_with_limits(
    listener: TcpListener,
    router: Router,
    cancel: CancellationToken,
    limits: ServeLimits,
) -> io::Result<()> {
    crate::edge::serve_on(crate::edge::Binding::Tcp(listener), router, cancel, limits, crate::edge::Edge::default())
        .await
}

/// Serves `router` on a listener of any kind, bounded.
pub(crate) async fn run<L>(
    listener: L,
    router: Router,
    cancel: CancellationToken,
    limits: ServeLimits,
) -> io::Result<()>
where
    L: axum::serve::Listener<Addr = Option<SocketAddr>>,
    L::Io: Tracked,
    PeerAddr: for<'a> axum::extract::connect_info::Connected<axum::serve::IncomingStream<'a, L>>,
{
    let router = router
        .layer(axum::middleware::from_fn(crate::counted::track))
        .layer(axum::Extension(crate::ws::Shutdown(cancel.clone())));
    let service = router.into_make_service_with_connect_info::<crate::counted::PeerAddr>();
    let stop = cancel.clone();
    let server = axum::serve(listener, service).with_graceful_shutdown(async move { stop.cancelled().await });
    let grace = limits.shutdown_grace;
    tokio::select! {
        result = server.into_future() => result,
        () = async move {
            cancel.cancelled().await;
            tokio::time::sleep(grace).await;
        } => {
            tracing::warn!("api: requests still in flight {grace:?} after shutdown; not waiting for them");
            Ok(())
        }
    }
}
