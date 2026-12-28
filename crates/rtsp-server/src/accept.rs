//! Accepting connections: the total and per-address bounds, the PROXY
//! protocol header of a trusted proxy, the TLS handshake of RTSPS, then the
//! connection itself (`conn.rs`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{CancellationToken, PerIpLimit, PerIpPermit, Refusals, SilentEntry, SilentLedger};
use oxrtc_net::TlsAcceptor;
use oxrtc_net::proxy_protocol::{self, Header};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_util::task::TaskTracker;

use crate::{PeerInfo, Shared, conn};

/// What the listeners of a server share: the bounds.
pub(crate) struct Limits {
    pub(crate) total: Arc<Semaphore>,
    pub(crate) per_ip: PerIpLimit,
    pub(crate) full: Refusals,
    /// TLS handshakes and PROXY headers that failed, warned about once per
    /// interval.
    pub(crate) failed: Refusals,
    /// The connections that have sent nothing yet: a server that is full lets
    /// the oldest go for a client that is waiting (X01).
    pub(crate) silent: SilentLedger,
}

/// How long a client waits for the place of a silent connection that was let go.
const EVICTION_WAIT: Duration = Duration::from_secs(1);

/// Accepts on `listener` (TLS first when `acceptor` is given) until `cancel`
/// fires.
pub(crate) async fn accept_loop(
    listener: TcpListener,
    acceptor: Option<TlsAcceptor>,
    shared: Arc<Shared>,
    limits: Arc<Limits>,
    cancel: CancellationToken,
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
                // Per-connection failures (reset before accept, descriptor
                // pressure) must not stop the server.
                tracing::warn!(%error, "rtsp: accept failed");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let permit = match limits.total.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                // Full: a connection that has said nothing for a second gives
                // its place to this one (the client that speaks is served
                // where a flood of silent ones would lock it out).
                let freed = if limits.silent.evict_oldest() {
                    tokio::time::timeout(EVICTION_WAIT, limits.total.clone().acquire_owned())
                        .await
                        .ok()
                        .and_then(Result::ok)
                } else {
                    None
                };
                let Some(permit) = freed else {
                    // Like the per-address refusals: one warning per interval
                    // with a count, so a connect flood cannot flood the log too.
                    if let Some(refused) = limits.full.refused() {
                        tracing::warn!(
                            %peer,
                            limit = shared.config.max_connections,
                            refused,
                            "rtsp: connection limit reached, closing"
                        );
                    }
                    drop(socket);
                    continue;
                };
                permit
            }
        };
        // A trusted proxy is counted in the total alone: its clients are
        // counted one by one, once its header names them.
        let trusted = shared.config.trusted_proxies.contains(peer.ip());
        let early = if trusted {
            None
        } else {
            let Some(address) = take_address(&limits, peer) else {
                drop(socket);
                continue;
            };
            Some(address)
        };
        let _ = socket.set_nodelay(true);
        let (acceptor, shared, limits) = (acceptor.clone(), shared.clone(), limits.clone());
        let token = cancel.child_token();
        let silent = limits.silent.enter();
        // Counted by kind in `GET /api/stack`: no address in its label.
        tracker.spawn(oxrtc_core::tasks::track("session", "rtsp connection", async move {
            serve(socket, peer, acceptor, early, shared, limits, token, silent).await;
            drop(permit);
        }));
    }
}

fn take_address(limits: &Limits, peer: SocketAddr) -> Option<PerIpPermit> {
    let address = limits.per_ip.try_acquire(peer.ip());
    if address.is_none()
        && let Some(refused) = limits.per_ip.refused()
    {
        tracing::warn!(
            %peer,
            limit = limits.per_ip.max_per_ip(),
            refused,
            "rtsp: per-address connection limit reached, closing"
        );
    }
    address
}

/// One accepted connection: its client (the proxy's header names it, for a
/// trusted proxy), the TLS handshake of RTSPS, then RTSP. `early` is the
/// slot of the peer's address, taken at accept for a peer that is no proxy.
#[allow(clippy::too_many_arguments)]
async fn serve(
    mut socket: TcpStream,
    peer: SocketAddr,
    acceptor: Option<TlsAcceptor>,
    early: Option<PerIpPermit>,
    shared: Arc<Shared>,
    limits: Arc<Limits>,
    token: CancellationToken,
    silent: SilentEntry,
) {
    let mut client = peer;
    let mut address = early;
    let local = socket.local_addr().unwrap_or(peer);
    if address.is_none() {
        let timeout = shared.config.proxy_header_timeout;
        let read = tokio::select! {
            read = async {
                // A trusted peer that writes no header is served as itself.
                if proxy_protocol::peek_header(&socket, timeout).await? {
                    proxy_protocol::read_header(&mut socket, timeout).await
                } else {
                    Ok(Header::Local)
                }
            } => read,
            () = silent.evicted() => return,
        };
        match read {
            Ok(Header::Proxied(named)) => client = named,
            Ok(Header::Local) => {}
            Err(error) => {
                if let Some(failed) = limits.failed.refused() {
                    tracing::warn!(%peer, failed, "rtsp: a trusted proxy's connection is closed: {error}");
                }
                return;
            }
        }
        address = take_address(&limits, client);
        if address.is_none() {
            return;
        }
    }
    match acceptor {
        None => conn::serve(socket, PeerInfo::tcp(client, local), shared, token, silent).await,
        Some(acceptor) => {
            let handshake = tokio::select! {
                handshake = tokio::time::timeout(shared.config.tls_handshake_timeout, acceptor.accept(socket)) => handshake,
                () = silent.evicted() => return,
            };
            match handshake {
                Ok(Ok(secured)) => conn::serve(secured, PeerInfo::tls(client, local), shared, token, silent).await,
                Ok(Err(error)) => failed(&limits, client, &error.to_string()),
                Err(_) => failed(&limits, client, "the handshake took too long"),
            }
        }
    }
    drop(address);
}

fn failed(limits: &Limits, client: SocketAddr, why: &str) {
    tracing::debug!(peer = %client, "rtsp: TLS handshake failed: {why}");
    if let Some(failed) = limits.failed.refused() {
        tracing::warn!(
            failed,
            "rtsps: TLS handshakes are failing (a client that does not speak TLS, or does not trust the certificate): {why}"
        );
    }
}
