//! go2rtc's WebSocket as a client (F29 WS2): `webrtc:ws://host/api/ws?src=cam`
//! and `webrtc:wss://...`, equal to go2rtc's `go2rtcClient` and better where
//! that one is silent or lenient. It reads from go2rtc 1.9.15 and from this
//! server's own `/api/ws`.
//!
//! The exchange, in order:
//!
//! 1. The socket is opened ([`oxrtc_net::ws`]: [`CONNECT_TIMEOUT`] for the
//!    TCP connection, the TLS handshake and the upgrade together, no redirect,
//!    no `Origin`). The address's user and password go as `Basic`, a `#token`
//!    as a bearer, `#header=` as written; the certificate is verified unless
//!    `#insecure` or pinned by `#fingerprint=`.
//! 2. The session offers what the source asks for and the offer goes at once
//!    as `webrtc/offer` (V1: the SDP as the value, which both servers read);
//!    with `#ice_servers=` it goes as `webrtc` with the servers (V2, the only
//!    form that carries them: go2rtc's server builds its own peer connection
//!    with them). Only the servers the operator wrote for this source are
//!    sent, never the ones of this server's own configuration.
//! 3. Candidates trickle both ways as `webrtc/candidate`, at most
//!    [`MAX_CANDIDATES`] each way, in the order they are found: media flows as
//!    soon as ICE does, with no wait for a complete offer. The answer is
//!    awaited [`ANSWER_TIMEOUT`]; `webrtc/answer` and `webrtc` are both read.
//! 4. The socket stays only until the peer connection is up (or fails) and is
//!    then closed: the server keeps the session on the peer connection alone,
//!    as go2rtc's own client leaves it.
//!
//! A server's `error` becomes [`PeerError::Declined`] (stream not found, codecs
//! not matched) or [`PeerError::Busy`]; an upgrade refused with `401` or `403`
//! is [`PeerError::Auth`]. No message here repeats the address, a header or the
//! server's SDP.

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{BoxFuture, PeerConnector, PeerError, SpecError};

use super::dialect::{Dialect, DialectRequest, DialectSession};
use super::signal::go2rtc::Go2rtc;
use super::spec::PullOptions;
pub use super::ws_exchange::{ANSWER_TIMEOUT, CLOSE_GRACE, CONNECT_TIMEOUT, MAX_CANDIDATES, SEND_TIMEOUT, class};
use super::ws_exchange::{Exchange, establish as run, validate_credentials};

/// go2rtc's WebSocket signalling.
pub struct Go2rtcWs;

impl Dialect for Go2rtcWs {
    fn name(&self) -> &'static str {
        "go2rtc-ws"
    }

    fn validate(&self, options: &PullOptions) -> Result<(), SpecError> {
        validate_credentials(options)?;
        Ok(())
    }

    fn connect(
        &self,
        request: DialectRequest,
        connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>> {
        Box::pin(establish(request, connector, ANSWER_TIMEOUT))
    }
}

/// The whole exchange, with `waits` for the answer (a test shortens it). The
/// socket closes once the peer connection is up: the server keeps the session
/// on the peer connection alone, as go2rtc's own client leaves it.
async fn establish(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
    waits: Duration,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    let exchange = Exchange { envelope: Arc::new(Go2rtc), waits, linger: Duration::ZERO, servers_in_offer: true };
    run(request, connector, exchange).await
}

#[cfg(test)]
#[path = "go2rtc_ws_tests.rs"]
mod tests;
