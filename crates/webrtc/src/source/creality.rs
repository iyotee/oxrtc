//! A Creality printer's camera as a source (F29 WH3): `webrtc:http://printer:
//! 8000/call/webrtc_local#format=creality`, go2rtc's `crealityClient`, with
//! the failures it leaves silent given a class.
//!
//! The exchange is one request: the complete offer (video, receive only, the
//! candidates gathered within the source's bound written into it) goes as the
//! base64 of `{"type":"offer","sdp":...}` with `Content-Type: plain/text`
//! (the printer's own spelling), and the answer is that envelope back
//! ([`super::creality_wire`]). The SDP is repaired there (the first payload
//! type and every `x-google` attribute of the first media section go: a pion
//! quirk of the printer's firmware) and then applied.
//!
//! The printer has no session resource: nothing is closed at the peer, and the
//! peer connection's end is the session's end. Credentials: `#token` as a
//! bearer, the address's user and password as Basic, `#header=` as written;
//! the certificate of an `https` address is verified unless `#insecure` or
//! pinned. go2rtc follows Go's ten redirects and checks no status; here a
//! status other than success is classed like every pulled source's, and the
//! redirects are [`super::http`]'s.

use std::sync::Arc;

use oxrtc_core::{BoxFuture, MediaKind, PeerConnector, PeerError, SpecError};
use oxrtc_rest::RestResponse;
use tracing::debug;

use super::creality_wire::{MAX_ENVELOPE_BYTES, answer_sdp, offer_body, repair};
use super::dialect::{Dialect, DialectRequest, DialectSession, Signalled};
use super::http::Http;
use super::spec::PullOptions;
use super::whep::complete;
use super::whep_wire::{refusal, transport};

/// The `Content-Type` of the offer: the printer's, `plain/text`, which is not
/// a registered type and is what go2rtc sends.
pub const OFFER_CONTENT_TYPE: &str = "plain/text";

/// A Creality printer's WebRTC endpoint.
pub struct Creality;

impl Dialect for Creality {
    fn name(&self) -> &'static str {
        "creality"
    }

    fn fragments(&self) -> &'static [&'static str] {
        &["redirect"]
    }

    fn validate(&self, options: &PullOptions) -> Result<(), SpecError> {
        match options.spec().fragment("redirect") {
            None | Some("same" | "any") => {}
            Some(_) => return Err(SpecError::Invalid("#redirect is same (the default) or any".to_owned())),
        }
        if options.offer_media().iter().all(|m| m.kind != MediaKind::Video) {
            return Err(SpecError::Invalid(
                "a creality printer is pulled for its video: #media=audio leaves none".to_owned(),
            ));
        }
        Ok(())
    }

    fn connect(
        &self,
        request: DialectRequest,
        connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>> {
        Box::pin(establish(request, connector))
    }
}

async fn establish(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    let DialectRequest { url, options, config, sink, cancel } = request;
    let handshake = config.timeouts.handshake;
    let gather = config.timeouts.stun_gather;
    let (http, url) = Http::new(&options, &url, MAX_ENVELOPE_BYTES, handshake)?;
    let session = connector.open(config, sink, cancel.child_token())?;
    // Video only, whatever the operator's other options say of audio: the
    // printer has none to give.
    let media: Vec<_> = options.offer_media().into_iter().filter(|m| m.kind == MediaKind::Video).collect();
    let offer = session.offer(&media).await?;
    let mut candidates = session.local_candidates();
    let offer = complete(offer, &mut candidates, gather).await;
    let post = http
        .client
        .post(&url)
        .and_then(|r| http.with_headers(r).raw_body(OFFER_CONTENT_TYPE, offer_body(&offer).into_bytes()))
        .map_err(|e| transport(e, "the offer"))?;
    let RestResponse { status, body, .. } = post.send().await.map_err(|e| transport(e, "the offer"))?;
    if !(200..300).contains(&status) {
        return Err(refusal(status, "the offer"));
    }
    let repaired = repair(&answer_sdp(&body)?)?;
    if repaired.skipped.is_some() || repaired.removed > 0 {
        debug!(removed = repaired.removed, "the printer's answer was repaired before it was applied");
    }
    session.accept_answer(&repaired.sdp).await?;
    Ok(Arc::new(Signalled::without_close(session)) as Arc<dyn DialectSession>)
}

#[cfg(test)]
#[path = "creality_tests.rs"]
mod tests;
