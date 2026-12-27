//! Merging `ProbeMatch`/`Hello` answers into the list a [`crate::probe::Probe`]
//! gives back: by endpoint reference first, by `XAddrs` otherwise (a camera
//! that answers twice, once per joined interface, must not become two
//! entries), the `http://0.0.0.0/...` fix go2rtc's client never makes
//! (`PLAN-F18-ONVIF.md` section 1.2), and the 1024-device bound.

use std::net::IpAddr;

use crate::message::RawMatch;

/// At most this many devices are kept in one discovery run: a flood of
/// `ProbeMatches` (or `Hello`s, once a listener is open) cannot grow the
/// list without bound.
pub const MAX_DEVICES: usize = 1024;

/// One discovered device, merged from one or more raw matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    /// `wsa:EndpointReference/wsa:Address`, when the device sent one; the
    /// merge key when present.
    pub endpoint: Option<String>,
    /// `d:Types`, the union of every match merged into this device.
    pub types: Vec<String>,
    /// `d:Scopes`, the union of every match merged into this device.
    pub scopes: Vec<String>,
    /// Every `XAddrs` URL seen for this device, `0.0.0.0` fixed to the
    /// sender's address, deduplicated; a link-local IPv6 URL's host is given
    /// `receiving_scope`'s zone id (`%<id>`) when it is missing one, since a
    /// scope-less link-local address cannot be dialed back.
    pub xaddrs: Vec<String>,
    /// The address the datagram carrying this device's first match arrived
    /// from (never a scope id: only informational).
    pub from: std::net::SocketAddr,
}

fn fix_xaddr(raw: &str, from: IpAddr, receiving_scope: Option<u32>) -> Option<String> {
    if raw.is_empty() || raw.len() > crate::message::MAX_FIELD {
        return None;
    }
    // The bug go2rtc's client has for exactly this string (section 1.2):
    // some cameras answer with the address they were configured with
    // instead of the one they are actually reachable on.
    let replaced = if let Some(rest) = raw.strip_prefix("http://0.0.0.0") {
        format!("http://{from}{rest}")
    } else if let Some(rest) = raw.strip_prefix("https://0.0.0.0") {
        format!("https://{from}{rest}")
    } else {
        raw.to_string()
    };
    // A link-local IPv6 host with brackets and no `%zone`: ours is the only
    // scope that could have received the multicast it came with.
    if let Some(zone) = receiving_scope
        && let Some(after) = replaced.strip_prefix("http://[fe80:")
        && let Some(close) = after.find(']')
        && !after.get(..close).unwrap_or_default().contains('%')
    {
        let host = format!(
            "http://[fe80:{}%{zone}]{}",
            after.get(..close).unwrap_or_default(),
            after.get(close + 1..).unwrap_or_default()
        );
        return Some(host);
    }
    Some(replaced)
}

fn merge_tokens(into: &mut Vec<String>, add: &[String]) {
    for t in add {
        if !into.contains(t) && into.len() < crate::message::MAX_TOKENS * 4 {
            into.push(t.clone());
        }
    }
}

/// Collects matches across one or more datagrams into a bounded device list.
#[derive(Debug, Default)]
pub struct Collector {
    devices: Vec<DiscoveredDevice>,
}

impl Collector {
    /// A collector with no devices yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Folds one raw match, received from `from` on an interface whose IPv6
    /// scope id is `receiving_scope` (`None` for IPv4 or an interface the
    /// caller did not name one for), into the list.
    pub fn add(&mut self, raw: &RawMatch, from: std::net::SocketAddr, receiving_scope: Option<u32>) {
        let xaddrs: Vec<String> = raw.xaddrs.iter().filter_map(|x| fix_xaddr(x, from.ip(), receiving_scope)).collect();
        let key_by_xaddr = |d: &DiscoveredDevice| xaddrs.iter().any(|x| d.xaddrs.contains(x));
        let existing = self.devices.iter_mut().find(|d| match (&d.endpoint, &raw.endpoint) {
            (Some(a), Some(b)) => a == b,
            _ => key_by_xaddr(d),
        });
        if let Some(device) = existing {
            if device.endpoint.is_none() {
                device.endpoint = raw.endpoint.clone();
            }
            merge_tokens(&mut device.types, &raw.types);
            merge_tokens(&mut device.scopes, &raw.scopes);
            for x in &xaddrs {
                if !device.xaddrs.contains(x) && device.xaddrs.len() < crate::message::MAX_TOKENS * 4 {
                    device.xaddrs.push(x.clone());
                }
            }
            return;
        }
        if self.devices.len() >= MAX_DEVICES {
            return;
        }
        self.devices.push(DiscoveredDevice {
            endpoint: raw.endpoint.clone(),
            types: raw.types.clone(),
            scopes: raw.scopes.clone(),
            xaddrs,
            from,
        });
    }

    /// The devices collected so far.
    pub fn into_devices(self) -> Vec<DiscoveredDevice> {
        self.devices
    }

    /// How many devices are held.
    pub fn len(&self) -> usize {
        self.devices.len()
    }

    /// Whether no device has been added yet.
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
}

#[cfg(test)]
#[path = "collector_tests.rs"]
mod tests;
