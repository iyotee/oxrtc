//! The publisher backend of the API (WHIPR1's trait, WHIPR2's socket) until
//! the WebRTC ingest engine (WHIPE2, `crates/webrtc/src/ingest/`) exists: it
//! answers every offer that it is not supported yet, so that `/api/ws?dst=`
//! and WHIP say so instead of pretending. Whoever lands second wires
//! `WebRtcServer::accept_publisher` in place of this type.

use std::net::SocketAddr;
use std::sync::Arc;

use oxrtc_api::{Answered, IceRestart, PublishError, PublishVia, PublisherAnswerer, ResourceError};
use oxrtc_core::{BoxFuture, Stream};

/// What a publisher is told while no ingest engine is behind the API.
pub const NOT_YET: &str = "publishing over WebRTC is not supported by this server yet";

/// Answers `501`-like errors to every publisher.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoPublishers;

impl PublisherAnswerer for NoPublishers {
    fn accept(
        &self,
        _stream: Arc<Stream>,
        _offer_sdp: String,
        _remote: Option<SocketAddr>,
        _user_agent: Option<String>,
        _via: PublishVia,
    ) -> BoxFuture<'static, Result<Answered, PublishError>> {
        Box::pin(async { Err(PublishError::Unsupported(NOT_YET.to_owned())) })
    }

    fn trickle(
        &self,
        _resource: String,
        _fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>> {
        Box::pin(async { Err(ResourceError::NotFound) })
    }

    fn close(&self, _resource: String) -> BoxFuture<'static, Result<(), ResourceError>> {
        Box::pin(async { Err(ResourceError::NotFound) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_session_exists_to_trickle_to_or_close() {
        assert_eq!(NoPublishers.trickle("x".into(), String::new()).await, Err(ResourceError::NotFound));
        assert_eq!(NoPublishers.close("x".into()).await, Err(ResourceError::NotFound));
    }
}
