//! The registry of the clients that publish into a stream (F13P2, D182): built
//! from `rtsp.publish*` when the file lets anything publish, handed to the
//! RTSP server for its `ANNOUNCE`s, and the one other protocols' servers
//! (RTMP, WHIP, SRT) take when they come.

use std::sync::Arc;

use oxrtc_api::config::Config;
use oxrtc_core::{Credential, Hub, Ingest, IngestConfig, PublishPolicy, StaticAuthorizer};

/// The protocol's name in the registry's policies.
const RTSP: &str = "rtsp";

/// The registry for `config`, or `None` while every protocol's policy is
/// `off` (nothing opens until the file says so, D28).
pub(crate) fn build(config: &Config, hub: &Arc<Hub>) -> Option<Arc<Ingest>> {
    let publish = &config.rtsp.publish;
    if publish.policy == PublishPolicy::Off {
        return None;
    }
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
    .with_policy(RTSP, publish.policy);
    Some(Ingest::builder(hub.clone()).config(settings).authorizer(Arc::new(authorizer)).build())
}

#[cfg(test)]
#[path = "ingest_tests.rs"]
mod tests;
