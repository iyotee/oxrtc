//! The server: its shared UDP socket, its ICE-TCP listener, its ICE
//! servers, and the answer to an offer.

use std::borrow::Cow;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_core::video_fallback::{self, Untaken};
use oxrtc_core::{
    CancellationToken, ConsumerTag, MediaKind, PerIpLimit, Stream, SubscribeError, Subscription, TrackInfo, Unheard,
};
use str0m::change::SdpOffer;
use str0m::config::DtlsCert;
use str0m::crypto::CryptoProvider;
use str0m::media::Mid;
use tokio::net::UdpSocket;
use tracing::{info, warn};

use crate::candidates::{LocalCandidates, host_candidates, offer_addresses, readable};
use crate::mic::{MicOutcome, MicRx};
use crate::mic_sdp::{only_codec, refuse_lines, without_msid};
use crate::mismatch::not_matched;
use crate::msid::{new_stream_id, one_stream};
use crate::names::{Extras, REFRESH};
use crate::negotiate::{negotiate, outputs, rtc_config};
use crate::offer::{OfferedCodecs, parse_offer};
use crate::payload::choose;
use crate::registry::{Registry, Session, UNHEARD_MIN_AGE, Via};
use crate::resource::{Answered, ResourceError, new_resource_id, offer_ufrag};
use crate::restart::IceRestart;
use crate::session;
use crate::socket::{bind_udp_in, receive_loop};
use crate::tcp::TcpEgress;
use crate::turn::servers::{IceServer, IceServers, IceSummary};
use crate::turn_rest;
use crate::{WebRtcConfig, WhepError};

/// How long an offer answered right after startup waits for the ICE
/// servers' first answers (a TURN allocation takes two round trips).
pub(crate) const ICE_SETTLE: Duration = Duration::from_secs(2);

/// How long the answer waits for the speaker's formats before it refuses a
/// page's microphone (the viewer's own subscription runs meanwhile).
const MIC_DECIDE: Duration = Duration::from_secs(5);

/// How often [`WebRtcServer::stopped`] looks.
const STOP_POLL: Duration = Duration::from_millis(5);

/// Who holds the UDP socket once every task has ended: the server, and its
/// ICE servers, which keep it for the STUN probes a later
/// [`WebRtcServer::set_ice_servers`] may start (`IceServers::start`). Each
/// running probe holds it once more.
const SOCKET_HOLDERS_AT_REST: usize = 2;

pub(crate) struct Shared {
    pub(crate) socket: Arc<UdpSocket>,
    pub(crate) local: SocketAddr,
    pub(crate) config: WebRtcConfig,
    pub(crate) registry: Mutex<Registry>,
    pub(crate) per_ip: PerIpLimit,
    /// The microphones of one address's pages (`talk.max_per_ip`).
    pub(crate) mic_per_ip: PerIpLimit,
    next_id: AtomicU64,
    pub(crate) crypto: Arc<CryptoProvider>,
    pub(crate) cert: DtlsCert,
    /// Publishers (WHIP), counted apart from the viewers' sessions.
    pub(crate) publishers: crate::ingest::Publishers,
    pub(crate) cancel: CancellationToken,
    pub(crate) ice: IceServers,
    pub(crate) tcp: Option<Arc<TcpEgress>>,
    /// `webrtc.candidates` by kind: addresses, names, `stun:`.
    extras: Extras,
    /// The names of `extras` as they resolved last, as `ip:port`.
    resolved: Mutex<Vec<String>>,
}

impl Shared {
    /// The next session id.
    pub(crate) fn next_session_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// The candidates an answer offers now.
    pub(crate) fn local_candidates(&self) -> LocalCandidates {
        let mapped = self.ice.reflexive();
        let mut written = self.extras.addresses.clone();
        written.extend(self.resolved.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().cloned());
        // go2rtc's `stun:8555`: the public address of the STUN servers, at the port written.
        for port in &self.extras.stun {
            for ip in mapped
                .iter()
                .map(SocketAddr::ip)
                .filter(|ip| !ip.is_loopback())
                .collect::<std::collections::BTreeSet<_>>()
            {
                written.push(SocketAddr::new(ip, port.unwrap_or(self.local.port())).to_string());
            }
        }
        let host = host_candidates(self.local, &written, &self.config.filters);
        let tcp = self.tcp.as_ref().map(|t| t.local_addr().port());
        LocalCandidates::gather(host, self.local.port(), tcp, &mapped, self.ice.relayed())
            .networks(&self.config.filters)
    }

    /// Resolves the names of `webrtc.candidates` again.
    async fn resolve_names(&self) {
        if self.extras.names.is_empty() {
            return;
        }
        let found = crate::names::resolve(&self.extras.names, self.local.port()).await;
        let mut resolved = self.resolved.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::names::report(&resolved, &found);
        *resolved = found;
    }
}

/// The WebRTC egress: one UDP socket, any number of sessions up to the limit.
pub struct WebRtcServer {
    pub(crate) shared: Arc<Shared>,
}

impl Drop for WebRtcServer {
    fn drop(&mut self) {
        self.shared.cancel.cancel();
    }
}

impl std::fmt::Debug for WebRtcServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebRtcServer").field("local", &self.shared.local).finish()
    }
}

impl WebRtcServer {
    /// Binds the UDP socket (and the ICE-TCP listener, when enabled: a
    /// listener that cannot bind is warned about, and only TCP is lost),
    /// starts the receive loops and the ICE servers' tasks, which stop (and
    /// every session with them) when `cancel` fires.
    pub async fn bind(config: WebRtcConfig, cancel: CancellationToken) -> io::Result<Self> {
        let socket = Arc::new(bind_udp_in(config.listen, config.filters.udp_ports)?);
        let local = socket.local_addr()?;
        let crypto = Arc::new(str0m::crypto::from_feature_flags());
        let cert = crypto
            .dtls_provider
            .generate_certificate()
            .ok_or_else(|| io::Error::other("the crypto provider cannot generate a DTLS certificate"))?;
        let tcp = match config.tcp {
            // The UDP port, unless the system chose it (then its own).
            true => {
                let port = if config.listen.port() == 0 { 0 } else { local.port() };
                let listen = SocketAddr::new(config.listen.ip(), port);
                match TcpEgress::bind(listen, config.max_sessions, config.max_sessions_per_ip).await {
                    Ok(bound) => Some(bound),
                    Err(error) => {
                        warn!(%listen, %error, "webrtc tcp not available; UDP only");
                        None
                    }
                }
            }
            false => None,
        };
        let per_ip = PerIpLimit::new(config.max_sessions_per_ip);
        let mic_per_ip = PerIpLimit::new(config.microphone_max_per_ip);
        let publishers =
            crate::ingest::Publishers::new(config.publish.max_publishers, config.publish.max_publishers_per_ip);
        // A child: dropping the server stops it without cancelling the caller.
        let stop = cancel.child_token();
        let ice = IceServers::new(&config.ice_servers, &stop);
        let extras = Extras::of(&config.candidates);
        if !extras.stun.is_empty() && !config.ice_servers.iter().any(|s| s.urls.iter().any(|u| u.starts_with("stun"))) {
            warn!("webrtc.candidates has a stun: candidate and webrtc.ice_servers no STUN server: it is left out");
        }
        let shared = Arc::new(Shared {
            socket,
            local,
            config,
            registry: Mutex::new(Registry::default()),
            per_ip,
            mic_per_ip,
            next_id: AtomicU64::new(1),
            crypto,
            cert,
            publishers,
            cancel: stop,
            ice,
            tcp: tcp.as_ref().map(|(egress, _)| egress.clone()),
            extras,
            resolved: Mutex::new(Vec::new()),
        });
        // The names are resolved before the first offer is answered, and again
        // every five minutes: an address that changes (dynamic DNS) is followed.
        shared.resolve_names().await;
        if !shared.extras.names.is_empty() {
            tokio::spawn(resolve_loop(Arc::downgrade(&shared), shared.cancel.clone()));
        }
        tokio::spawn(receive_loop(shared.clone()));
        if let Some((egress, listener)) = tcp {
            let weak = Arc::downgrade(&shared);
            let dispatch: crate::tcp::Dispatch =
                Arc::new(move |data, remote, local| weak.upgrade()?.dispatch(data, remote, Via::Tcp(local)));
            tokio::spawn(egress.accept_loop(listener, dispatch, shared.cancel.clone()));
        }
        // Started even with no server: `set_ice_servers` may add some.
        let weak = Arc::downgrade(&shared);
        let deliver: crate::turn::driver::Deliver = Arc::new(move |data, peer, relayed| {
            if let Some(shared) = weak.upgrade() {
                shared.dispatch(data, peer, Via::Relay(relayed));
            }
        });
        let hmac = shared.crypto.sha1_hmac_provider;
        shared.ice.start(shared.socket.clone(), hmac, deliver);
        tokio::spawn(reap_loop(Arc::downgrade(&shared), shared.config.ice_retire_grace, shared.cancel.clone()));
        tokio::spawn(renew_loop(Arc::downgrade(&shared), shared.cancel.clone()));
        info!(%local, "webrtc listening");
        Ok(Self { shared })
    }

    /// Stops the receive loop and every session (also done on drop).
    pub fn shutdown(&self) {
        self.shared.cancel.cancel();
    }

    /// Waits, `limit` at most, until the tasks [`Self::shutdown`] stopped
    /// have ended: the receive loop and the sessions hold the server's state,
    /// the STUN probes its UDP socket, and the port is bound until the last
    /// of them is gone. Returns whether they all ended in time; the socket
    /// itself closes when the server is dropped. A caller that says
    /// "stopped" on `shutdown` alone says it while the port is still taken
    /// (a test that bound it again at once lost that race on a slow machine).
    pub async fn stopped(&self, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            if Arc::strong_count(&self.shared) == 1 && Arc::strong_count(&self.shared.socket) <= SOCKET_HOLDERS_AT_REST
            {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(STOP_POLL).await;
        }
    }

    /// Replaces `webrtc.ice_servers` while the server runs, for the sessions
    /// made from now on: a TURN server whose credential changed gets a new
    /// allocation, and the old one keeps the sessions it was offered to until
    /// they end (D22). Nothing is restarted and no session is cut.
    pub fn set_ice_servers(&self, servers: &[IceServer]) -> IceSummary {
        self.shared.ice.replace(servers)
    }

    /// The bound UDP address.
    pub fn local_addr(&self) -> SocketAddr {
        self.shared.local
    }

    /// The ICE-TCP listener's address, when it is bound.
    pub fn tcp_addr(&self) -> Option<SocketAddr> {
        self.shared.tcp.as_ref().map(|t| t.local_addr())
    }

    /// Sessions running now (connecting or connected).
    pub fn session_count(&self) -> usize {
        self.shared.registry().len()
    }

    /// Answers a WHEP offer for `stream`: subscribes to what the offer can
    /// receive, waits for the stream's tracks, and returns the complete SDP
    /// answer. The session then runs until the peer leaves, stays silent for
    /// the idle timeout, or the stream closes.
    pub async fn answer(
        &self,
        stream: Arc<Stream>,
        offer_sdp: &str,
        remote: Option<SocketAddr>,
    ) -> Result<String, WhepError> {
        self.answer_as(stream, offer_sdp, remote, None).await
    }

    /// [`Self::answer`], the session listed by the `User-Agent` of the
    /// request that carried the offer, as go2rtc lists a WHEP consumer
    /// (openIVR names each of its sessions so).
    pub async fn answer_as(
        &self,
        stream: Arc<Stream>,
        offer_sdp: &str,
        remote: Option<SocketAddr>,
        user_agent: Option<&str>,
    ) -> Result<String, WhepError> {
        Ok(self.answer_resource(stream, offer_sdp, remote, user_agent).await?.sdp)
    }

    /// [`Self::answer_as`], also giving the id of the session resource the
    /// client reaches its session by ([`Self::trickle`], [`Self::close`]).
    pub async fn answer_resource(
        &self,
        stream: Arc<Stream>,
        offer_sdp: &str,
        remote: Option<SocketAddr>,
        user_agent: Option<&str>,
    ) -> Result<Answered, WhepError> {
        self.answer_resource_with(stream, offer_sdp, remote, user_agent, None).await
    }

    /// [`Self::answer_resource`] with a reason the page's microphone is not
    /// taken that the caller knows and the file's `webrtc.allow_microphone`
    /// does not (`api.allow_talk`, read at every request): the line is
    /// refused with it, and everything else is answered as without the line.
    pub async fn answer_resource_with(
        &self,
        stream: Arc<Stream>,
        offer_sdp: &str,
        remote: Option<SocketAddr>,
        user_agent: Option<&str>,
        mic_off: Option<&str>,
    ) -> Result<Answered, WhepError> {
        let shared = &self.shared;
        if shared.cancel.is_cancelled() {
            return Err(WhepError::Internal("server stopped".into()));
        }
        let mut refusal: Option<String> = None;
        let reservation = shared.reserve(remote)?;
        let (offer, codecs) = parse_offer(offer_sdp)?;
        let microphone = codecs.mic.microphone().map(|(line, shared_line)| (line.clone(), shared_line));
        let viewer = !codecs.is_empty();
        if !viewer && microphone.is_none() {
            // Nothing to subscribe to: the stream's side is what its sources
            // showed, never a source started for a refusal.
            return Err(not_matched(&stream, None, &codecs));
        }
        let peer_ips = offer_addresses(offer_sdp);
        // The offer is answered before a packet of its viewer comes: until one
        // does, a full stream may give this consumer's place away (X01).
        let unheard = Unheard::new(UNHEARD_MIN_AGE);
        // go2rtc's name for a consumer whose offer came over WHEP.
        let mut tag = ConsumerTag::new("webrtc/whep").until_heard(unheard.clone());
        if let Some(remote) = remote {
            tag = tag.with_remote(remote.to_string());
        }
        if let Some(agent) = user_agent {
            tag = tag.with_user_agent(agent);
        }
        let wait = shared.config.answer_timeout;
        let mic_tag = ConsumerTag { kind: "webrtc".to_owned(), ..tag.clone() };
        let subscribed = async {
            if !viewer {
                return Ok(None);
            }
            tokio::time::timeout(wait, subscribe(&stream, &codecs, tag))
                .await
                .map_err(|_| WhepError::SourceUnavailable(format!("no tracks within {} ms", wait.as_millis())))?
                .map(Some)
        };
        let decided = async {
            let (line, shared_line) = microphone.as_ref()?;
            let off = mic_off.or(shared.config.microphone_off.as_deref());
            let decision = tokio::time::timeout(
                MIC_DECIDE,
                crate::mic::decide(&stream, line, *shared_line, off, shared.cancel.child_token()),
            )
            .await
            .unwrap_or_else(|_| Err(format!("no answer from the speaker within {} ms", MIC_DECIDE.as_millis())));
            Some(decision)
        };
        let (subscribed, decided, ()) = tokio::join!(subscribed, decided, shared.ice.settle(ICE_SETTLE.min(wait)));
        let (subscription, tracks, codecs) = match subscribed? {
            Some((subscription, tracks, codecs)) => (Some(subscription), tracks, codecs),
            None => (None, Arc::from(Vec::new()), codecs),
        };
        let accepted = match decided {
            Some(Ok(accepted)) => Some(accepted),
            Some(Err(reason)) => {
                if !viewer {
                    return Err(WhepError::NoMatchingCodec(format!("streams: {reason}")));
                }
                info!(stream = stream.name(), %reason, "a page's microphone line is refused");
                refusal = Some(reason);
                None
            }
            None => None,
        };
        // The lines the answer refuses: what only sends and is not the
        // microphone, and the microphone itself when it is not taken.
        let mut refused = codecs.mic.refused.clone();
        if accepted.is_none()
            && let Some((line, false)) = microphone.as_ref().map(|(line, shared_line)| (line, *shared_line))
        {
            refused.push(line.index);
        }
        let answered_offer: Cow<'_, str> =
            if refused.is_empty() { offer_sdp.into() } else { refuse_lines(offer_sdp, &refused).into() };
        let offer = if refused.is_empty() {
            offer
        } else {
            SdpOffer::from_sdp_string(&readable(&answered_offer))
                .map_err(|_| WhepError::BadOffer("the SDP cannot be parsed".into()))?
        };
        let mids: Vec<Mid> = offer.media_lines.iter().map(|line| line.mid()).collect();
        let local = shared.local_candidates();
        let config = rtc_config(
            &shared.crypto,
            &shared.cert,
            &codecs,
            &tracks,
            accepted.as_ref().map(|a| a.codec.codec),
            local.host_only(),
        );
        let config = crate::negotiate::with_playout(config);
        let (mut rtc, answer) = negotiate(config, &local, offer)?;
        let outputs = outputs(&mut rtc, &mids);
        if viewer && !tracks.iter().any(|t| choose(&outputs, t).is_some()) {
            return Err(not_matched(&stream, Some(&tracks), &codecs));
        }
        let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
        let no_random = || WhepError::Internal("no random bytes".into());
        let resource = new_resource_id().ok_or_else(no_random)?;
        // The picture and the sound of the session as ONE MediaStream: str0m
        // names a stream per media line (`msid.rs`).
        let mut sdp = one_stream(&answer.to_sdp_string(), &new_stream_id().ok_or_else(no_random)?);
        // The microphone's line lists the one codec it is received in.
        if let Some(a) = accepted.as_ref().filter(|a| !a.shared) {
            sdp = without_msid(&only_codec(&sdp, &a.mid.to_string(), a.codec.codec), &a.mid.to_string());
        }
        let session = Arc::new(
            Session::new(id, rtc, shared.cancel.child_token(), local.host.clone(), local.tcp.clone())
                .with_resource(resource.clone(), offer_ufrag(offer_sdp))
                .with_offer(&answered_offer)
                .tells(unheard.clone()),
        );
        let (mic, outcome) = match accepted {
            Some(a) => {
                let (sink, state) = crate::mic::start(
                    stream.clone(),
                    mic_tag,
                    session.cancel.clone(),
                    remote.map(|r| (shared.mic_per_ip.clone(), r.ip())),
                );
                let outcome = MicOutcome::Accepted { codec: a.codec.codec, state };
                (Some(MicRx::new(a.mid, sink)), Some(outcome))
            }
            None => (None, refusal.map(MicOutcome::Refused)),
        };
        shared.register(reservation, session.clone());
        unheard.waiting();
        // The viewer's checks to a relayed candidate pass the server only
        // with a permission for its address: asked for before it sends them.
        if !local.relayed.is_empty() {
            for outgoing in shared.ice.permit(&peer_ips) {
                outgoing.send().await;
            }
        }
        info!(session = id, stream = stream.name(), relayed = local.relayed.len(), "webrtc session negotiated");
        oxrtc_core::tasks::spawn_named(
            "session",
            &format!("webrtc {} #{id}", stream.name()),
            session::run(shared.clone(), session, subscription, outputs, tracks, mic),
        );
        Ok(Answered { sdp, resource, mic: outcome })
    }

    /// Adds the candidates of an `application/trickle-ice-sdpfrag` body to
    /// the session the resource `id` names (`PATCH`). Where the session is
    /// offered a relayed address, the TURN server is asked for permissions
    /// for the new candidates' addresses as it was for the offer's.
    ///
    /// A fragment with other credentials than the session knows restarts its
    /// ICE, and what the client needs to follow is returned (`200`).
    pub async fn trickle(&self, id: &str, fragment: &str) -> Result<Option<IceRestart>, ResourceError> {
        let (ips, restarted) = self.shared.trickle(id, fragment)?;
        for outgoing in self.shared.ice.permit(&ips) {
            outgoing.send().await;
        }
        Ok(restarted)
    }

    /// Ends the session the resource `id` names (`DELETE`), returning once
    /// its consumer has left the stream.
    pub async fn close(&self, id: &str) -> Result<(), ResourceError> {
        self.shared.close_resource(id).await
    }
}

/// Resolves the names of `webrtc.candidates` every [`REFRESH`] until the server stops.
async fn resolve_loop(shared: std::sync::Weak<Shared>, cancel: CancellationToken) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(REFRESH) => {}
        }
        let Some(shared) = shared.upgrade() else { return };
        shared.resolve_names().await;
    }
}

/// Ends the retired TURN allocations no session uses any more, every
/// quarter of the grace (at most every 10 s) until the server stops.
async fn reap_loop(shared: std::sync::Weak<Shared>, grace: Duration, cancel: CancellationToken) {
    let every = (grace / 4).clamp(Duration::from_millis(50), Duration::from_secs(10));
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(every) => {}
        }
        let Some(shared) = shared.upgrade() else { return };
        shared.ice.reap(std::time::Instant::now(), grace, |relayed| shared.registry().uses_relay(relayed));
    }
}

/// Replaces the TURN credentials `AUTH_SECRET` generated half-way through
/// their day (D162): it sleeps until the first is due, an hour at most (a
/// clock that jumps is followed within it), and wakes when the servers are
/// replaced.
async fn renew_loop(shared: std::sync::Weak<Shared>, cancel: CancellationToken) {
    const LONGEST_SLEEP: Duration = Duration::from_secs(3600);
    let Some(changes) = shared.upgrade().map(|s| s.ice.changes()) else { return };
    loop {
        let notified = changes.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let Some(wait) = shared.upgrade().map(|s| s.ice.renewal_in(turn_rest::now_unix())) else { return };
        match wait {
            Some(due) if due.is_zero() => {
                let Some(shared) = shared.upgrade() else { return };
                shared.ice.renew(turn_rest::now_unix());
            }
            Some(due) => tokio::select! {
                () = cancel.cancelled() => return,
                () = notified => {}
                () = tokio::time::sleep(due.min(LONGEST_SLEEP)) => {}
            },
            None => tokio::select! {
                () = cancel.cancelled() => return,
                () = notified => {}
            },
        }
    }
}

/// The subscription for an offer, and the codecs the answer is made from: a
/// camera's H.265 that none of the offer's H.265 payload types takes (its
/// profile, tier or level, `hevc.rs`) is passed over for the stream's next
/// source without it (openIVR's H.264 transcode), the first subscription
/// held until that one has tracks so the camera is not let go in between;
/// with no such source, the stream's H.264 transcode made on demand, which
/// an offer that lists no H.265 of an H.265 camera gets too (D57); with the
/// transcode off, the camera's H.265 is sent as before. An offer
/// whose video lists no codec this server sends is refused when the stream
/// has a picture (go2rtc refuses it too), and answered with the sound when
/// the stream has none (D43).
async fn subscribe(
    stream: &Arc<Stream>,
    codecs: &OfferedCodecs,
    tag: ConsumerTag,
) -> Result<(Subscription, Arc<[TrackInfo]>, OfferedCodecs), WhepError> {
    if codecs.video_unusable() {
        let want = codecs.answer_want();
        let (subscription, tracks) = video_fallback::with_tracks(stream, &want, tag)
            .await
            .map_err(|untaken| untaken_error(stream, codecs, untaken))?;
        if tracks.iter().any(|t| t.kind == MediaKind::Video) {
            return Err(not_matched(stream, Some(&tracks), codecs));
        }
        return Ok((subscription, tracks, codecs.clone()));
    }
    let want = codecs.want();
    let taken = video_fallback::subscribe(stream, &want, Some(&codecs.receivers), tag)
        .await
        .map_err(|untaken| untaken_error(stream, codecs, untaken))?;
    let codecs = match taken.passed_over {
        Some(codec) => codecs.without(codec),
        None => codecs.clone(),
    };
    Ok((taken.subscription, taken.tracks, codecs))
}

fn untaken_error(stream: &Stream, offered: &OfferedCodecs, untaken: Untaken) -> WhepError {
    match untaken {
        Untaken::Subscribe(error) => subscribe_error(stream, offered, error),
        Untaken::Ended(end) => WhepError::SourceUnavailable(end.to_string()),
    }
}

/// A source that never connected is unavailable; one that connected (or
/// declared its output) without a wanted codec is a codec mismatch, named
/// with every codec `offered` lists (D43): the offer's own list, not the
/// subscription's wish, which leaves out what this server does not send.
fn subscribe_error(stream: &Stream, offered: &OfferedCodecs, error: SubscribeError) -> WhepError {
    match error {
        SubscribeError::NoMatchingSource => {
            let snapshot = stream.snapshot();
            let connected = snapshot.sources.iter().any(|s| !s.tracks.is_empty());
            let attempted = snapshot.sources.iter().any(|s| !matches!(s.state, oxrtc_core::SourceState::Idle));
            if !connected && attempted {
                WhepError::SourceUnavailable("no source delivered tracks".into())
            } else {
                not_matched(stream, None, offered)
            }
        }
        SubscribeError::NothingWanted => not_matched(stream, None, offered),
        // The stream's own consumer cap: a capacity limit, like ours.
        SubscribeError::TooManyConsumers => WhepError::TooManySessions,
        other => WhepError::SourceUnavailable(other.to_string()),
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
