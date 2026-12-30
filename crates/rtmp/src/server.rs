//! The RTMP listener (SRV3, D243): the only part of this crate that opens a
//! socket or looks at a clock.
//!
//! Shaped like the RTSP server's: [`RtmpServer::bind`], then
//! [`RtmpServer::run`] until the token fires. Everything a peer can hold is
//! bounded before it says anything: connections in all and per address (an
//! IPv6 `/64` is one address), one deadline for the whole handshake, a second
//! one to reach `publish` or `play`, one on every write, and the partial
//! messages it can leave unfinished. go2rtc 1.9.15 bounds none of these;
//! MediaMTX 1.21.3 bounds the time (10 s) and not the number.
//!
//! What a connection does after `publish` or `play` is not served yet: both
//! are refused by name.

mod conn;
mod redact;
mod registry;
mod stats;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{CancellationToken, PerIpLimit, PerIpPermit, Refusals, SilentLedger};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_util::task::TaskTracker;

pub use registry::{ConnInfo, ConnRegistry, ConnState};
pub use stats::{Counter, RtmpStats};

/// Connections held at once, every address together.
pub const DEFAULT_MAX_CONNECTIONS: usize = 256;

/// Connections one address may hold.
pub const DEFAULT_MAX_CONNECTIONS_PER_IP: usize = 128;

/// The whole handshake, from the accept.
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// From the handshake to a `publish` or a `play` (MediaMTX's `readTimeout`).
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// One write to a peer that does not read (MediaMTX's `writeTimeout`).
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest message: a frame of the core's default bound and its tag header.
pub const DEFAULT_MAX_MESSAGE: usize = 8 * 1024 * 1024 + 1024;

/// The longest message a connection that has not started publishing may send:
/// commands, and nothing else, come before that.
pub const SETUP_MAX_MESSAGE: usize = 64 * 1024;

const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// A connection that has not finished its handshake can be let go for a client
/// that waits once it is this old, when the server is full.
const SILENT_MIN_AGE: Duration = Duration::from_secs(1);

/// How long that client waits for the place.
const EVICTION_WAIT: Duration = Duration::from_secs(1);

/// What the listener does, with its bounds (the `rtmp:` section).
#[derive(Debug, Clone)]
pub struct RtmpServerConfig {
    /// Where it listens.
    pub listen: SocketAddr,
    /// Connections held at once; one more is closed.
    pub max_connections: usize,
    /// Connections one address may hold.
    pub max_connections_per_ip: usize,
    /// The whole handshake, however slowly its bytes come.
    pub handshake_timeout: Duration,
    /// From the handshake to a `publish` or a `play`.
    pub read_timeout: Duration,
    /// One write.
    pub write_timeout: Duration,
    /// The longest message of a publisher.
    pub max_message: usize,
    /// A player's queue, in bytes (`None`: the live class's). Read once
    /// playing is served.
    pub queue_max_bytes: Option<usize>,
    /// A player's queue, in time. Read once playing is served.
    pub queue_max_age: Option<Duration>,
    /// Whether a `publish` to a name nobody configured makes the stream. Read
    /// once publishing is served.
    pub create_streams: bool,
    /// Whether a second publisher takes the first one's place. Read once
    /// publishing is served.
    pub override_publisher: bool,
}

impl Default for RtmpServerConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 1935)),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_connections_per_ip: DEFAULT_MAX_CONNECTIONS_PER_IP,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            max_message: DEFAULT_MAX_MESSAGE,
            queue_max_bytes: None,
            queue_max_age: None,
            create_streams: false,
            override_publisher: true,
        }
    }
}

/// What the accept loop and the connections share.
#[derive(Debug)]
struct Shared {
    config: RtmpServerConfig,
    registry: ConnRegistry,
    stats: RtmpStats,
    /// Handshakes that failed, warned about once per interval.
    failed: Refusals,
    /// `publish` and `play` turned down, warned about once per interval.
    unserved: Refusals,
}

/// The bounds of the accept loop.
struct Limits {
    total: Arc<Semaphore>,
    per_ip: PerIpLimit,
    full: Refusals,
    silent: SilentLedger,
}

/// A bound RTMP listener.
#[derive(Debug)]
pub struct RtmpServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    shared: Arc<Shared>,
}

impl RtmpServer {
    /// Binds `config.listen`.
    ///
    /// # Errors
    ///
    /// The address cannot be bound.
    pub async fn bind(config: RtmpServerConfig) -> std::io::Result<Self> {
        let listener = TcpListener::bind(config.listen).await?;
        let local_addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            config,
            registry: ConnRegistry::default(),
            stats: RtmpStats::default(),
            failed: Refusals::new(),
            unserved: Refusals::new(),
        });
        Ok(Self { listener, local_addr, shared })
    }

    /// The address it listens on.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The connections held now.
    #[must_use]
    pub fn registry(&self) -> ConnRegistry {
        self.shared.registry.clone()
    }

    /// What has happened since the start.
    #[must_use]
    pub fn stats(&self) -> RtmpStats {
        self.shared.stats.clone()
    }

    /// Accepts until `cancel` fires, then gives the connections two seconds to
    /// end.
    pub async fn run(self, cancel: CancellationToken) {
        let Self { listener, shared, .. } = self;
        let limits = Limits {
            total: Arc::new(Semaphore::new(shared.config.max_connections.min(Semaphore::MAX_PERMITS))),
            per_ip: PerIpLimit::new(shared.config.max_connections_per_ip),
            full: Refusals::new(),
            silent: SilentLedger::new(SILENT_MIN_AGE),
        };
        let tracker = TaskTracker::new();
        accept_loop(listener, &shared, &limits, &cancel, &tracker).await;
        tracker.close();
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, tracker.wait()).await;
    }
}

async fn accept_loop(
    listener: TcpListener,
    shared: &Arc<Shared>,
    limits: &Limits,
    cancel: &CancellationToken,
    tracker: &TaskTracker,
) {
    loop {
        let accepted = tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let (socket, peer) = match accepted {
            Ok(pair) => pair,
            Err(error) => {
                // A reset before the accept or a shortage of descriptors must
                // not stop the listener.
                tracing::warn!(%error, "rtmp: accept failed");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let Some(permits) = admit(shared, limits, peer).await else { continue };
        spawn(socket, peer, permits, shared, limits, cancel, tracker);
    }
}

/// A place for a connection of `peer`, or `None` for one that is turned away.
async fn admit(
    shared: &Shared,
    limits: &Limits,
    peer: SocketAddr,
) -> Option<(tokio::sync::OwnedSemaphorePermit, PerIpPermit)> {
    let total = match limits.total.clone().try_acquire_owned() {
        Ok(permit) => Some(permit),
        // Full: a connection still in its handshake after a second gives its
        // place to this one.
        Err(_) if limits.silent.evict_oldest() => {
            tokio::time::timeout(EVICTION_WAIT, limits.total.clone().acquire_owned()).await.ok().and_then(Result::ok)
        }
        Err(_) => None,
    };
    let Some(total) = total else {
        shared.stats.add(Counter::RefusedFull, 1);
        if let Some(refused) = limits.full.refused() {
            tracing::warn!(
                %peer,
                limit = shared.config.max_connections,
                refused,
                "rtmp: connection limit reached, closing"
            );
        }
        return None;
    };
    let Some(address) = limits.per_ip.try_acquire(peer.ip()) else {
        shared.stats.add(Counter::RefusedPerAddress, 1);
        if let Some(refused) = limits.per_ip.refused() {
            tracing::warn!(
                %peer,
                limit = limits.per_ip.max_per_ip(),
                refused,
                "rtmp: per-address connection limit reached, closing"
            );
        }
        return None;
    };
    Some((total, address))
}

fn spawn(
    socket: TcpStream,
    peer: SocketAddr,
    permits: (tokio::sync::OwnedSemaphorePermit, PerIpPermit),
    shared: &Arc<Shared>,
    limits: &Limits,
    cancel: &CancellationToken,
    tracker: &TaskTracker,
) {
    let _ = socket.set_nodelay(true);
    let silent = limits.silent.enter();
    let token = cancel.child_token();
    let Some(registration) = shared.registry.register(peer, token.clone()) else {
        // The system gave no random bytes for the id.
        return;
    };
    shared.stats.add(Counter::Accepted, 1);
    let shared = shared.clone();
    // Counted by kind in `GET /api/stack`: no address in its label.
    tracker.spawn(oxrtc_core::tasks::track("session", "rtmp connection", async move {
        let cause = tokio::select! {
            biased;
            () = token.cancelled() => None,
            cause = conn::serve(socket, peer, &registration, &shared, silent) => Some(cause),
        };
        // Cancelled by a kick or by the listener's own end.
        let cause = cause.unwrap_or(if registration.kicked() { Counter::Kicked } else { Counter::Shutdown });
        shared.stats.add(cause, 1);
        drop(registration);
        drop(permits);
    }));
}
