//! Mode `webrtc`: a camera of Home Assistant read over WebRTC, by the current
//! protocol (`components/camera/webrtc.py` of 2026.11.3).
//!
//! One run is one session: `camera/webrtc/get_client_config` (the ICE servers
//! and the data channel the camera needs), an offer built by the shared client
//! engine and sent whole at once - every host candidate is already in it, where
//! go2rtc's `hass://` waits for ICE gathering to finish - as the subscription
//! `camera/webrtc/offer`, then the events: the session, the answer, the camera's
//! candidates. This side's later candidates go back with
//! `camera/webrtc/candidate` (an empty one ends them). The frames reach the
//! sink through the engine's depacketizers; this module only signals.
//!
//! The session ends with `unsubscribe_events` on the offer's subscription, which
//! is also sent when the run is dropped (a stall restart), so Home Assistant's
//! provider never keeps a session nobody reads.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, LocalCandidate, MediaKind, PeerConfig, PeerConnector, PeerError, PeerMedia,
    ProducerSink, SourceError,
};
use tokio::time::Instant;
use tracing::{debug, info};

use super::webrtc_wire::{Event, bundle_mid, parse_event};
use crate::api::HassApi;
use crate::error::HassError;
use crate::ws::Client;

/// No answer to the offer within this: Home Assistant (or its provider) is stuck.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(30);
/// ICE does not connect within this of the answer.
pub const CONNECT_WITHIN: Duration = Duration::from_secs(15);
/// Candidates of the camera handed to the engine, at most (its own bound is 64).
pub const MAX_REMOTE_CANDIDATES: usize = 32;
/// Candidates of this side sent to Home Assistant, at most.
pub const MAX_LOCAL_CANDIDATES: usize = 32;
/// A candidate sent to Home Assistant waits this long for its answer.
const CANDIDATE_WITHIN: Duration = Duration::from_secs(2);

/// What a WebRTC session needs besides Home Assistant: the engine that opens
/// sessions, and the configuration a session starts from (read at each run, so
/// a change of `webrtc.ice_servers` reaches the next session).
#[derive(Clone)]
pub struct Peers {
    /// Opens a session on its own UDP socket.
    pub connector: Arc<dyn PeerConnector>,
    /// The configuration a new session starts from.
    pub defaults: Arc<dyn Fn() -> PeerConfig + Send + Sync>,
}

/// Everything one run needs.
pub(crate) struct Dial {
    pub api: HassApi,
    pub entity: String,
    pub peers: Peers,
    /// The host of Home Assistant's address: the class of the camera's candidates
    /// that may be dialled is bounded by its own.
    pub host: String,
    pub sink: ProducerSink,
    pub cancel: CancellationToken,
}

/// Sends `unsubscribe_events` for the offer's subscription whichever way the run ends.
struct Unsubscribe {
    client: Client,
    id: u64,
}

impl Drop for Unsubscribe {
    fn drop(&mut self) {
        self.client.unsubscribe_id(self.id);
    }
}

/// The lines an offer carries: picture and sound, receive only, in the core's codec order.
fn offer_media() -> Vec<PeerMedia> {
    [
        (MediaKind::Video, [Codec::H264, Codec::H265].as_slice()),
        (MediaKind::Audio, [Codec::Opus, Codec::Pcma, Codec::Pcmu].as_slice()),
    ]
    .into_iter()
    .filter_map(|(kind, wanted)| {
        let codecs = oxrtc_core::want::preferred(kind, wanted);
        (!codecs.is_empty()).then(|| PeerMedia::recv(kind, codecs))
    })
    .collect()
}

/// Tells the session where the signalling went: the camera's candidates are
/// dialled only up to that address's class, and a loopback Home Assistant (a
/// test, an add-on) may be reached over loopback.
fn aim(config: &mut PeerConfig, host: &str) {
    let host = host.trim_matches(['[', ']']);
    let ip =
        if host.eq_ignore_ascii_case("localhost") { Some(IpAddr::V4(Ipv4Addr::LOCALHOST)) } else { host.parse().ok() };
    match ip {
        Some(ip) => {
            config.signalling_ip = Some(ip);
            config.address_filters.allow_loopback |= ip.is_loopback();
        }
        None => config.signalling_name = Some(host.to_owned()).filter(|name| !name.is_empty()),
    }
}

/// Awaits a future that may be absent: pending forever when it is.
async fn maybe<T>(future: &mut Option<BoxFuture<'static, T>>) -> T {
    match future {
        Some(future) => future.await,
        None => std::future::pending().await,
    }
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn peer(error: PeerError) -> SourceError {
    error.into_source_error()
}

/// One WebRTC session of one camera, until it is over. `Ok` when the source was stopped.
pub(crate) async fn run(dial: Dial) -> Result<(), SourceError> {
    let Dial { api, entity, peers, host, sink, cancel } = dial;
    let remote = api.client_config(&entity).await?;
    let mut config = (peers.defaults)();
    config.ice_servers.extend(remote.ice_servers);
    config.data_channel = remote.data_channel;
    aim(&mut config, &host);
    let session = peers.connector.open(config, sink, cancel.child_token()).map_err(peer)?;
    let offer = session.offer(&offer_media()).await.map_err(peer)?;
    let mid = bundle_mid(&offer).to_owned();
    let mut local = session.local_candidates();
    let mut subscription = api.webrtc_offer(&entity, &offer).await?;
    let _end = Unsubscribe { client: api.client().clone(), id: subscription.id };

    let mut session_id: Option<String> = None;
    let mut waiting_to_send: Vec<String> = Vec::new();
    let mut sent = 0_usize;
    let mut early: Vec<String> = Vec::new();
    let mut remote_count = 0_usize;
    let mut answered = false;
    let mut local_open = true;
    let mut end_pending = false;
    let mut deadline = Some(Instant::now() + ANSWER_WITHIN);
    let mut connecting = Some(session.connected());
    let mut ended = Some(session.ended());
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(()),
            reason = maybe(&mut ended) => return Err(peer(reason)),
            () = until(deadline) => {
                return Err(SourceError::Unreachable(if answered {
                    format!("ICE did not connect within {} s of the answer", CONNECT_WITHIN.as_secs())
                } else {
                    format!("Home Assistant gave no answer within {} s", ANSWER_WITHIN.as_secs())
                }));
            }
            result = maybe(&mut connecting), if connecting.is_some() => {
                connecting = None;
                result.map_err(peer)?;
                deadline = None;
                info!(entity = %entity, "hass: the WebRTC session connected");
            }
            event = subscription.events.recv() => {
                let Some(event) = event else {
                    let why = api.client().reason().map_or_else(|| "its subscription ended".to_owned(), |e| e.to_string());
                    return Err(SourceError::Unreachable(format!("Home Assistant ended the session: {why}")));
                };
                match parse_event(&event)? {
                    Event::Session(id) => {
                        session_id = Some(id);
                        for line in std::mem::take(&mut waiting_to_send) {
                            send(&api, &entity, session_id.as_deref(), &mid, &line, &mut sent).await;
                        }
                    }
                    Event::Answer(sdp) if !answered => {
                        session.accept_answer(&sdp).await.map_err(peer)?;
                        answered = true;
                        deadline = Some(Instant::now() + CONNECT_WITHIN);
                        for line in std::mem::take(&mut early) {
                            hand(session.as_ref(), &line);
                        }
                    }
                    Event::Candidate(line) => {
                        remote_count += 1;
                        if remote_count > MAX_REMOTE_CANDIDATES {
                            debug!("hass: more than {MAX_REMOTE_CANDIDATES} candidates from Home Assistant; the rest are ignored");
                        } else if answered {
                            hand(session.as_ref(), &line);
                        } else {
                            early.push(line);
                        }
                    }
                    Event::Error { code, message } => {
                        return Err(HassError::Command { code, message }.into());
                    }
                    Event::Answer(_) | Event::EndOfCandidates | Event::Ignored => {}
                }
            }
            line = local.recv(), if local_open => match line {
                Some(LocalCandidate::Line(line)) if !offer.contains(&line) => {
                    if session_id.is_none() && waiting_to_send.len() < MAX_LOCAL_CANDIDATES {
                        waiting_to_send.push(line);
                    } else {
                        send(&api, &entity, session_id.as_deref(), &mid, &line, &mut sent).await;
                    }
                }
                Some(LocalCandidate::Line(_)) => {}
                Some(LocalCandidate::End) | None => {
                    // Gathering is over: an empty candidate tells Home Assistant so.
                    local_open = false;
                    end_pending = true;
                }
            },
        }
        if end_pending && session_id.is_some() {
            end_pending = false;
            send_end(&api, &entity, session_id.as_deref(), &mid).await;
        }
    }
}

/// Tells Home Assistant this side has no more candidates (an empty one).
async fn send_end(api: &HassApi, entity: &str, session_id: Option<&str>, mid: &str) {
    if let Some(id) = session_id {
        let _ = tokio::time::timeout(CANDIDATE_WITHIN, api.webrtc_candidate(entity, id, mid, None)).await;
    }
}

/// Hands one candidate of the camera to the engine; a refusal (a class too
/// internal, a bad line) is the engine's own admission and is not a failure.
fn hand(session: &dyn oxrtc_core::PeerSession, line: &str) {
    if let Err(error) = session.remote_candidate(line) {
        debug!(%error, "hass: a candidate of Home Assistant was not taken");
    }
}

/// Sends one of this side's candidates, within the bound of them.
async fn send(api: &HassApi, entity: &str, session_id: Option<&str>, mid: &str, line: &str, sent: &mut usize) {
    let Some(id) = session_id else { return };
    if *sent >= MAX_LOCAL_CANDIDATES {
        return;
    }
    *sent += 1;
    match tokio::time::timeout(CANDIDATE_WITHIN, api.webrtc_candidate(entity, id, mid, Some(line))).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => debug!(%error, "hass: a candidate was not accepted by Home Assistant"),
        Err(_) => debug!("hass: a candidate got no answer from Home Assistant"),
    }
}
