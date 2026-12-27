//! Amazon Kinesis Video Streams' WebRTC as a source, viewer role (F29 WS3):
//! `webrtc:wss://v-<id>.kinesisvideo.<region>.amazonaws.com/?X-Amz-...
//! #format=kinesis#client_id=<id>#ice_servers=[{...}]`, the address a signed
//! URL is, as go2rtc's `kinesisClient` takes it.
//!
//! The exchange is [`super::ws_exchange`]'s with [`Kinesis`]' envelope: the
//! signed socket is opened, video and audio are offered receive-only as
//! `SDP_OFFER`, the viewer's candidates follow as `ICE_CANDIDATE` (never
//! before the offer), the master's answer and candidates are read in
//! whichever order they arrive, and the socket stays until ICE is up and
//! [`LINGER`] more, which go2rtc does not give: it closes at the connection,
//! and a candidate the master finds a moment later is lost. The ICE servers
//! the operator brings (`#ice_servers=`, the TURN list the service hands out)
//! are the session's own, put in its configuration by the driver; none is a
//! default, and none goes in a message.
//!
//! A signed URL expires (five minutes by default) and is a secret while it
//! lives: the address is redacted everywhere ([`oxrtc_core::spec::redact`]
//! hides `X-Amz-Signature`, `X-Amz-Credential` and `X-Amz-Security-Token`)
//! and an upgrade the service refuses with `403` is an authentication refusal
//! logged with the likely cause. Nothing signs a URL here yet (WS4).

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{BoxFuture, PeerConnector, PeerError, SpecError};
use tracing::warn;

use super::dialect::{Dialect, DialectRequest, DialectSession};
use super::signal::kinesis::Kinesis;
use super::spec::PullOptions;
use super::ws_exchange::{ANSWER_TIMEOUT, Exchange, establish as run, validate_credentials};

/// How long the socket stays after the peer connection is up, for the
/// candidates the master finds last.
pub const LINGER: Duration = Duration::from_secs(5);

/// The query parameter a signed viewer URL carries its client id in.
const CLIENT_ID_QUERY: &str = "X-Amz-ClientId";

/// Amazon Kinesis Video Streams' WebRTC signalling, as a viewer.
pub struct KinesisViewer;

/// The viewer's client id: `#client_id=`, else the one the signed URL names.
fn client_id_of(options: &PullOptions) -> Option<String> {
    if let Some(id) = &options.client_id {
        return Some(id.clone());
    }
    let target = options.spec().target();
    let query = target.split_once('?')?.1.split('#').next()?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name.eq_ignore_ascii_case(CLIENT_ID_QUERY))
        .map(|(_, value)| value.into_owned())
        .filter(|id| !id.is_empty())
}

impl Dialect for KinesisViewer {
    fn name(&self) -> &'static str {
        "kinesis"
    }

    fn validate(&self, options: &PullOptions) -> Result<(), SpecError> {
        validate_credentials(options)?;
        if client_id_of(options).is_none() {
            return Err(SpecError::Invalid(
                "#format=kinesis needs #client_id=<the viewer's client id> (the X-Amz-ClientId of the signed URL)"
                    .to_owned(),
            ));
        }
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

/// The whole exchange, with `waits` for the answer (a test shortens it).
async fn establish(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
    waits: Duration,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    establish_with(request, connector, waits, LINGER).await
}

/// [`establish`] with the socket kept `linger` after the connection.
async fn establish_with(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
    waits: Duration,
    linger: Duration,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    let Some(client_id) = client_id_of(&request.options) else {
        return Err(PeerError::Unsupported("#format=kinesis needs #client_id".to_owned()));
    };
    let exchange = Exchange { envelope: Arc::new(Kinesis::new(client_id)), waits, linger, servers_in_offer: false };
    let result = run(request, connector, exchange).await;
    if matches!(result, Err(PeerError::Auth)) {
        warn!("the Kinesis signalling URL was refused: a signed URL expires, sign a new one");
    }
    result
}

#[cfg(test)]
#[path = "kinesis_tests.rs"]
mod tests;
