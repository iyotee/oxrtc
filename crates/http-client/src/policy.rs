//! Which addresses a playlist may send a request to (D238).
//!
//! A playlist is chosen by whoever runs its origin, yet it names every later
//! URL: a public origin can point a segment, a key or a redirect at
//! loopback, the LAN, a link-local or cloud-metadata address, or this
//! server's own API, and oxrtc (often on an NVR host with an API open on
//! loopback) would fetch it. Neither go2rtc nor MediaMTX guards that.
//!
//! The rule: a target may not be in a MORE PRIVATE class
//! ([`oxrtc_net::Class`]) than the playlist that named it. A public origin
//! cannot reach inward, a LAN camera's origin reaches its LAN, a loopback
//! origin reaches loopback. The rule is applied to the *resolved address*, the
//! one the connection goes to: a name is resolved once per connection and the
//! connection is made to the addresses that were looked at, so a resolver that
//! answers differently the second time (DNS rebinding) is not asked a second
//! time. Of the addresses a name resolves to, only those inside the ceiling
//! are connected to, so a name that answers both a public and a private
//! address reaches the public one and nothing else.
//!
//! Also refused, whatever the class: a loopback address on one of THIS
//! server's own listening ports (its API, RTSP and WHEP ports), or any
//! address of this host on them, unless the playlist's origin is itself on
//! loopback.

use std::net::{IpAddr, SocketAddr};

use oxrtc_core::SourceError;
use oxrtc_net::{Class, classify, is_this_host};

/// This server's own listeners, which a playlist may not aim a request at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnEndpoints {
    /// The ports of the API, the RTSP server and the WebRTC (WHEP) server.
    pub ports: Vec<u16>,
    /// The non-loopback addresses of this host a listener is bound to (a
    /// listener on a LAN address is as much this server as one on loopback).
    pub addrs: Vec<IpAddr>,
    /// The ports of `ports` whose listener is bound to `0.0.0.0` or `[::]`:
    /// it answers on every address of this host.
    pub wildcard: Vec<u16>,
}

impl OwnEndpoints {
    /// Whether a connection to `addr`, an address of class `class`, reaches
    /// one of this server's listeners. An IPv4-mapped IPv6 address is the
    /// IPv4 one.
    fn listens_on(&self, addr: SocketAddr, class: Class) -> bool {
        let (ip, port) = (addr.ip().to_canonical(), addr.port());
        self.ports.contains(&port)
            && (class == Class::Loopback
                || self.addrs.contains(&ip)
                || (self.wildcard.contains(&port) && is_this_host(ip)))
    }
}

/// How a client treats the addresses it connects to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    /// `sources.hls_allow_private_targets` or the stream's `#allow_private`:
    /// no ceiling by class. This server's own ports stay refused.
    pub allow_private: bool,
    /// This server's listeners.
    pub own: OwnEndpoints,
}

/// What one request may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gate {
    /// The class of the playlist's own origin.
    pub(crate) reference: Class,
    /// The most private class a target may be in.
    pub(crate) ceiling: Class,
    /// The operator's own URL, first hop: nothing is refused.
    pub(crate) exempt: bool,
}

/// Why an address is not connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// In a more private class than the playlist.
    Class(Class),
    /// One of this server's own listeners.
    OwnListener,
}

impl Refusal {
    pub(crate) fn error(self) -> SourceError {
        match self {
            Self::Class(class) => {
                SourceError::Declined(format!("target in a more private network than the playlist ({})", class.name()))
            }
            Self::OwnListener => SourceError::Declined("target is one of this server's own listeners".into()),
        }
    }
}

impl Policy {
    /// The gate of a request whose playlist is in `reference`.
    pub(crate) fn gate(&self, reference: Class, exempt: bool) -> Gate {
        Gate { reference, ceiling: if self.allow_private { Class::Loopback } else { reference }, exempt }
    }

    /// Whether a connection to `addr` is allowed through `gate`.
    pub(crate) fn permit(&self, gate: &Gate, addr: SocketAddr) -> Result<(), Refusal> {
        if gate.exempt {
            return Ok(());
        }
        let class = classify(addr.ip());
        if gate.reference != Class::Loopback && self.own.listens_on(addr, class) {
            return Err(Refusal::OwnListener);
        }
        if class > gate.ceiling {
            return Err(Refusal::Class(class));
        }
        Ok(())
    }

    /// The addresses of `addrs` a connection may go to. `Err` when every one
    /// is refused: the refusal of the least private of them. An empty list is
    /// left to the caller (a name with no address).
    pub(crate) fn admit(&self, gate: &Gate, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, Refusal> {
        let mut refusal: Option<Refusal> = None;
        let mut kept = Vec::with_capacity(addrs.len());
        for addr in addrs {
            match self.permit(gate, addr) {
                Ok(()) => kept.push(addr),
                Err(why) => refusal = Some(refusal.map_or(why, |old| softer(old, why))),
            }
        }
        match (kept.is_empty(), refusal) {
            (true, Some(why)) => Err(why),
            _ => Ok(kept),
        }
    }
}

/// Of two refusals, the one that says less about how far inside the target is.
fn softer(a: Refusal, b: Refusal) -> Refusal {
    match (a, b) {
        (Refusal::Class(x), Refusal::Class(y)) => Refusal::Class(x.min(y)),
        (Refusal::Class(x), Refusal::OwnListener) | (Refusal::OwnListener, Refusal::Class(x)) => Refusal::Class(x),
        _ => Refusal::OwnListener,
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
