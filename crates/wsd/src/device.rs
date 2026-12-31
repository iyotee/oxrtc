//! A device the responder announces, and the addresses it can honestly put
//! in its `XAddrs`. A `Hello` that names an address nobody can reach is
//! worse than none (an NVR adds a camera it can never open), and one that
//! names an address the host does not have is a lie an attacker could aim
//! at a third party, so the list is built from the host's own addresses and
//! nothing else: those the device service is bound to, and (for an answer)
//! those on the prober's own subnet.

use std::net::IpAddr;

use crate::subnets::LocalAddr;
use oxrtc_onvif::writer::ns;
use oxrtc_onvif::wsd::NS_DN;
use oxrtc_onvif::xml::QName;

/// At most this many addresses are listed for one device in one message.
pub const MAX_XADDRS: usize = 8;

/// One ONVIF device as the responder advertises it (the identity and scopes
/// are the ones the device service's `GetScopes` and `GetDeviceInformation`
/// answer: one source of truth, handed in by whoever owns the service).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceEntry {
    /// `urn:uuid:...`, the endpoint reference: stable across restarts.
    pub endpoint: String,
    /// What it is; empty means `dn:NetworkVideoTransmitter tds:Device`.
    pub types: Vec<QName>,
    /// The scope URIs, already percent-encoded.
    pub scopes: Vec<String>,
    /// The address the device service listens on; an unspecified address
    /// (`0.0.0.0`, `::`) means every address of this host.
    pub listen: IpAddr,
    /// The device service's port.
    pub port: u16,
    /// The device service's path, starting with `/`.
    pub path: String,
    /// Whether the service speaks TLS (`https`).
    pub tls: bool,
}

impl DeviceEntry {
    /// The types advertised: the entry's own, or ONVIF's pair when it names none.
    pub fn advertised_types(&self) -> Vec<QName> {
        if self.types.is_empty() { onvif_types() } else { self.types.clone() }
    }

    /// Whether the service is reachable beyond this host at all.
    pub fn is_reachable_beyond_loopback(&self) -> bool {
        !self.listen.is_loopback()
    }

    /// The URL of the device service at `ip`.
    fn url(&self, ip: IpAddr) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        match ip {
            IpAddr::V4(v4) => format!("{scheme}://{v4}:{}{}", self.port, self.path),
            IpAddr::V6(v6) => format!("{scheme}://[{v6}]:{}{}", self.port, self.path),
        }
    }

    /// The host's addresses the service can be reached on.
    fn addresses<'a>(&self, locals: &'a [LocalAddr]) -> impl Iterator<Item = &'a LocalAddr> {
        let listen = self.listen;
        locals.iter().filter(move |l| {
            let bound = (listen.is_unspecified() && l.ip.is_ipv4() == listen.is_ipv4()) || l.ip == listen;
            bound && !is_link_local_v6(l.ip)
        })
    }

    /// `XAddrs` for a message to one prober: the addresses on the prober's
    /// own subnet (a loopback prober, on this host, gets all of them).
    pub fn xaddrs_for_peer(&self, locals: &[LocalAddr], peer: IpAddr) -> Vec<String> {
        self.addresses(locals)
            .filter(|l| peer.is_loopback() || l.contains(peer))
            .take(MAX_XADDRS)
            .map(|l| self.url(l.ip))
            .collect()
    }

    /// `XAddrs` for a multicast message leaving by the interface `name`.
    pub fn xaddrs_on(&self, locals: &[LocalAddr], name: &str) -> Vec<String> {
        self.addresses(locals).filter(|l| l.interface == name).take(MAX_XADDRS).map(|l| self.url(l.ip)).collect()
    }
}

fn is_link_local_v6(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6.segments().first().is_some_and(|s| s & 0xffc0 == 0xfe80))
}

/// What an ONVIF camera says it is: the types a device advertises when it is
/// given none of its own.
pub fn onvif_types() -> Vec<QName> {
    vec![QName::new(NS_DN, "NetworkVideoTransmitter"), QName::new(ns::TDS, "Device")]
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
