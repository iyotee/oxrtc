//! The driver of a pulled WebRTC source (F29 WH1): one run is one session.
//!
//! A run builds the [`PeerConfig`] from the connector's defaults and the
//! source's options, has the dialect signal the session, waits for ICE and
//! DTLS to connect within the handshake timeout, and then only watches: the
//! engine publishes frames into the sink by itself, so the run ends when the
//! source is stopped (the session is closed at the peer, bounded at
//! [`CLOSE_BOUND`]), when the session reports its end, or when the hub drops
//! the future because nothing arrived within the stall timeout.
//!
//! A pulled source never declares its media: the tracks are known only after
//! the negotiation.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, PeerConfig, PeerConnector, PeerError, ProducerSink, SourceDetail, SourceDriver,
    SourceError,
};
use tracing::{debug, info};

use super::PullDefaults;
use super::detail::detail_of;
use super::dialect::{CLOSE_BOUND, DialectRequest, DialectSession};
use super::spec::{Admission, Parsed};

/// A [`SourceDriver`] for one `webrtc:`, `whep://` or `wheps://` source.
pub struct PullDriver {
    parsed: Parsed,
    connector: Arc<dyn PeerConnector>,
    defaults: PullDefaults,
    /// What the logs call it.
    redacted: String,
    /// The session of the run in progress, for the listing.
    current: Mutex<Option<Arc<dyn DialectSession>>>,
}

impl PullDriver {
    pub(super) fn new(
        parsed: Parsed,
        connector: Arc<dyn PeerConnector>,
        defaults: PullDefaults,
        redacted: String,
    ) -> Self {
        Self { parsed, connector, defaults, redacted, current: Mutex::new(None) }
    }

    /// The configuration a session of this source is opened with: the
    /// connector's defaults, then this source's own servers, policy and
    /// timeouts over them. The loopback host candidate is gathered only when
    /// the signalling host is itself loopback (D104).
    pub(super) fn peer_config(&self) -> PeerConfig {
        let options = &self.parsed.options;
        let mut config = self.defaults.get();
        config.ice_servers.extend(options.ice_servers.iter().cloned());
        if options.ice_policy == oxrtc_core::IcePolicy::Relay {
            config.ice_policy = oxrtc_core::IcePolicy::Relay;
        }
        if let Some(stun) = options.stun_timeout {
            config.timeouts.stun_gather = stun;
        }
        if let Some(handshake) = options.handshake_timeout {
            config.timeouts.handshake = handshake;
        }
        if let Some(tracks) = options.tracks_timeout {
            config.timeouts.tracks_gather = tracks;
        }
        config.address_filters.allow_loopback |= host_is_loopback(&self.parsed.url);
        config.signalling_ip = literal_host(&self.parsed.url);
        if config.signalling_ip.is_none() {
            config.signalling_name = Some(url_host(&self.parsed.url).to_owned()).filter(|name| !name.is_empty());
        }
        config.candidates_any = options.admission == Admission::Any;
        config
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Arc<dyn DialectSession>>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The host of a signalling URL, with no user information, port or brackets.
fn url_host(url: &str) -> &str {
    let authority = url.split_once("://").map_or("", |(_, rest)| rest).split(['/', '?']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => host
            .rsplit_once(':')
            .map_or(host, |(name, port)| if port.bytes().all(|b| b.is_ascii_digit()) { name } else { host }),
    }
}

/// Whether the address of a signalling URL names this machine.
fn host_is_loopback(url: &str) -> bool {
    let host = url_host(url);
    host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The address a signalling URL names when it needs no lookup: an address
/// written out, or `localhost`.
fn literal_host(url: &str) -> Option<IpAddr> {
    let host = url_host(url);
    if host.eq_ignore_ascii_case("localhost") {
        return Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    }
    host.parse().ok()
}

/// Ends a session at the peer, never for longer than [`CLOSE_BOUND`].
async fn close_bounded(session: Arc<dyn DialectSession>) {
    if tokio::time::timeout(CLOSE_BOUND, session.close()).await.is_err() {
        debug!("a pulled session's close took longer than {CLOSE_BOUND:?} and was dropped");
    }
}

/// Closes the session when the run ends, whichever way: explicitly on a
/// normal end, from a task when the hub drops the future (a stall restart),
/// so the peer's resource is never left to its own timeout.
struct RunGuard {
    driver: Arc<PullDriver>,
    session: Option<Arc<dyn DialectSession>>,
}

impl RunGuard {
    async fn finish(mut self) {
        if let Some(session) = self.session.take() {
            close_bounded(session).await;
        }
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        *self.driver.slot() = None;
        if let Some(session) = self.session.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(close_bounded(session));
        }
    }
}

fn handshake_error(waited: Duration) -> PeerError {
    PeerError::Unreachable(format!("ICE and DTLS did not connect within {} ms", waited.as_millis()))
}

impl SourceDriver for PullDriver {
    fn stall_timeout(&self) -> Option<Duration> {
        Some(self.parsed.options.stall_timeout)
    }

    /// A refused attempt is one HTTP exchange or one WebSocket.
    fn cheap_attempts(&self) -> bool {
        true
    }

    fn detail(&self) -> Option<SourceDetail> {
        let session = self.slot().clone()?;
        Some(detail_of(self.parsed.key.signalling, &session.peer().stats()))
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let config = self.peer_config();
            let handshake = config.timeouts.handshake;
            let request = DialectRequest {
                url: self.parsed.url.clone(),
                options: self.parsed.options.clone(),
                config,
                sink,
                cancel: cancel.clone(),
            };
            let connecting = self.parsed.dialect.connect(request, self.connector.clone());
            let session = tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(()),
                result = connecting => result.map_err(PeerError::into_source_error)?,
            };
            *self.slot() = Some(session.clone());
            let guard = RunGuard { driver: self.clone(), session: Some(session.clone()) };
            let failure = supervise(session.as_ref(), handshake, &cancel).await;
            if failure.is_none() && !cancel.is_cancelled() {
                debug!(source = %self.redacted, "pulled session ended without a reason");
            }
            guard.finish().await;
            failure.map_or(Ok(()), |error| Err(error.into_source_error()))
        })
    }
}

/// Waits for the session to connect within `handshake`, then for it to end.
/// `None` when the source was stopped, the failure otherwise.
async fn supervise(session: &dyn DialectSession, handshake: Duration, cancel: &CancellationToken) -> Option<PeerError> {
    let connected = async {
        match tokio::time::timeout(handshake, session.peer().connected()).await {
            Ok(result) => result.err(),
            Err(_) => Some(handshake_error(handshake)),
        }
    };
    let failed = tokio::select! {
        biased;
        () = cancel.cancelled() => return None,
        failed = connected => failed,
    };
    if failed.is_some() {
        return failed;
    }
    info!("pulled session connected");
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        ended = session.ended() => Some(ended),
    }
}

#[cfg(test)]
#[path = "driver_tests.rs"]
mod tests;
