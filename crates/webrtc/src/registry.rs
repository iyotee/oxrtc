//! The sessions the receive paths know, and which session a datagram from
//! a peer belongs to - whether it came on the shared socket, through a TURN
//! relay or on an ICE-TCP connection.
//!
//! A datagram goes to the session its route (how it came, and from where)
//! belongs to. From a route no session knows yet, only a STUN binding
//! request is taken: it names the ICE user name fragment of the session it
//! is for, and goes to that session alone, which learns the route if it
//! accepts it. Anything else from an unknown route is dropped, so a
//! stranger's datagram costs one parse however many sessions run (it was
//! offered to each in turn, each parsing it again under its own lock).

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use oxrtc_core::{CancellationToken, PerIpPermit, Unheard};
use str0m::Input;
use str0m::net::{DatagramRecv, Protocol, Receive};
use tokio::sync::Notify;
use tracing::{debug, warn};

use crate::WhepError;
use crate::candidates::arrival_address;
use crate::server::Shared;
use crate::session::Peer;
use crate::stun::{ice_ufrag, looks_like_stun};

/// How old a session nobody has heard from is before a server that is full gives its place to a new offer:
/// an offer whose peer never sends a packet (a flood of them, X01: sixty-four offers a minute from sixteen
/// addresses held every place for the 30 s of the idle timeout) is not a viewer, and a viewer's first
/// datagram comes within moments of its answer.
pub(crate) const UNHEARD_MIN_AGE: Duration = Duration::from_secs(2);

/// Addresses one session can be known by (ICE may try several pairs).
pub(crate) const MAX_ADDRS_PER_SESSION: usize = 8;

/// How a datagram reached this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Via {
    /// The shared UDP socket.
    Udp,
    /// A TURN relay: the relayed address the peer sent to.
    Relay(SocketAddr),
    /// An ICE-TCP connection accepted on this local address.
    Tcp(SocketAddr),
}

/// How a datagram reached this server, and from which peer address.
pub(crate) type Route = (Via, SocketAddr);

/// What a session knows of its peer's ICE, for `PATCH`.
#[derive(Default)]
pub(crate) struct IceState {
    /// The offer's `a=ice-ufrag`, or the last restart's: a trickled fragment
    /// naming another is an ICE restart.
    pub(crate) remote_ufrag: Option<String>,
    /// The offer str0m answered, to be answered again by a restart.
    pub(crate) offer: Option<Arc<str>>,
    /// Remote candidates taken by `PATCH` since the last restart, against the
    /// session's bound.
    pub(crate) trickled: usize,
    /// Restarts so far.
    pub(crate) restarts: usize,
}

/// One session as the receive paths see it.
pub(crate) struct Session {
    pub(crate) id: u64,
    pub(crate) peer: Mutex<Peer>,
    pub(crate) wake: Notify,
    pub(crate) cancel: CancellationToken,
    /// Its UDP host candidates, and its TCP ones.
    pub(crate) candidates: Vec<SocketAddr>,
    pub(crate) tcp_candidates: Vec<SocketAddr>,
    /// Its local ICE user name fragment, which a peer's binding requests name.
    pub(crate) ufrag: String,
    /// The id of its WHEP resource (empty for a session made without one).
    pub(crate) resource: String,
    /// What a `PATCH` changes and reads of its ICE.
    ice: Mutex<IceState>,
    /// Cancelled once the session has let go of its stream, which is what a
    /// `DELETE` waits for.
    pub(crate) ended: CancellationToken,
    /// What its consumer's place on the stream is held under until a packet
    /// of its viewer comes.
    unheard: Option<Unheard>,
    /// Whether it receives a publisher's media (WHIP) rather than sends a viewer's.
    pub(crate) publisher: bool,
    /// What the publisher listing reads of it (a publisher's session only).
    pub(crate) publication: Option<Arc<crate::ingest::Publication>>,
    /// Datagrams handed to its `Rtc` to parse, taken or not.
    #[cfg(test)]
    pub(crate) offered: std::sync::atomic::AtomicUsize,
}

impl Session {
    pub(crate) fn new(
        id: u64,
        mut rtc: str0m::Rtc,
        cancel: CancellationToken,
        candidates: Vec<SocketAddr>,
        tcp_candidates: Vec<SocketAddr>,
    ) -> Self {
        let ufrag = rtc.direct_api().local_ice_credentials().ufrag;
        Self {
            id,
            peer: Mutex::new(Peer { rtc, last_rx: Instant::now(), heard: false }),
            wake: Notify::new(),
            cancel,
            candidates,
            tcp_candidates,
            ufrag,
            resource: String::new(),
            ice: Mutex::new(IceState::default()),
            ended: CancellationToken::new(),
            unheard: None,
            publisher: false,
            publication: None,
            #[cfg(test)]
            offered: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// The session reachable as WHEP resource `resource`, whose offer carried
    /// the ICE user name fragment `remote_ufrag`.
    pub(crate) fn with_resource(mut self, resource: String, remote_ufrag: Option<String>) -> Self {
        self.resource = resource;
        self.ice().remote_ufrag = remote_ufrag;
        self
    }

    /// The session that can restart its ICE: `offer` is what str0m answered.
    pub(crate) fn with_offer(self, offer: &str) -> Self {
        self.ice().offer = Some(offer.into());
        self
    }

    pub(crate) fn ice(&self) -> MutexGuard<'_, IceState> {
        self.ice.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session of a publisher: counted apart from the viewers.
    pub(crate) fn publishing(mut self, publication: Arc<crate::ingest::Publication>) -> Self {
        self.publisher = true;
        self.publication = Some(publication);
        self
    }

    /// The session whose consumer is told when its viewer is first heard.
    pub(crate) fn tells(mut self, unheard: Unheard) -> Self {
        self.unheard = Some(unheard);
        self
    }

    pub(crate) fn peer(&self) -> MutexGuard<'_, Peer> {
        self.peer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The local candidate a datagram from `source` arrived on.
    fn destination(&self, source: SocketAddr, via: Via, bound: SocketAddr) -> (Protocol, SocketAddr) {
        match via {
            Via::Udp => (Protocol::Udp, arrival_address(bound, &self.candidates, source)),
            Via::Relay(relayed) => (Protocol::Udp, relayed),
            // The connection knows its local address; when it is not one of
            // the advertised ones (a NAT's), the first of its family stands in.
            Via::Tcp(local) => {
                let advertised = self.tcp_candidates.contains(&local);
                let first = self.tcp_candidates.iter().find(|c| c.is_ipv4() == local.is_ipv4());
                (Protocol::Tcp, if advertised { local } else { first.copied().unwrap_or(local) })
            }
        }
    }

    /// Hands a datagram to this session if its `Rtc` accepts it.
    pub(crate) fn offer(&self, now: Instant, data: &[u8], source: SocketAddr, via: Via, bound: SocketAddr) -> bool {
        #[cfg(test)]
        self.offered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Ok(contents) = DatagramRecv::try_from(data) else { return false };
        let (proto, destination) = self.destination(source, via, bound);
        let input = Input::Receive(now, Receive { proto, source, destination, contents });
        let mut peer = self.peer();
        if !peer.rtc.accepts(&input) {
            return false;
        }
        peer.last_rx = now;
        if !std::mem::replace(&mut peer.heard, true)
            && let Some(unheard) = &self.unheard
        {
            unheard.heard();
        }
        // This runs on a receive loop every session shares: a panic in
        // str0m on one peer's datagram must end that session, not the loop.
        match std::panic::catch_unwind(AssertUnwindSafe(|| peer.rtc.handle_input(input))) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                debug!(session = self.id, %error, "input refused, ending the session");
                self.cancel.cancel();
            }
            Err(_) => {
                warn!(session = self.id, "str0m panicked on a datagram, ending the session");
                self.cancel.cancel();
            }
        }
        drop(peer);
        self.wake.notify_one();
        true
    }
}

#[derive(Default)]
pub(crate) struct Registry {
    sessions: HashMap<u64, Arc<Session>>,
    by_route: HashMap<Route, u64>,
    /// The routes each session is known by, oldest first.
    routes: HashMap<u64, VecDeque<Route>>,
    by_ufrag: HashMap<String, u64>,
    /// WHEP resource id -> session.
    pub(crate) by_resource: HashMap<String, u64>,
    pub(crate) reserved: usize,
    /// Sessions of publishers: they count against `max_publishers`, not `max_sessions`.
    publishing: usize,
    /// What each session counts against its requester's address.
    addresses: HashMap<u64, PerIpPermit>,
}

impl Registry {
    pub(crate) fn len(&self) -> usize {
        self.sessions.len()
    }

    /// The publishers' sessions, oldest first.
    pub(crate) fn publications(&self) -> Vec<Arc<crate::ingest::Publication>> {
        let mut found: Vec<_> = self.sessions.values().filter_map(|s| s.publication.clone()).collect();
        found.sort_by_key(|p| p.id());
        found
    }

    /// The sessions of viewers, publishers apart.
    fn viewers(&self) -> usize {
        self.sessions.len().saturating_sub(self.publishing)
    }

    /// Of the sessions whose peer has never been heard and which are at least `min_age` old, the oldest. A
    /// session whose lock is busy is skipped (its driver is working: it is not the one to let go).
    fn oldest_unheard(&self, now: Instant, min_age: Duration) -> Option<Arc<Session>> {
        self.sessions
            .values()
            .filter(|session| !session.publisher)
            .filter_map(|session| {
                let peer = session.peer.try_lock().ok()?;
                (!peer.heard && now.saturating_duration_since(peer.last_rx) >= min_age)
                    .then(|| (peer.last_rx, session.clone()))
            })
            .min_by_key(|(since, _)| *since)
            .map(|(_, session)| session)
    }

    /// The session WHEP resource `id` names.
    pub(crate) fn resource(&self, id: &str) -> Option<Arc<Session>> {
        self.by_resource.get(id).and_then(|session| self.sessions.get(session)).cloned()
    }

    /// Whether a session has been reached through the relayed address.
    pub(crate) fn uses_relay(&self, relayed: SocketAddr) -> bool {
        self.by_route.keys().any(|(via, _)| *via == Via::Relay(relayed))
    }

    #[cfg(test)]
    pub(crate) fn route_owner(&self, route: &Route) -> Option<u64> {
        self.by_route.get(route).copied()
    }
}

/// A place counted against `max_sessions` (and the caller's address) while
/// an offer is answered.
pub(crate) struct Reservation {
    shared: Arc<Shared>,
    held: bool,
    address: Option<PerIpPermit>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.held {
            let mut registry = self.shared.registry();
            registry.reserved = registry.reserved.saturating_sub(1);
        }
    }
}

impl Shared {
    pub(crate) fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for a session requested from `remote` (the WHEP caller): one
    /// of `max_sessions`, and one of `max_sessions_per_ip` for that address.
    /// A caller that names no address is counted in the total only.
    pub(crate) fn reserve(self: &Arc<Self>, remote: Option<SocketAddr>) -> Result<Reservation, WhepError> {
        let mut registry = self.registry();
        if registry.viewers() + registry.reserved >= self.config.max_sessions {
            // Full: a session whose peer has never been heard (and is not new) gives its place to this offer.
            let Some(victim) = registry.oldest_unheard(Instant::now(), UNHEARD_MIN_AGE) else {
                return Err(WhepError::TooManySessions);
            };
            drop(registry);
            debug!(session = victim.id, "a session nobody heard from is let go for a new offer");
            victim.cancel.cancel();
            self.retire(victim.id);
            registry = self.registry();
            if registry.viewers() + registry.reserved >= self.config.max_sessions {
                return Err(WhepError::TooManySessions);
            }
        }
        let address = match remote {
            Some(remote) => match self.per_ip.try_acquire(remote.ip()) {
                Some(permit) => Some(permit),
                None => {
                    if let Some(refused) = self.per_ip.refused() {
                        warn!(%remote, limit = self.per_ip.max_per_ip(), refused, "per-address session limit reached");
                    }
                    return Err(WhepError::TooManySessions);
                }
            },
            None => None,
        };
        registry.reserved += 1;
        Ok(Reservation { shared: self.clone(), held: true, address })
    }

    /// Registers the session of a publisher: known by its ICE user name and its
    /// resource like a viewer's, and counted apart from the viewers' places.
    pub(crate) fn register_publisher(&self, session: Arc<Session>) {
        let mut registry = self.registry();
        if let std::collections::hash_map::Entry::Vacant(entry) = registry.by_ufrag.entry(session.ufrag.clone()) {
            entry.insert(session.id);
        }
        if !session.resource.is_empty() {
            registry.by_resource.insert(session.resource.clone(), session.id);
        }
        registry.publishing += 1;
        registry.sessions.insert(session.id, session);
    }

    pub(crate) fn register(&self, mut reservation: Reservation, session: Arc<Session>) {
        let mut registry = self.registry();
        registry.reserved = registry.reserved.saturating_sub(1);
        if let Some(address) = reservation.address.take() {
            registry.addresses.insert(session.id, address);
        }
        // str0m draws 16 random characters (about 95 bits): two sessions
        // that drew the same would be a defect of its generator. The first
        // keeps the fragment; the second is reached by its routes only.
        match registry.by_ufrag.entry(session.ufrag.clone()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(session.id);
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                warn!(session = session.id, "an ICE user name fragment drawn twice; binding requests keep the first");
            }
        }
        if !session.resource.is_empty() {
            registry.by_resource.insert(session.resource.clone(), session.id);
        }
        registry.sessions.insert(session.id, session);
        reservation.held = false;
    }

    /// Makes `ufrag`, the local user name fragment of a restarted session, the
    /// one its peer's checks find it by.
    pub(crate) fn rename(&self, id: u64, ufrag: &str) {
        let mut registry = self.registry();
        if registry.sessions.contains_key(&id) {
            registry.by_ufrag.retain(|_, owner| *owner != id);
            registry.by_ufrag.entry(ufrag.to_owned()).or_insert(id);
        }
    }

    /// Removes the session from every table and lets whoever waits for it
    /// (a `DELETE`) go. Done once its consumer has left the stream; its
    /// ICE-TCP connections stay for the closing messages ([`Self::unregister`]).
    pub(crate) fn retire(&self, id: u64) {
        let ended = {
            let mut registry = self.registry();
            let session = registry.sessions.remove(&id);
            if let Some(session) = &session {
                if session.publisher {
                    registry.publishing = registry.publishing.saturating_sub(1);
                }
                // A restart renamed it, maybe: every name that leads here goes.
                registry.by_ufrag.retain(|_, owner| *owner != id);
                registry.by_resource.remove(&session.resource);
            }
            for route in registry.routes.remove(&id).unwrap_or_default() {
                if registry.by_route.get(&route) == Some(&id) {
                    registry.by_route.remove(&route);
                }
            }
            registry.addresses.remove(&id);
            session.map(|s| s.ended.clone())
        };
        if let Some(ended) = ended {
            ended.cancel();
        }
    }

    /// [`Self::retire`], and the session's ICE-TCP connections closed.
    pub(crate) fn unregister(&self, id: u64) {
        self.retire(id);
        if let Some(tcp) = &self.tcp {
            tcp.release(id);
        }
    }

    /// Makes `route` the newest of session `id`, which just accepted a STUN
    /// message from it (a route another session had is taken from it, one
    /// of its own moves to the newest). A session knows at most
    /// [`MAX_ADDRS_PER_SESSION`] routes; past them it forgets the one its
    /// peer checked least recently, so the route its peer uses now (whose
    /// consent it checks every few seconds) always leads to it.
    pub(crate) fn remember(&self, route: Route, id: u64) {
        let mut registry = self.registry();
        if !registry.sessions.contains_key(&id) {
            return;
        }
        if let Some(owner) = registry.by_route.insert(route, id)
            && let Some(routes) = registry.routes.get_mut(&owner)
        {
            routes.retain(|r| *r != route);
        }
        let routes = registry.routes.entry(id).or_default();
        routes.push_back(route);
        let forgotten = if routes.len() > MAX_ADDRS_PER_SESSION { routes.pop_front() } else { None };
        if let Some(old) = forgotten {
            registry.by_route.remove(&old);
        }
    }

    #[cfg(test)]
    pub(crate) fn addrs_of(&self, id: u64) -> usize {
        let registry = self.registry();
        let routed = registry.by_route.values().filter(|owner| **owner == id).count();
        assert_eq!(routed, registry.routes.get(&id).map_or(0, VecDeque::len), "the two route maps disagree");
        routed
    }

    /// Finds the session a datagram belongs to: the one its route leads
    /// to, else, for a binding request, the one whose ICE user name
    /// fragment it names. The session that took it, if any.
    pub(crate) fn dispatch(&self, data: &[u8], source: SocketAddr, via: Via) -> Option<u64> {
        let now = Instant::now();
        let route = (via, source);
        let known = {
            let registry = self.registry();
            registry.by_route.get(&route).and_then(|id| registry.sessions.get(id)).cloned()
        };
        if let Some(session) = &known
            && session.offer(now, data, source, via, self.local)
        {
            // A check on a known route (ICE's, or a consent check on the
            // pair in use) makes it the newest: the first route learned is
            // often the one in use, and must not be the one forgotten.
            if looks_like_stun(data) {
                self.remember(route, session.id);
            }
            return Some(session.id);
        }
        // A new route, or a known one now used by another session (a NAT
        // that gave the port to another viewer): only STUN says which.
        let ufrag = ice_ufrag(data)?;
        let named = {
            let registry = self.registry();
            registry.by_ufrag.get(ufrag).and_then(|id| registry.sessions.get(id)).cloned()
        }?;
        if known.as_ref().is_some_and(|k| k.id == named.id) || !named.offer(now, data, source, via, self.local) {
            return None;
        }
        self.remember(route, named.id);
        Some(named.id)
    }
}
