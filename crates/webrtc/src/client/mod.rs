//! A WebRTC **client**: the engine behind [`oxrtc_core::PeerConnector`]
//! (F29-WEBRTCSRC, stream wpeer, D111), what a pulled source (WHEP, go2rtc's
//! WebSocket, a vendor's signalling) is built on.
//!
//! One session is one `Rtc` of str0m in a full ICE role, one UDP socket of
//! its own (never the server's shared one) and one task ([`io`]); the
//! handle a driver holds ([`session`]) only sends it messages. Either role of
//! the SDP exchange is the same session: it offers ([`PeerSession::offer`],
//! then the answer) or answers.
//!
//! - [`limits`]: at most `webrtc.max_pull_sessions` sessions, a place given
//!   back the moment the handle is dropped.
//! - [`offer`]: what an SDP may hold before str0m reads it (64 KiB, eight
//!   media lines), the codecs an offer lists, candidate lines.
//! - [`codecs`]: the one table between the core's codecs and str0m's.
//! - [`engine`]: the `Rtc`, the SDP exchange and what its events mean.
//! - [`frames`] and [`params`]: from str0m's access units to the stream's
//!   frames; the tracks come from the first keyframe's parameter sets.
//!
//! - [`admit`]: which of the peer's candidates may be dialled.
//! - [`tcp_active`] and [`remote`]: ICE over TCP, the active side, for a
//!   network that lets no UDP through.
//!
//! Not here yet (the plan's next steps): sound sent to the peer and a data
//! channel (WP5).

pub(crate) mod admit;
pub(crate) mod codecs;
mod engine;
pub(crate) mod frames;
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzz;
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzz_admit;
mod io;
pub(crate) mod keyframe;
mod limits;
mod offer;
mod params;
mod relay;
mod remote;
pub(crate) mod session;
pub(crate) mod stats;
mod tcp_active;
pub(crate) mod timing;

#[cfg(test)]
mod test_support;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use oxrtc_core::peer::{DEFAULT_MAX_PULL_SESSIONS, MAX_CANDIDATES_PER_SESSION};
use oxrtc_core::{
    CancellationToken, IcePolicy, LocalCandidate, PeerConfig, PeerConnector, PeerError, PeerSession, ProducerSink,
};
use tokio::sync::{mpsc, watch};

use self::engine::Engine;
use self::limits::Slots;
use self::session::{COMMAND_QUEUE, ClientSession, Shared};
use self::tcp_active::TcpLinks;
use crate::candidates::host_candidates;
use crate::socket::bind_udp;

/// The connector of pulled sessions.
#[derive(Debug, Clone)]
pub struct WebRtcClient {
    slots: Arc<Slots>,
    /// Roots of a `turns:` server besides the system's.
    turn_roots: Arc<Vec<Vec<u8>>>,
}

impl Default for WebRtcClient {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_PULL_SESSIONS)
    }
}

impl WebRtcClient {
    /// A connector of at most `max_sessions` sessions at once
    /// (`webrtc.max_pull_sessions`).
    pub fn new(max_sessions: usize) -> Self {
        Self { slots: Slots::new(max_sessions), turn_roots: Arc::default() }
    }

    /// Also trusts `roots` (DER certificates) for a `turns:` server: a relay
    /// with a certificate of its own, as the tests' one has.
    #[must_use]
    pub fn trusting_turn_roots(mut self, roots: Vec<Vec<u8>>) -> Self {
        self.turn_roots = Arc::new(roots);
        self
    }

    /// Sessions open now.
    pub fn live(&self) -> usize {
        self.slots.live()
    }

    /// The most sessions this connector opens at once.
    pub fn max_sessions(&self) -> usize {
        self.slots.max()
    }
}

/// Binds the session's socket: any free port, or one of `webrtc.pull_udp_ports`;
/// on IPv6 when `webrtc.pull_networks` names `udp6` and not `udp4`.
fn bind(config: &PeerConfig) -> Result<(tokio::net::UdpSocket, SocketAddr), PeerError> {
    let unreachable = |e: std::io::Error| PeerError::Unreachable(format!("no UDP socket for the session: {e}"));
    let names = &config.address_filters.networks;
    let has = |wanted: &str| names.iter().any(|n| n.eq_ignore_ascii_case(wanted));
    let ip: std::net::IpAddr =
        if has("udp6") && !has("udp4") { std::net::Ipv6Addr::UNSPECIFIED.into() } else { Ipv4Addr::UNSPECIFIED.into() };
    let (low, high) = config.udp_ports.unwrap_or((0, 0));
    let span = u32::from(high.saturating_sub(low)) + 1;
    let start = fastrand_u32() % span;
    let mut last = None;
    for step in 0..span {
        let port = if config.udp_ports.is_some() { low + u16::try_from((start + step) % span).unwrap_or(0) } else { 0 };
        match bind_udp(SocketAddr::new(ip, port)) {
            Ok(socket) => {
                let bound = socket.local_addr().map_err(unreachable)?;
                return Ok((socket, bound));
            }
            Err(error) => last = Some(error),
        }
    }
    let error = last.unwrap_or_else(|| std::io::Error::other("no port"));
    Err(match config.udp_ports {
        Some((low, high)) => PeerError::Unreachable(format!(
            "no free UDP port from {low} to {high} for the session (webrtc.pull_udp_ports): {error}"
        )),
        None => unreachable(error),
    })
}

fn fastrand_u32() -> u32 {
    let mut bytes = [0u8; 4];
    // An unseeded start is only a worse spread over the range.
    let _ = getrandom::fill(&mut bytes);
    u32::from_le_bytes(bytes)
}

/// Where a session may talk from.
#[derive(Debug, Default)]
struct Local {
    /// The UDP host candidates of the session's socket; none when
    /// `webrtc.pull_networks` names only `tcp4` or `tcp6`.
    udp: Vec<SocketAddr>,
    /// The addresses an ICE-TCP connection may leave from; none when
    /// `pull_networks` names no `tcp` one.
    tcp: Vec<IpAddr>,
    /// Whether the configuration narrowed the addresses or the transports.
    restricted: bool,
}

/// The host candidates of a session bound to `bound`: the interfaces' (loopback
/// by `webrtc.pull_loopback`, else only when the signalling host is loopback,
/// as go2rtc cannot pull over loopback, D111), narrowed to the interfaces,
/// addresses and networks the filters name (go2rtc's vocabulary, D188).
fn hosts(bound: SocketAddr, config: &PeerConfig) -> Result<Local, PeerError> {
    let filters = &config.address_filters;
    let wanted = crate::filters::Filters {
        interfaces: (!filters.interfaces.is_empty()).then(|| filters.interfaces.clone()),
        ips: (!filters.ips.is_empty()).then(|| filters.ips.clone()),
        networks: networks(&filters.networks),
        loopback: Some(filters.loopback.unwrap_or(filters.allow_loopback)),
        ..crate::filters::Filters::default()
    };
    let mut hosts = host_candidates(bound, &[], &wanted);
    if !filters.ips.is_empty() {
        hosts.retain(|a| filters.ips.contains(&a.ip()));
    }
    let mut tcp: Vec<IpAddr> = hosts.iter().map(|a| a.ip()).filter(|ip| wanted.network(true, *ip)).collect();
    tcp.dedup();
    hosts.retain(|a| wanted.network(false, a.ip()));
    if hosts.is_empty() && tcp.is_empty() {
        return Err(PeerError::Unsupported(
            "no local address to gather a candidate from (check webrtc.pull_interfaces, pull_ips, pull_networks, pull_loopback and the interfaces)"
                .to_owned(),
        ));
    }
    let restricted = !filters.ips.is_empty() || !filters.interfaces.is_empty() || !filters.networks.is_empty();
    Ok(Local { udp: hosts, tcp, restricted })
}

/// The network types of `webrtc.pull_networks`, as the shared filters hold
/// them; unknown names were refused when the configuration was read.
fn networks(names: &[String]) -> Option<Vec<crate::filters::Network>> {
    (!names.is_empty()).then(|| names.iter().filter_map(|n| crate::filters::Network::parse(n)).collect())
}

impl PeerConnector for WebRtcClient {
    fn open(
        &self,
        config: PeerConfig,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> Result<Box<dyn PeerSession>, PeerError> {
        let slot = self.slots.reserve()?;
        let cancel = cancel.child_token();
        let (socket, bound) = bind(&config)?;
        let local = hosts(bound, &config)?;
        // `ice=relay`: the peer is never dialled from an address of this side.
        let relay_only = config.ice_policy == IcePolicy::Relay;
        let (hosts, tcp) = if relay_only { (Vec::new(), Vec::new()) } else { (local.udp.clone(), local.tcp) };
        let tcp_only = hosts.is_empty() && !tcp.is_empty();
        let tcp_after = config.timeouts.tcp_after;
        let links = TcpLinks::new(tcp.clone(), local.restricted);
        let tls = (!self.turn_roots.is_empty()).then(|| Arc::new(oxrtc_net::Tls::new(self.turn_roots.to_vec())));
        let servers = relay::Servers::new(&config.ice_servers, tls.as_ref(), &cancel);
        if relay_only && !servers.as_ref().is_some_and(relay::Servers::has_relay) {
            return Err(PeerError::Unsupported(
                "ice=relay needs a usable turn: or turns: server (webrtc.ice_servers or #ice_servers=)".to_owned(),
            ));
        }
        let gather_for = config.timeouts.stun_gather;
        let (commands_tx, commands) = mpsc::channel(COMMAND_QUEUE);
        let (candidates_tx, candidates) = mpsc::channel::<LocalCandidate>(MAX_CANDIDATES_PER_SESSION + 1);
        let (connected_tx, connected) = watch::channel(None);
        let (ended_tx, ended) = watch::channel(None);
        let shared = Arc::new(Shared::default());
        let socket = Arc::new(socket);
        if let Some(servers) = &servers {
            servers.start(&socket, str0m::crypto::from_feature_flags().sha1_hmac_provider);
        }
        let requests = sink.keyframe_requests();
        let engine = Engine::new(config, sink, hosts, tcp.clone(), candidates_tx, connected_tx, shared.clone());
        tokio::spawn(io::run(io::Task {
            servers,
            gather_for,
            engine,
            commands,
            socket,
            hosts: local.udp,
            tcp: (!tcp.is_empty()).then_some(links),
            tcp_only,
            tcp_after,
            selected: None,
            requests,
            cancel: cancel.clone(),
            ended: ended_tx,
        }));
        Ok(Box::new(ClientSession {
            _slot: slot,
            commands: commands_tx,
            candidates: Mutex::new(Some(candidates)),
            connected,
            ended,
            shared,
            cancel,
            remote_candidates: AtomicUsize::new(0),
        }))
    }
}

#[cfg(test)]
mod hosts_tests;
