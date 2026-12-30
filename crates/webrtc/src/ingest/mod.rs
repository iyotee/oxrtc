//! WebRTC ingest (WHIP): a publisher's offer is answered, and what it sends
//! feeds a stream of the hub.
//!
//! [`WebRtcServer::accept_publisher`] shares the server's machinery with the
//! viewers (the one UDP socket, the ICE-TCP listener, the demux by ICE user
//! name and address, the candidates, the session resource that `PATCH` and
//! `DELETE` reach), and counts apart what a publisher costs
//! ([`PublishConfig`]). The core's [`Ingest`] decides who may publish into
//! what ([`Ingest::check`], [`Ingest::claim`]); this crate decides what a
//! publisher's offer means and keeps its session alive.
//!
//! **Order of an answer**, so that a refusal changes nothing: the credential and
//! the name ([`Ingest::check`], no side effect), the offer's size and lines,
//! a place among the publishers, the offer read and answered by str0m, and
//! only then the stream taken ([`Ingest::claim`]: an earlier publisher is
//! replaced, or `AlreadyPublishing` when overriding is off).
//!
//! **What is received**: H.264 (every profile), H.265, Opus, PCMA and PCMU, in
//! that order of preference - the answer lists them so, whatever the offer's
//! order (Edge offers VP8 first and publishes what the answer lists first;
//! MediaMTX answers in the offer's order and gets VP8, go2rtc registers H.264
//! first and gets H.264: oxrtc picks H.264 because every reader of oxrtc plays
//! it, D-recorded in DECISIONS.md). The frames are str0m's reassembled units;
//! [`crate::client::frames::Publisher`] (shared with the pulled WebRTC
//! source) turns them into the core's frames and announces the tracks.

mod feed;
mod limits;
pub(crate) mod offer;
mod rate;
pub(crate) mod rewrite;
mod session;
mod stats;

use std::sync::Arc;

use oxrtc_core::{Ingest, PublishRefusal, PublishRequest};
use str0m::change::SdpOffer;
use tracing::info;

pub(crate) use limits::Publishers;
pub use limits::{DEFAULT_MAX_PUBLISHERS, DEFAULT_MAX_PUBLISHERS_PER_IP, DEFAULT_PUBLISH_MAX_MBPS, PublishConfig};
pub use offer::MAX_PUBLISH_OFFER_BYTES;
pub(crate) use stats::Publication;
pub use stats::{PublisherState, PublisherStats, TrackStats};

use crate::candidates::{offer_addresses, readable};
use crate::client::codecs::config_for;
use crate::client::frames::Publisher;
use crate::negotiate::negotiate;
use crate::registry::Session;
use crate::resource::{Answered, new_resource_id, offer_ufrag};
use crate::server::{ICE_SETTLE, Shared};
use crate::{WebRtcServer, WhepError};

/// Why a publisher's offer was not answered.
#[derive(Debug, thiserror::Error)]
pub enum PublishOfferError {
    /// Not a usable SDP offer.
    #[error("bad offer: {0}")]
    BadOffer(String),
    /// The offer is longer than [`MAX_PUBLISH_OFFER_BYTES`].
    #[error("offer longer than {MAX_PUBLISH_OFFER_BYTES} bytes")]
    TooLarge,
    /// No line of the offer sends a codec this server receives.
    #[error("{0}")]
    NoUsableTrack(String),
    /// The credential, the name or the stream's rules refused the publisher.
    #[error("{0}")]
    Refused(PublishRefusal),
    /// `webrtc.max_publishers` or `webrtc.max_publishers_per_ip` reached; the
    /// text names the key.
    #[error("too many publishers: {0}")]
    TooMany(&'static str),
    /// Anything else (the server is shutting down...).
    #[error("internal error: {0}")]
    Internal(String),
}

impl From<WhepError> for PublishOfferError {
    fn from(error: WhepError) -> Self {
        match error {
            WhepError::BadOffer(reason) => Self::BadOffer(reason),
            other => Self::Internal(other.to_string()),
        }
    }
}

impl WebRtcServer {
    /// Answers a publisher's offer (WHIP) for the stream `request` names: the
    /// credential and the name are checked by `ingest`, the offer is read and
    /// answered, the stream is taken for the publisher, and its session runs
    /// until it ends (a `DELETE`, a replacement, silence, the stop of the
    /// server).
    ///
    /// The answer is complete (every candidate in it); the id of the session
    /// resource is [`Answered::resource`], and [`Self::trickle`] and
    /// [`Self::close`] reach it as they reach a viewer's.
    pub async fn accept_publisher(
        &self,
        ingest: &Arc<Ingest>,
        request: &PublishRequest<'_>,
        offer_sdp: &str,
        user_agent: Option<&str>,
    ) -> Result<Answered, PublishOfferError> {
        let shared: &Arc<Shared> = &self.shared;
        if shared.cancel.is_cancelled() {
            return Err(PublishOfferError::Internal("server stopped".into()));
        }
        if offer_sdp.len() > MAX_PUBLISH_OFFER_BYTES {
            return Err(PublishOfferError::TooLarge);
        }
        // The credential and the name first: what the caller may not know is not told.
        let admission = ingest.check(request).map_err(PublishOfferError::Refused)?;
        if offer::media_lines(offer_sdp) > offer::MAX_PUBLISH_LINES {
            return Err(PublishOfferError::BadOffer(format!("more than {} media lines", offer::MAX_PUBLISH_LINES)));
        }
        let place = shared.publishers.reserve(request.peer.ip()).map_err(PublishOfferError::TooMany)?;
        let offer = SdpOffer::from_sdp_string(&readable(offer_sdp))
            .map_err(|_| PublishOfferError::BadOffer("the SDP cannot be parsed".into()))?;
        let read = offer::read(&offer);
        if !read.usable() {
            return Err(PublishOfferError::NoUsableTrack(read.mismatch()));
        }
        // Lines that send nothing this server receives are answered refused, and the
        // ones that send are read as sending only: the answer receives (`rewrite.rs`).
        let answered_offer = rewrite::for_str0m(offer_sdp, &read.refused);
        let offer = SdpOffer::from_sdp_string(&readable(&answered_offer))
            .map_err(|_| PublishOfferError::BadOffer("the SDP cannot be parsed".into()))?;
        let peer_ips = offer_addresses(offer_sdp);
        shared.ice.settle(ICE_SETTLE.min(shared.config.answer_timeout)).await;
        let local = shared.local_candidates();
        let config = config_for(&crate::client::codecs::ACCEPTED, crate::client::codecs::Role::Answer)
            .set_stats_interval(Some(crate::client::stats::INTERVAL))
            .set_ice_lite(local.host_only())
            .set_crypto_provider(shared.crypto.clone())
            .set_dtls_cert(shared.cert.clone());
        let (rtc, answer) = negotiate(config, &local, offer)?;
        let no_random = || PublishOfferError::Internal("no random bytes".into());
        let resource = new_resource_id().ok_or_else(no_random)?;
        // The stream is taken now, so a second publisher is refused at once when
        // overriding is off, and takes the place over when it is on; a session
        // that never connects gives it back at `handshake_timeout`.
        let lease = ingest.claim(admission).map_err(PublishOfferError::Refused)?;
        let publisher = Publisher::new(lease.sink().clone(), shared.config.publish.track_gather_timeout);
        let id = shared.next_session_id();
        let publication = Arc::new(Publication::new(id, Some(request.peer), user_agent, lease.stream_name()));
        let session = Arc::new(
            Session::new(id, rtc, shared.cancel.child_token(), local.host.clone(), local.tcp.clone())
                .with_resource(resource.clone(), offer_ufrag(offer_sdp))
                .with_offer(&answered_offer)
                .publishing(publication.clone()),
        );
        shared.register_publisher(session.clone());
        if !local.relayed.is_empty() {
            for outgoing in shared.ice.permit(&peer_ips) {
                outgoing.send().await;
            }
        }
        info!(
            session = id,
            stream = lease.stream_name(),
            agent = user_agent.unwrap_or("-"),
            lines = read.lines.len(),
            "webrtc publisher negotiated"
        );
        let rate = rate::Rate::new(shared.config.publish.max_mbps);
        let run = session::Run {
            shared: shared.clone(),
            session,
            lease,
            publisher,
            videos: read.videos(),
            lines: read.lines.len(),
            rate,
            publication,
            place,
        };
        tokio::spawn(session::run(run));
        let answer = rewrite::refuse_data(&answer.to_sdp_string());
        let sdp = rewrite::cap_video(&answer, shared.config.publish.max_mbps);
        Ok(Answered { sdp, resource, mic: None })
    }

    /// Publishers connected or connecting now.
    pub fn publisher_count(&self) -> usize {
        self.shared.publishers.live()
    }

    /// Every publisher's session with what it has received, oldest first: the
    /// listing of the API, the sessions of the control API and the metrics.
    pub fn publishers(&self) -> Vec<PublisherStats> {
        self.shared.registry().publications().iter().map(|p| p.snapshot()).collect()
    }
}
