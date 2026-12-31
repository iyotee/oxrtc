//! WHEP as a client (F29 WH2): the signalling of `whep://`, `wheps://` and
//! `webrtc:http(s)://`, equal to MediaMTX's `whep://` source and to go2rtc's
//! `webrtc:` one and better than both where they are silent or lenient.
//!
//! The exchange, in order:
//!
//! 1. `OPTIONS`, whose failure is tolerated (go2rtc answers `204` and nothing
//!    else): `Access-Control-Allow-Methods` listing `PATCH` turns trickle on
//!    (`#trickle=auto`), and `Link: <...>; rel="ice-server"` headers become the
//!    session's ICE servers ([`super::link`]).
//! 2. `POST application/sdp`: the offer at once when trickling, else the
//!    complete offer after the gathering bound. `Authorization` is the
//!    `#token` as a bearer, else the address's user and password as Basic,
//!    else what `#header=` sets. `201` and `application/sdp` expected; a `200`
//!    or an untyped SDP is taken too ([`super::whep_wire::answer_of`]).
//! 3. The resource named by `Location` (which must stay on the authority that
//!    answered) is where candidates are trickled (`PATCH
//!    application/trickle-ice-sdpfrag`, `If-Match` the `ETag`, `204` expected,
//!    at most [`MAX_PATCHES`], never asked again after a `405` or `501`) and
//!    where the session ends (`DELETE`, bounded, also when the run fails after
//!    the `POST`, when the answer is refused and when the source is stopped
//!    before the exchange is over). A resource on another host than the one
//!    written (`#redirect=any`) is spoken to without the credentials.
//! 4. The HTTP is [`oxrtc_rest`]'s: [`MAX_ANSWER_BYTES`] of answer,
//!    [`REQUEST_TIMEOUT`] a request, three redirects that stay on the host the
//!    operator wrote (`#redirect=any` follows another, without the
//!    credentials), the certificate verified against the system's roots
//!    unless `#insecure` or pinned by `#fingerprint=`.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, LocalCandidate, LocalCandidates, PeerConnector, PeerError, PeerMedia, SpecError,
};
use oxrtc_rest::{HeaderValue, RequestBuilder, RestResponse, header, same_host};
use tokio::time::timeout;
use tracing::debug;
use url::Url;

use super::dialect::{CLOSE_BOUND, Dialect, DialectRequest, DialectSession, Signalled};
use super::http::Http;
use super::link::ice_servers;
use super::spec::{PullOptions, Trickle};
use super::whep_wire::{
    Answer, allows_patch, answer_of, resolve_location, transport, trickle_fragment, with_candidates,
};

/// Longest answer to any request, in bytes (MediaMTX reads the same).
pub const MAX_ANSWER_BYTES: usize = 128 * 1024;
pub use super::http::{MAX_REDIRECTS, REQUEST_TIMEOUT};
/// Trickle `PATCH`es of one session (the server side's own bound).
pub const MAX_PATCHES: usize = 64;

/// WHEP over HTTP(S).
pub struct Whep;

impl Dialect for Whep {
    fn name(&self) -> &'static str {
        "whep"
    }

    fn fragments(&self) -> &'static [&'static str] {
        &["redirect"]
    }

    fn validate(&self, options: &PullOptions) -> Result<(), SpecError> {
        match options.spec().fragment("redirect") {
            None | Some("same" | "any") => Ok(()),
            Some(_) => Err(SpecError::Invalid("#redirect is same (the default) or any".to_owned())),
        }
    }

    fn connect(
        &self,
        request: DialectRequest,
        connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>> {
        Box::pin(establish(request, connector))
    }
}

/// What `OPTIONS` told: whether `PATCH` is taken and the ICE servers offered.
#[derive(Default)]
struct Probe {
    patch: bool,
    servers: Vec<oxrtc_core::IceServer>,
}

async fn probe(http: &Http, url: &str) -> Probe {
    let Ok(request) = http.client.options(url) else { return Probe::default() };
    let response = match http.with_headers(request).send().await {
        Ok(response) if matches!(response.status, 200 | 204) => response,
        Ok(response) => {
            debug!(status = response.status, "the WHEP server does not answer OPTIONS; going on without it");
            return Probe::default();
        }
        Err(error) => {
            debug!(%error, "OPTIONS failed; going on without it");
            return Probe::default();
        }
    };
    let named = |name: &'static str| response.headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name));
    Probe {
        patch: named("access-control-allow-methods").any(|(_, v)| allows_patch(v)),
        servers: ice_servers(named("link").map(|(_, v)| v.as_str())),
    }
}

/// The session resource a server named: where it ends.
struct Resource {
    http: Arc<Http>,
    location: String,
    /// Whether the source's credentials go to it: only when the offer was
    /// answered by the host written. `#redirect=any` follows the offer to
    /// another one without them, and that host's resource gets none either.
    credentials: bool,
}

impl Resource {
    fn headed<'a>(&self, request: RequestBuilder<'a>) -> RequestBuilder<'a> {
        if self.credentials { self.http.with_headers(request) } else { request }
    }

    /// `DELETE`s it. `200`, `204` and `404` (already gone) are the answers
    /// that mean it is over; nothing else is an error for the caller, which
    /// has nothing left to do about it.
    async fn delete(&self) {
        let Ok(request) = self.http.client.delete(&self.location) else { return };
        match self.headed(request).send().await {
            Ok(response) if matches!(response.status, 200 | 204 | 404) => {}
            Ok(response) => debug!(status = response.status, "the server did not take the DELETE of the session"),
            Err(error) => debug!(%error, "the DELETE of the session failed"),
        }
    }
}

/// Ends the resource of a session that is dropped before it was handed over
/// (the source was stopped while the exchange was running).
struct Unfinished(Option<Arc<Resource>>);

impl Unfinished {
    fn finish(&mut self) -> Option<Arc<Resource>> {
        self.0.take()
    }

    async fn delete_now(&mut self) {
        if let Some(resource) = self.0.take() {
            let _ = timeout(CLOSE_BOUND, resource.delete()).await;
        }
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(resource) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                let _ = timeout(CLOSE_BOUND, resource.delete()).await;
            });
        }
    }
}

/// The offer's `POST`: what the server answered, and the session resource it
/// named. An answer that is refused still ends the session it may have opened.
async fn post_offer(http: &Arc<Http>, url: &str, offer: &str) -> Result<(Answer, Option<Arc<Resource>>), PeerError> {
    let request = http
        .client
        .post(url)
        .and_then(|r| http.with_headers(r).raw_body("application/sdp", offer.as_bytes().to_vec()))
        .map_err(|e| transport(e, "the offer"))?;
    let RestResponse { status, headers, body, url: answered } =
        request.send().await.map_err(|e| transport(e, "the offer"))?;
    let first = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    let credentials = matches!((Url::parse(url), Url::parse(&answered)), (Ok(a), Ok(b)) if same_host(&a, &b));
    let resource = |location: String| Arc::new(Resource { http: http.clone(), location, credentials });
    match answer_of(status, first("content-type"), first("location"), first("etag"), &body, &answered) {
        Ok(mut answer) => {
            let resource = answer.location.take().map(resource);
            Ok((answer, resource))
        }
        Err(error) => {
            let opened = first("location").filter(|_| matches!(status, 200 | 201));
            if let Some(location) = opened.and_then(|l| resolve_location(&answered, l).ok()) {
                Unfinished(Some(resource(location))).delete_now().await;
            }
            Err(error)
        }
    }
}

/// The offer with every candidate gathered within `bound`, for a server that
/// does not trickle: the candidates the offer lacks are written into it.
pub(crate) async fn complete(offer: String, candidates: &mut LocalCandidates, bound: Duration) -> String {
    let mut lines = Vec::new();
    let gather = async {
        while let Some(next) = candidates.recv().await {
            match next {
                LocalCandidate::Line(line) => lines.push(line),
                LocalCandidate::End => break,
            }
        }
    };
    let _ = timeout(bound, gather).await;
    with_candidates(&offer, &lines)
}

/// Sends the candidates that appear after the offer to the resource, one
/// `PATCH` each, until the session ends or the server says it takes no more.
async fn trickle(
    resource: Arc<Resource>,
    etag: String,
    offer: String,
    mut candidates: LocalCandidates,
    stop: CancellationToken,
) {
    let Ok(etag) = HeaderValue::from_str(&etag) else { return };
    let mut sent = 0;
    loop {
        let next = tokio::select! {
            biased;
            () = stop.cancelled() => return,
            next = candidates.recv() => next,
        };
        let Some(LocalCandidate::Line(line)) = next else {
            if next.is_none() {
                return;
            }
            continue;
        };
        if offer.contains(&line) {
            continue;
        }
        if sent == MAX_PATCHES {
            debug!("the trickle bound of {MAX_PATCHES} PATCHes is reached; the rest of the candidates are not sent");
            return;
        }
        let Some(fragment) = trickle_fragment(&offer, &line) else { return };
        sent += 1;
        let http = &resource.http;
        let Ok(request) = http.client.patch(&resource.location) else { return };
        let request = resource
            .headed(request)
            .header(header::IF_MATCH, etag.clone())
            .raw_body("application/trickle-ice-sdpfrag", fragment.into_bytes());
        let Ok(request) = request else { return };
        match request.send().await {
            Ok(response) if matches!(response.status, 200 | 204) => {}
            Ok(response) if matches!(response.status, 405 | 501) => {
                debug!(status = response.status, "the server takes no trickled candidates; they ride the offer only");
                return;
            }
            Ok(response) => {
                debug!(status = response.status, "a trickled candidate was refused; no more are sent");
                return;
            }
            Err(error) => {
                debug!(%error, "a trickled candidate was not delivered; no more are sent");
                return;
            }
        }
    }
}

async fn establish(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    let DialectRequest { url, options, mut config, sink, cancel } = request;
    let (http, url) = Http::new(&options, &url, MAX_ANSWER_BYTES, REQUEST_TIMEOUT)?;
    let http = Arc::new(http);
    let offered = probe(&http, &url).await;
    config.ice_servers.extend(offered.servers);
    let trickling = match options.trickle {
        Trickle::On => true,
        Trickle::Off => false,
        Trickle::Auto => offered.patch,
    };
    let gather = config.timeouts.stun_gather;
    let session = connector.open(config, sink, cancel.child_token())?;
    let media: Vec<PeerMedia> = options.offer_media();
    let mut offer = session.offer(&media).await?;
    let mut candidates = session.local_candidates();
    if !trickling {
        offer = complete(offer, &mut candidates, gather).await;
    }
    let (answer, resource) = post_offer(&http, &url, &offer).await?;
    let mut unfinished = Unfinished(resource.clone());
    if let Err(error) = session.accept_answer(&answer.sdp).await {
        unfinished.delete_now().await;
        return Err(error);
    }
    let stop = cancel.child_token();
    if let (true, Some(resource), Some(etag)) = (trickling, resource, answer.etag) {
        tokio::spawn(trickle(resource, etag, offer, candidates, stop.clone()));
    }
    let resource = unfinished.finish();
    let ended = Mutex::new(Some(stop));
    let session = Signalled::new(session, async move {
        if let Some(stop) = ended.lock().unwrap_or_else(PoisonError::into_inner).take() {
            stop.cancel();
        }
        if let Some(resource) = resource {
            resource.delete().await;
        }
    });
    Ok(Arc::new(session) as Arc<dyn DialectSession>)
}

#[cfg(test)]
#[path = "whep_tests.rs"]
mod tests;
