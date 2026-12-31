//! The local RTSP relay of oxrtc.
//!
//! [`RtspServer`] serves the streams of a [`Hub`] to RTSP readers (FFmpeg,
//! OpenCV, a recorder) over RTP interleaved in the TCP connection (`rtsp.transports`; `transport.rs`), and accepts
//! publications (`ANNOUNCE`/`RECORD`) from oxrtc's own transcoders on
//! one-time path tokens handed out by [`Publishers::register`].
//!
//! Reading: `DESCRIBE rtsp://host:port/<stream>?<want>` subscribes to the stream
//! with the go2rtc query notation ([`oxrtc_core::Want::from_query`]), describes
//! the tracks of the subscription (video first), and `PLAY` packetizes every
//! frame to RTP (Motion JPEG as RFC 2435: `jpeg.rs`). The offer of a `Transport` header that
//! is taken is the first, in the client's order, that `rtsp.transports` lists and this server runs;
//! UDP offers are answered `461 Unsupported Transport`, which makes FFmpeg fall back to TCP.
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

mod accept;
mod auth;
mod auth_publish;
mod conn;
mod egress;
mod framing;
mod huffman;
mod jpeg;
mod outbox;
mod pace;
mod packetize;
mod udp_leg;
pub use packetize::{accepts_publish, carries};
mod peer;
mod publish;
mod reader;
mod recode;
mod recorder;
mod recorder_dating;
mod recorder_named;
mod recorder_tracks;
mod recorder_udp;
mod sdp;
mod talk;
mod talk_rtp;
mod talk_sdp;
mod transport;
mod udp;
mod wire;

/// Harnesses for the fuzz targets (`fuzz/`) and their stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{CancellationToken, Hub, Ingest, PerIpLimit, Refusals, SilentLedger};
use oxrtc_net::{ServerTls, TrustedProxies};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_util::task::TaskTracker;

pub use auth::ReadAuth;
pub use packetize::{MAX_PKT_SIZE, MIN_PKT_SIZE};
pub use peer::{PeerInfo, Via};
pub use publish::{PublishHandle, Publishers};
pub use transport::LowerTransport;
pub use udp::{
    DEFAULT_BUFFER_KIB, DEFAULT_MAX_DATAGRAM, MAX_BUFFER_KIB, MIN_MAX_DATAGRAM, ReceiverStats, UdpSettings, UdpStats,
};

/// Default [`RtspServerConfig::max_connections_per_ip`]: half the total, so
/// that one address never takes every slot, while the NVR alone on loopback
/// keeps room for the readers and transcoders of about 16 cameras (D9).
pub const DEFAULT_MAX_CONNECTIONS_PER_IP: usize = 128;

/// Default of [`RtspServerConfig::max_connections`] (`rtsp.max_connections`).
pub const DEFAULT_MAX_CONNECTIONS: usize = 256;

/// Default [`RtspServerConfig::first_byte_timeout`]: a connection that connects and says nothing is
/// let go after this long (go2rtc: about five seconds; X01).
pub const DEFAULT_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(5);

/// Default [`RtspServerConfig::silent_min_age`].
pub const DEFAULT_SILENT_MIN_AGE: Duration = Duration::from_secs(1);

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
    /// A connection that has sent nothing at all this long after it was accepted is
    /// closed ([`DEFAULT_FIRST_BYTE_TIMEOUT`]); after its first byte it has
    /// `session_timeout`.
    pub first_byte_timeout: Duration,
    /// How old a connection that has sent nothing is before a server that is full
    /// lets it go for a client that is waiting ([`DEFAULT_SILENT_MIN_AGE`]).
    pub silent_min_age: Duration,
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
    /// RTSPS (`rtsp.tls_listen`, D62): a second listener where every
    /// connection speaks TLS first, MediaMTX's `rtspsAddress`; the same
    /// readers, limits and authentication as the plain one.
    pub tls: Option<TlsListener>,
    /// How long a TLS handshake may take, from the connection's first byte.
    pub tls_handshake_timeout: Duration,
    /// The peers that write a PROXY protocol header before anything else
    /// (`rtsp.trusted_proxies`, D62): the client it names is the one the
    /// limits, the logs, the consumer listing and `rtsp.local_auth` see. A
    /// peer that is listed and sends none is closed; one that is not listed
    /// is never read for one. Counted in the total of connections alone, its
    /// clients one by one under their own addresses.
    pub trusted_proxies: TrustedProxies,
    /// How long a trusted proxy has for its header.
    pub proxy_header_timeout: Duration,
    /// How the media of a session may travel (`rtsp.transports`, MediaMTX's
    /// `rtspTransports`). A `SETUP` takes the first offer of the client's
    /// `Transport` header, in its order, that this lists; when none is, it is
    /// answered `461`. `Tcp` always runs, `Udp` when `udp` is set and its
    /// sockets bind; `Multicast` still answers `461` to its offers until it runs.
    pub transports: Vec<LowerTransport>,
    /// The shared UDP sockets (`rtsp.udp_listen`, F13S2), used when
    /// `transports` lists `Udp`. If they cannot be bound the server starts
    /// without UDP and says so once.
    pub udp: Option<UdpSettings>,
    /// Where a client's `ANNOUNCE` on `rtsp://host/<stream>` goes (F13P2, D182):
    /// the core's registry of publications, with its policy for `rtsp`
    /// (`rtsp.publish`), its authorizer (the publish credential) and its
    /// bounds. `None`: only the one-time `_publish/<token>` paths of this
    /// server's own transcoders publish, from loopback.
    pub ingest: Option<Arc<Ingest>>,
    /// `rtsp.allow_talk` (default `true`): whether a client that asks for ONVIF's
    /// back channel (`Require: www.onvif.org/ver20/backchannel`, or go2rtc's
    /// `?backchannel=1`) is offered the stream's speakers and may talk to
    /// them. Off, the tag is one this server does not know (`551`).
    pub allow_talk: bool,
}

/// An RTSPS listener: where, and the certificate it serves.
#[derive(Debug, Clone)]
pub struct TlsListener {
    /// Where to listen.
    pub listen: SocketAddr,
    /// The certificate chain and its key.
    pub server: ServerTls,
}

impl Default for RtspServerConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8554)),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_connections_per_ip: DEFAULT_MAX_CONNECTIONS_PER_IP,
            setup_play_timeout: Duration::from_secs(5),
            session_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(10),
            first_byte_timeout: DEFAULT_FIRST_BYTE_TIMEOUT,
            silent_min_age: DEFAULT_SILENT_MIN_AGE,
            max_request_bytes: 64 * 1024,
            auth: None,
            transcode_timeout: Duration::from_secs(5),
            max_payload: packetize::MAX_PAYLOAD,
            tls: None,
            tls_handshake_timeout: Duration::from_secs(5),
            trusted_proxies: TrustedProxies::default(),
            proxy_header_timeout: oxrtc_net::proxy_protocol::HEADER_TIMEOUT,
            transports: vec![LowerTransport::Tcp],
            udp: None,
            ingest: None,
            allow_talk: true,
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
    /// The shared UDP sockets, when bound (`rtsp.udp_listen`).
    pub(crate) udp: Option<Arc<udp::Mux>>,
    /// Copy of `config.ingest`, read at every `ANNOUNCE`.
    pub(crate) ingest: Option<Arc<Ingest>>,
}

/// A bound RTSP server, ready to [`run`](Self::run).
pub struct RtspServer {
    listener: TcpListener,
    /// The RTSPS listener, with the acceptor of its certificate.
    secure: Option<(TcpListener, oxrtc_net::TlsAcceptor)>,
    local_addr: SocketAddr,
    tls_addr: Option<SocketAddr>,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for RtspServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RtspServer")
            .field("local_addr", &self.local_addr)
            .field("tls_addr", &self.tls_addr)
            .finish_non_exhaustive()
    }
}

impl RtspServer {
    /// Binds the listening sockets (the RTSPS one too, when the configuration
    /// has one). Port 0 picks a free port; see [`local_addr`](Self::local_addr).
    pub async fn bind(config: RtspServerConfig, hub: Arc<Hub>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(config.listen).await?;
        let local_addr = listener.local_addr()?;
        let secure = match &config.tls {
            Some(tls) => {
                let bound = TcpListener::bind(tls.listen).await?;
                Some((bound, tls.server.acceptor()))
            }
            None => None,
        };
        let tls_addr = secure.as_ref().map(|(bound, _)| bound.local_addr()).transpose()?;
        let publishers = Publishers::new(local_addr, config.auth.is_some());
        let auth = config.auth.clone();
        // UDP only where the operator allowed it and a pair of ports could be
        // bound: otherwise one warning, and the server is up without it
        // (Windows reserves ranges of ports, os error 10013).
        let udp = match &config.udp {
            Some(settings) if config.transports.contains(&LowerTransport::Udp) => match udp::Mux::bind(settings) {
                Ok(mux) => Some(Arc::new(mux)),
                Err(error) => {
                    tracing::warn!(listen = %settings.listen, %error, "rtsp: UDP is off, its sockets could not be bound");
                    None
                }
            },
            _ => None,
        };
        let ingest = config.ingest.clone();
        let shared = Arc::new(Shared { hub, publishers, config, auth, bad_credentials: Refusals::new(), udp, ingest });
        Ok(Self { listener, secure, local_addr, tls_addr, shared })
    }

    /// The address actually bound.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The address of the RTSPS listener, when there is one.
    pub fn tls_addr(&self) -> Option<SocketAddr> {
        self.tls_addr
    }

    /// The shared UDP sockets, when they are bound: usable before and while
    /// [`run`](Self::run) runs.
    pub fn udp(&self) -> Option<UdpHandle> {
        self.shared.udp.clone().map(UdpHandle)
    }

    /// The registry of publication tokens. Clonable, usable before and while
    /// [`run`](Self::run) runs.
    pub fn publishers(&self) -> Publishers {
        self.shared.publishers.clone()
    }

    /// Accepts and serves connections until `cancel` fires, then closes them
    /// (waiting a short grace period for their tasks).
    pub async fn run(self, cancel: CancellationToken) -> std::io::Result<()> {
        let Self { listener, secure, shared, .. } = self;
        let limits = Arc::new(accept::Limits {
            total: Arc::new(Semaphore::new(shared.config.max_connections.min(Semaphore::MAX_PERMITS))),
            per_ip: PerIpLimit::new(shared.config.max_connections_per_ip),
            full: Refusals::new(),
            failed: Refusals::new(),
            silent: SilentLedger::new(shared.config.silent_min_age),
        });
        let tracker = TaskTracker::new();
        let plain = accept::accept_loop(listener, None, shared.clone(), limits.clone(), cancel.clone(), &tracker);
        let tls = async {
            if let Some((listener, acceptor)) = secure {
                accept::accept_loop(listener, Some(acceptor), shared.clone(), limits.clone(), cancel.clone(), &tracker)
                    .await;
            }
        };
        let udp = async {
            if let Some(mux) = &shared.udp {
                mux.clone().run(cancel.clone()).await;
            }
        };
        tokio::join!(plain, tls, udp);
        tracker.close();
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, tracker.wait()).await;
        Ok(())
    }
}

/// What a caller may know of the shared UDP sockets (`rtsp.udp_listen`).
#[derive(Debug, Clone)]
pub struct UdpHandle(Arc<udp::Mux>);

impl UdpHandle {
    /// The RTP and RTCP ports a client is told (`server_port=`).
    pub fn ports(&self) -> (u16, u16) {
        self.0.ports()
    }

    /// What the sockets did, since they were bound.
    pub fn stats(&self) -> UdpStats {
        self.0.stats()
    }
}
