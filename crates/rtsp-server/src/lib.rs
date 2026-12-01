//! The local RTSP relay of oxrtc.
//!
//! [`RtspServer`] serves the streams of a [`Hub`] to RTSP readers (FFmpeg,
//! OpenCV, a recorder) over RTP interleaved in the TCP connection, and accepts
//! publications (`ANNOUNCE`/`RECORD`) from oxrtc's own transcoders on
//! one-time path tokens handed out by [`Publishers::register`].
//!
//! Reading: `DESCRIBE rtsp://host:port/<stream>?<want>` subscribes to the stream
//! with the go2rtc query notation ([`oxrtc_core::Want::from_query`]), describes
//! the tracks of the subscription (video first), and `PLAY` packetizes every
//! frame to RTP (Motion JPEG as RFC 2435: `jpeg.rs`). UDP transports are answered `461 Unsupported Transport`, which
//! makes FFmpeg fall back to TCP.
//!
//! With [`RtspServerConfig::auth`] set, every reader authenticates (Digest or
//! Basic, `auth.rs`): the operator's credential, or the one each publication
//! token carries for the transcoder that holds it.
//!
//! Everything is bounded: the connection count (in all and per peer
//! address), the request size, the write queue of each reader (a slow reader
//! loses frames up to the next keyframe, it never makes memory grow), the time
//! between `DESCRIBE` and `PLAY`, the time a connection may stay silent, and
//! the time one request may take to arrive.
#![forbid(unsafe_code)]

mod auth;
mod conn;
mod framing;
mod huffman;
mod jpeg;
mod outbox;
mod pace;
mod packetize;
mod publish;
mod reader;
mod recode;
mod recorder;
mod sdp;
mod wire;

/// Harnesses for the fuzz targets (`fuzz/`) and their stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{CancellationToken, Hub, PerIpLimit, Refusals};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_util::task::TaskTracker;

pub use auth::ReadAuth;
pub use packetize::{MAX_PKT_SIZE, MIN_PKT_SIZE};
pub use publish::{PublishHandle, Publishers};

/// Default [`RtspServerConfig::max_connections_per_ip`]: half the total, so
/// that one address never takes every slot, while the NVR alone on loopback
/// keeps room for the readers and transcoders of about 16 cameras (D9).
pub const DEFAULT_MAX_CONNECTIONS_PER_IP: usize = 128;

/// How long [`RtspServer::run`] waits for its connections after cancellation.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Settings of the server.
#[derive(Debug, Clone)]
pub struct RtspServerConfig {
    /// Where to listen.
    pub listen: SocketAddr,
    /// Most connections served at once; further ones are closed on accept.
    pub max_connections: usize,
    /// Most connections one peer address holds at once (an IPv6 peer counts
    /// for its `/64`; loopback is not exempt); further ones from it are closed
    /// on accept.
    pub max_connections_per_ip: usize,
    /// Longest time a session may stay between `DESCRIBE`/`SETUP` and `PLAY`
    /// (or `ANNOUNCE` and `RECORD`) before it is dropped.
    pub setup_play_timeout: Duration,
    /// A connection that sends nothing (no request, no RTCP) for this long is
    /// closed.
    pub session_timeout: Duration,
    /// Longest time one message (a request, or an interleaved frame) may take
    /// to arrive, from its first byte to its last. The silence timeout
    /// restarts at every byte; this one does not, so a peer trickling a
    /// request cannot hold its connection until the size limit.
    pub request_timeout: Duration,
    /// Largest request accepted, headers and body together. A bigger one closes
    /// the connection.
    pub max_request_bytes: usize,
    /// The credential readers must give (Digest or Basic), `None` for none.
    /// A publication on a token is never asked for it; see [`ReadAuth`].
    pub auth: Option<ReadAuth>,
    /// How long one of this server's own FFmpeg waits for an answer when its
    /// source says no `#timeout=`: the `ffmpeg.timeout` template (5 s unless
    /// the configuration says another). The `DESCRIBE` of a transcode is never
    /// held for the pace of its pictures past it, a second kept back (`pace`,
    /// D36).
    pub transcode_timeout: Duration,
    /// Largest RTP payload a reader's packets carry (go2rtc's `rtsp.pkt_size`),
    /// held to [`MIN_PKT_SIZE`] to [`MAX_PKT_SIZE`].
    pub max_payload: usize,
}

impl Default for RtspServerConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8554)),
            max_connections: 256,
            max_connections_per_ip: DEFAULT_MAX_CONNECTIONS_PER_IP,
            setup_play_timeout: Duration::from_secs(5),
            session_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(10),
            max_request_bytes: 64 * 1024,
            auth: None,
            transcode_timeout: Duration::from_secs(5),
            max_payload: packetize::MAX_PAYLOAD,
        }
    }
}

/// What every connection shares.
pub(crate) struct Shared {
    pub(crate) hub: Arc<Hub>,
    pub(crate) publishers: Publishers,
    pub(crate) config: RtspServerConfig,
    /// Copy of `config.auth`, read on every request.
    pub(crate) auth: Option<ReadAuth>,
    /// Refused credentials, counted for one warning per interval.
    pub(crate) bad_credentials: Refusals,
}

/// A bound RTSP server, ready to [`run`](Self::run).
pub struct RtspServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for RtspServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RtspServer").field("local_addr", &self.local_addr).finish_non_exhaustive()
    }
}

impl RtspServer {
    /// Binds the listening socket. Port 0 picks a free port; see
    /// [`local_addr`](Self::local_addr).
    pub async fn bind(config: RtspServerConfig, hub: Arc<Hub>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(config.listen).await?;
        let local_addr = listener.local_addr()?;
        let publishers = Publishers::new(local_addr, config.auth.is_some());
        let auth = config.auth.clone();
        let shared = Arc::new(Shared { hub, publishers, config, auth, bad_credentials: Refusals::new() });
        Ok(Self { listener, local_addr, shared })
    }

    /// The address actually bound.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The registry of publication tokens. Clonable, usable before and while
    /// [`run`](Self::run) runs.
    pub fn publishers(&self) -> Publishers {
        self.shared.publishers.clone()
    }

    /// Accepts and serves connections until `cancel` fires, then closes them
    /// (waiting a short grace period for their tasks).
    pub async fn run(self, cancel: CancellationToken) -> std::io::Result<()> {
        let limit = Arc::new(Semaphore::new(self.shared.config.max_connections.min(Semaphore::MAX_PERMITS)));
        let per_ip = PerIpLimit::new(self.shared.config.max_connections_per_ip);
        let full = Refusals::new();
        let tracker = TaskTracker::new();
        loop {
            let accepted = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                accepted = self.listener.accept() => accepted,
            };
            let (socket, peer) = match accepted {
                Ok(pair) => pair,
                Err(error) => {
                    // Per-connection failures (reset before accept, descriptor
                    // pressure) must not stop the server.
                    tracing::warn!(%error, "rtsp: accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let Ok(permit) = limit.clone().try_acquire_owned() else {
                // Like the per-address refusals: one warning per interval
                // with a count, so a connect flood cannot flood the log too.
                if let Some(refused) = full.refused() {
                    tracing::warn!(
                        %peer,
                        limit = self.shared.config.max_connections,
                        refused,
                        "rtsp: connection limit reached, closing"
                    );
                }
                drop(socket);
                continue;
            };
            let Some(address_permit) = per_ip.try_acquire(peer.ip()) else {
                if let Some(refused) = per_ip.refused() {
                    tracing::warn!(
                        %peer,
                        limit = per_ip.max_per_ip(),
                        refused,
                        "rtsp: per-address connection limit reached, closing"
                    );
                }
                drop(socket);
                continue;
            };
            let _ = socket.set_nodelay(true);
            let shared = self.shared.clone();
            let token = cancel.child_token();
            tracker.spawn(async move {
                conn::serve(socket, peer, shared, token).await;
                drop(address_permit);
                drop(permit);
            });
        }
        tracker.close();
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, tracker.wait()).await;
        Ok(())
    }
}
