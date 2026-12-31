//! Folds what several datagrams say into one device each: a camera answers
//! every repeat of a `Probe` on every interface it has, and may say `Hello`
//! too. The messages themselves are read by [`oxrtc_onvif::wsd`] (the one
//! WS-Discovery codec of this project, D236), and what a device is - its name,
//! its kind, which of its addresses can be reached - by
//! [`oxrtc_onvif::wsd_device`].

use std::net::SocketAddr;

use oxrtc_onvif::wsd::Target;
use oxrtc_onvif::wsd_device::DiscoveredDevice;

/// The most devices one probe keeps: a hostile LAN answers with as many
/// endpoint references as it likes.
pub const MAX_DEVICES: usize = 1024;

/// The most types, scopes or addresses one device keeps over all of its
/// answers (each answer is already bounded by the codec).
pub const MAX_MERGED: usize = 64;

/// One device found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What it says it is. `device.xaddrs` are the addresses to try, the best
    /// first: an `0.0.0.0` or loopback host replaced by [`Found::from`], a
    /// link-local IPv6 address without a usable scope id left out.
    pub device: DiscoveredDevice,
    /// Where its first answer came from.
    pub from: SocketAddr,
}

/// A scope-less link-local IPv6 address gets the zone of the interface the
/// answer arrived on: without one it cannot be connected to.
fn scoped(raw: &str, zone: Option<u32>) -> String {
    if let Some(zone) = zone
        && let Some(after) = raw.strip_prefix("http://[fe80:")
        && let Some((host, rest)) = after.split_once(']')
        && !host.contains('%')
    {
        return format!("http://[fe80:{host}%{zone}]{rest}");
    }
    raw.to_string()
}

fn merge<T: Clone + PartialEq>(into: &mut Vec<T>, add: &[T]) {
    for item in add {
        if into.len() >= MAX_MERGED {
            return;
        }
        if !into.contains(item) {
            into.push(item.clone());
        }
    }
}

/// The devices of one probe, merged and bounded.
#[derive(Debug, Default)]
pub struct Collector {
    devices: Vec<(Target, SocketAddr)>,
}

impl Collector {
    /// An empty collector.
    pub fn new() -> Self {
        Self::default()
    }

    /// Folds one match, received from `from`, into the devices: the same
    /// endpoint reference is the same device; with none on either side, a
    /// shared address is.
    pub fn add(&mut self, target: &Target, from: SocketAddr, receiving_scope: Option<u32>) {
        let mut seen = Target { endpoint: target.endpoint.clone(), ..Target::default() };
        seen.metadata_version = target.metadata_version;
        let xaddrs: Vec<String> = target.xaddrs.iter().map(|x| scoped(x, receiving_scope)).collect();
        merge(&mut seen.xaddrs, &xaddrs);
        merge(&mut seen.types, &target.types);
        merge(&mut seen.scopes, &target.scopes);
        let existing = self.devices.iter_mut().find(|(d, _)| {
            if d.endpoint.is_empty() || seen.endpoint.is_empty() {
                seen.xaddrs.iter().any(|x| d.xaddrs.contains(x))
            } else {
                d.endpoint == seen.endpoint
            }
        });
        if let Some((device, _)) = existing {
            if device.endpoint.is_empty() {
                device.endpoint = seen.endpoint;
            }
            device.metadata_version = device.metadata_version.max(seen.metadata_version);
            merge(&mut device.types, &seen.types);
            merge(&mut device.scopes, &seen.scopes);
            merge(&mut device.xaddrs, &seen.xaddrs);
            return;
        }
        if self.devices.len() < MAX_DEVICES {
            self.devices.push((seen, from));
        }
    }

    /// The devices, in the order first heard.
    pub fn into_devices(self) -> Vec<Found> {
        self.devices
            .into_iter()
            .map(|(target, from)| {
                let mut device = DiscoveredDevice::from_target(&target);
                device.xaddrs = device.xaddrs_from(Some(from.ip()));
                Found { device, from }
            })
            .collect()
    }

    /// How many devices were collected.
    pub fn len(&self) -> usize {
        self.devices.len()
    }

    /// Whether none was.
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
}

#[cfg(test)]
#[path = "collector_tests.rs"]
mod tests;
