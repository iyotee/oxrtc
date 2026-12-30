//! The publisher backend of the API (WHIP and `/api/ws?dst=`): the offer goes
//! to the WebRTC ingest engine (`WebRtcServer::accept_publisher`), through the
//! registry of publishers ([`crate::ingest`]).

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use oxrtc_api::{Answered, IceRestart, PublishError, PublishVia, PublisherAnswerer, ResourceError};
use oxrtc_core::spec::redact;
use oxrtc_core::{BoxFuture, Ingest, PublishRefusal, PublishRequest, Stream};
use oxrtc_webrtc::{PublishOfferError, WebRtcServer};

use crate::backends::{resource_error, trickle};
use crate::ingest::WHIP;

/// The publishers of the server.
pub struct Publishers(pub Arc<WebRtcServer>, pub Arc<Ingest>);

/// The engine's refusal as the API answers it. A limit keeps being `503`
/// whichever of the two counted it (the server's or the registry's).
fn publish_error(error: PublishOfferError) -> PublishError {
    match error {
        PublishOfferError::BadOffer(reason) => PublishError::BadOffer(redact(&reason)),
        PublishOfferError::TooLarge => PublishError::BadOffer(error.to_string()),
        PublishOfferError::NoUsableTrack(reason) => PublishError::NoUsableTrack(redact(&reason)),
        PublishOfferError::Refused(PublishRefusal::AlreadyPublishing) => PublishError::AlreadyPublishing,
        PublishOfferError::Refused(
            PublishRefusal::TooManyPublishers
            | PublishRefusal::TooManyFromAddress
            | PublishRefusal::TooManyStreams
            | PublishRefusal::TooManySources,
        )
        | PublishOfferError::TooMany(_) => PublishError::Busy,
        PublishOfferError::Refused(refusal) => PublishError::Internal(refusal.to_string()),
        PublishOfferError::Internal(reason) => PublishError::Internal(redact(&reason)),
    }
}

impl PublisherAnswerer for Publishers {
    fn accept(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        remote: Option<SocketAddr>,
        user_agent: Option<String>,
        _via: PublishVia,
    ) -> BoxFuture<'static, Result<Answered, PublishError>> {
        let (server, ingest) = (self.0.clone(), self.1.clone());
        Box::pin(async move {
            let request = PublishRequest {
                protocol: WHIP,
                path: stream.name(),
                // A caller whose address is unknown is counted as one address.
                peer: remote.unwrap_or_else(|| SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))),
                // The API has checked who publishes before it calls here.
                credentials: None,
            };
            let answered = server.accept_publisher(&ingest, &request, &offer_sdp, user_agent.as_deref()).await;
            let answered = answered.map_err(publish_error)?;
            // A publisher has no microphone line: its sound is one of its tracks.
            Ok(Answered { sdp: answered.sdp, resource: answered.resource, mic: None })
        })
    }

    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>> {
        let server = self.0.clone();
        Box::pin(async move { trickle(&server, &resource, &fragment).await })
    }

    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>> {
        let server = self.0.clone();
        Box::pin(async move { server.close(&resource).await.map_err(resource_error) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_registry_and_a_full_server_are_both_busy_and_a_taken_stream_is_a_conflict() {
        for full in [
            PublishOfferError::TooMany("webrtc.max_publishers"),
            PublishOfferError::Refused(PublishRefusal::TooManyPublishers),
            PublishOfferError::Refused(PublishRefusal::TooManyFromAddress),
        ] {
            assert_eq!(publish_error(full), PublishError::Busy);
        }
        let taken = PublishOfferError::Refused(PublishRefusal::AlreadyPublishing);
        assert_eq!(publish_error(taken), PublishError::AlreadyPublishing);
        assert_eq!(
            publish_error(PublishOfferError::TooLarge),
            PublishError::BadOffer("offer longer than 131072 bytes".into())
        );
    }
}
