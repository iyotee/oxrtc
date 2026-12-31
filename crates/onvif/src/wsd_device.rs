//! What a discovered device is (F18 OVA4): a [`Target`] read for its ONVIF
//! meaning - name, hardware, location, profiles, kind - and the addresses to
//! try, ranked and repaired.
//!
//! go2rtc 1.9.15 treats any answer whose text contains `onvif` as a camera
//! (a printer that mentions the word in a scope passes), keeps the whole
//! `XAddrs` string as one URL, and repairs only a leading `http://0.0.0.0`.
//! [`DiscoveredDevice::is_onvif`] asks for an ONVIF scope or an ONVIF type;
//! [`DiscoveredDevice::xaddrs_from`] returns every address, the unreachable
//! host of each replaced by the sender's, the ones no machine could use
//! dropped.

use std::net::IpAddr;

use crate::scope::{OnvifScopes, Profile, strip_base};
use crate::uri::{is_unreachable_host, split};
use crate::writer::ns;
use crate::wsd::{NS_DN, Target};

/// What the device is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    /// A camera or a video encoder (`NetworkVideoTransmitter`).
    Camera,
    /// A recorder (`NetworkVideoStorage`, or `NetworkVideoServer` / `Recorder`
    /// in a scope).
    Recorder,
    /// A monitor (`NetworkVideoDisplay`).
    Display,
    /// An analytics device (`NetworkVideoAnalytics`).
    Analytics,
    /// Only `tds:Device`: it speaks ONVIF and says no more.
    Device,
    /// Nothing ONVIF says: not an ONVIF device.
    Unknown,
}

/// A device that answered a Probe or announced itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    /// `urn:uuid:...` of its endpoint reference.
    pub endpoint: String,
    /// Every address it listed, as written.
    pub xaddrs: Vec<String>,
    /// Its types, resolved.
    pub types: Vec<crate::xml::QName>,
    /// Its scopes, as written.
    pub scopes: Vec<String>,
    /// `name/` of its scopes, decoded.
    pub name: Option<String>,
    /// `hardware/` of its scopes, decoded.
    pub hardware: Option<String>,
    /// The first `location/` of its scopes, decoded.
    pub location: Option<String>,
    /// Its `Profile/` scopes.
    pub profiles: Vec<Profile>,
    /// What it is.
    pub kind: DeviceKind,
    /// Its metadata version.
    pub metadata_version: u32,
}

impl DiscoveredDevice {
    /// Reads `target`.
    pub fn from_target(target: &Target) -> DiscoveredDevice {
        let scopes = OnvifScopes::parse(&target.scopes);
        let kind = kind_of(target, &scopes);
        DiscoveredDevice {
            endpoint: target.endpoint.clone(),
            xaddrs: target.xaddrs.clone(),
            types: target.types.clone(),
            scopes: target.scopes.clone(),
            name: scopes.name,
            hardware: scopes.hardware,
            location: scopes.locations.into_iter().next(),
            profiles: scopes.profiles,
            kind,
            metadata_version: target.metadata_version,
        }
    }

    /// Whether the device says it speaks ONVIF: an ONVIF type, or a scope
    /// under `onvif://www.onvif.org/`.
    pub fn is_onvif(&self) -> bool {
        self.kind != DeviceKind::Unknown
    }

    /// The addresses to try, from the best: the ones whose host this machine
    /// can reach, an `0.0.0.0` or loopback host replaced by `source` (the
    /// address the datagram came from, when there is one; the address is
    /// dropped when there is none), IPv4 before names before IPv6, an IPv6
    /// link-local address kept only with its scope id, `http` before
    /// `https` among equals, repeats removed.
    pub fn xaddrs_from(&self, source: Option<IpAddr>) -> Vec<String> {
        let mut ranked: Vec<(u8, usize, String)> = Vec::new();
        for (i, raw) in self.xaddrs.iter().enumerate() {
            let Some(parts) = split(raw).filter(|p| matches!(p.scheme.to_ascii_lowercase().as_str(), "http" | "https"))
            else {
                continue;
            };
            let usable = if is_unreachable_host(parts.host) {
                let Some(src) = source else { continue };
                parts.with_host(&src.to_string())
            } else {
                raw.clone()
            };
            let Some(host) = split(&usable).map(|p| (p.host.to_string(), p.scheme.to_ascii_lowercase())) else {
                continue;
            };
            let Some(rank) = host_rank(&host.0) else { continue };
            let rank = rank * 2 + u8::from(host.1 == "https");
            if !ranked.iter().any(|(_, _, a)| *a == usable) {
                ranked.push((rank, i, usable));
            }
        }
        ranked.sort_by_key(|(rank, i, _)| (*rank, *i));
        ranked.into_iter().map(|(_, _, a)| a).collect()
    }
}

/// 0: IPv4, 1: a name, 2: IPv6, 3: IPv6 link-local with its scope id; `None`
/// for a link-local IPv6 address without one (it cannot be used).
fn host_rank(host: &str) -> Option<u8> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some(0);
    }
    if !bare.contains(':') {
        return Some(1);
    }
    let (addr, scope) = match bare.split_once('%') {
        Some((a, s)) => (a, Some(s)),
        None => (bare, None),
    };
    let link_local = addr.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("fe80"));
    match (link_local, scope) {
        (true, None) | (_, Some("")) => None,
        (true, Some(_)) => Some(3),
        (false, _) => Some(2),
    }
}

fn kind_of(target: &Target, scopes: &OnvifScopes) -> DeviceKind {
    let mut camera = false;
    let mut recorder = false;
    let mut display = false;
    let mut analytics = false;
    let mut device = false;
    let onvif_ns = |q: &crate::xml::QName| q.ns.as_deref().is_none_or(|n| n == NS_DN || n == ns::TDS);
    for t in target.types.iter().filter(|t| onvif_ns(t)) {
        match t.local.as_str() {
            "NetworkVideoTransmitter" => camera = true,
            "NetworkVideoStorage" | "NetworkVideoServer" => recorder = true,
            "NetworkVideoDisplay" => display = true,
            "NetworkVideoAnalytics" => analytics = true,
            // A bare `Device` whose prefix says nothing is a printer's as much
            // as a camera's (`wsdp:Device` with `wsdp` undeclared): only
            // ONVIF's own counts (an undeclared `tds:` already reads as it).
            "Device" if t.ns.as_deref() == Some(ns::TDS) => device = true,
            _ => {}
        }
    }
    for t in &scopes.types {
        match t.to_ascii_lowercase().replace('_', "").as_str() {
            "networkvideotransmitter" | "videoencoder" | "audioencoder" | "ptz" => camera = true,
            "networkvideostorage" | "networkvideoserver" | "recorder" | "storage" => recorder = true,
            "networkvideodisplay" | "display" => display = true,
            "networkvideoanalytics" | "videoanalytics" | "analytics" => analytics = true,
            _ => {}
        }
    }
    let onvif_scope = target.scopes.iter().any(|s| strip_base(s).is_some());
    if recorder {
        DeviceKind::Recorder
    } else if display {
        DeviceKind::Display
    } else if analytics && !camera {
        DeviceKind::Analytics
    } else if camera {
        DeviceKind::Camera
    } else if device || onvif_scope {
        DeviceKind::Device
    } else {
        DeviceKind::Unknown
    }
}

#[cfg(test)]
#[path = "wsd_device_tests.rs"]
mod tests;
