//! The registry of the clients that publish into a stream (F13P2, D182): built
//! from `rtsp.publish*` when the file lets anything publish, handed to the
//! RTSP server for its `ANNOUNCE`s, and the one other protocols' servers
//! (RTMP, WHIP, SRT) take when they come.

use std::sync::Arc;

use oxrtc_api::config::Config;
use oxrtc_core::{
    AuthRequest, Authorizer, Credential, Hub, Ingest, IngestConfig, PublishPolicy, Secret, StaticAuthorizer, Verdict,
};

/// The protocol's name in the registry's policies.
const RTSP: &str = "rtsp";

/// The name of WHIP and `/api/ws?dst=` publishers in the registry's policies.
pub(crate) const WHIP: &str = "whip";

/// The authorizer of the registry: what comes through the API is let in as the
/// API let it in. A request of `POST /api/stream.ts` or of a WebRTC publisher
/// reaches the registry only after the API's own credential and permission
/// passed (with `api.allow_ingest` for the first), so asking for a second one
/// would make every sender carry two; every other protocol is judged by the
/// static rules of `rtsp.publish*`.
struct Gate(StaticAuthorizer);

impl Authorizer for Gate {
    fn authorize(&self, request: &AuthRequest<'_>) -> Verdict {
        if request.protocol == oxrtc_api::INGEST_PROTOCOL || request.protocol == WHIP {
            return Verdict::Allow { user: None };
        }
        self.0.authorize(request)
    }

    fn secret(&self, action: oxrtc_core::Action, user: &str) -> Option<Secret> {
        self.0.secret(action, user)
    }
}

/// The registry for `config`: always made, because HTTP ingest (`api.allow_ingest`,
/// read at each request) may be turned on by a reload; what a protocol may open
/// is its policy, `off` until the file says so (D28). The RTSP server is
/// handed it only when `rtsp.publish` is not `off` ([`rtsp_ingest`]).
pub(crate) fn build(config: &Config, hub: &Arc<Hub>) -> Arc<Ingest> {
    let publish = &config.rtsp.publish;
    let credential = publish.credential(&config.rtsp);
    // A peer on loopback needs no credential when the file asked for that
    // (`rtsp.local_auth: false`, go2rtc's rule) or gave none at all: with no
    // credential anywhere, the machine's own processes publish and nobody
    // else does.
    let mut authorizer = StaticAuthorizer::new().loopback_free(!config.rtsp.local_auth || credential.is_none());
    if let Some((user, password)) = credential {
        authorizer = authorizer.with_publish(Credential::new(user, password));
    }
    let defaults = IngestConfig::default();
    let settings = IngestConfig {
        max_publishers: publish.max_publishers.unwrap_or(defaults.max_publishers),
        max_per_address: publish.max_per_address.unwrap_or(defaults.max_per_address),
        override_publisher: publish.override_publisher,
        ..defaults
    }
    .with_policy(RTSP, publish.policy)
    // Into the streams that exist, as go2rtc's `POST /api/stream.ts?dst=`.
    .with_policy(oxrtc_api::INGEST_PROTOCOL, PublishPolicy::Streams)
    // And a WebRTC publisher's, go2rtc's rule too: a name the file does not
    // declare is `404` (MediaMTX makes a path).
    .with_policy(WHIP, PublishPolicy::Streams);
    Ingest::builder(hub.clone()).config(settings).authorizer(Arc::new(Gate(authorizer))).build()
}

/// What the RTSP server is given: the registry when `rtsp.publish` lets
/// clients in, none otherwise (an `ANNOUNCE` is then refused as before).
pub(crate) fn rtsp_ingest(config: &Config, ingest: &Arc<Ingest>) -> Option<Arc<Ingest>> {
    (config.rtsp.publish.policy != PublishPolicy::Off).then(|| ingest.clone())
}

#[cfg(test)]
#[path = "ingest_tests.rs"]
mod tests;
