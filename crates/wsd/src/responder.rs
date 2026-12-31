//! The WS-Discovery responder's decisions, with no socket and no clock of
//! its own: a datagram in, at most one [`Reply`] out; a change of devices in,
//! the `Hello` and `Bye` messages it calls for out. [`crate::service`] puts
//! it on the wire; keeping the two apart is what lets every rule here (what
//! matches, what is dropped and why, what each answer says) be tested on
//! bytes, and fuzzed, without a network.
//!
//! go2rtc 1.9.15 never answers a `Probe` (measured 2026-12-01: its sockets
//! are its API, RTSP and WebRTC ports, never 3702); MediaMTX has no ONVIF.
//! The rules are the ones WS-Discovery 1.1 and the ONVIF Core discovery
//! chapter give, plus the amplification guards `docs/THREAT_MODEL.md` lists.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_onvif::match_rules::probe_matches;
use oxrtc_onvif::wsd::{AppSequence, Datagram, Dialect, Message, Probe, Target};
use oxrtc_onvif::xml::QName;

use crate::counters::Counters;
use crate::device::DeviceEntry;
use crate::limiter::{Limits, RateLimiter, Recent, Verdict};
use crate::random_message_id;
use crate::subnets::{LocalAddr, is_local_source};

/// WS-Discovery's `APP_MAX_DELAY`: an answer waits a random time up to this,
/// so that every device on a LAN does not answer one `Probe` at once.
pub const APP_MAX_DELAY: Duration = Duration::from_millis(APP_MAX_DELAY_MS);
const APP_MAX_DELAY_MS: u64 = 500;
/// The largest Probe or Resolve read: a few hundred bytes on the wire.
pub const MAX_REQUEST: usize = 16 * 1024;

/// A unicast answer, and how long to hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The envelope.
    pub data: Vec<u8>,
    /// The prober's address and port.
    pub to: SocketAddr,
    /// A random time up to [`APP_MAX_DELAY`].
    pub delay: Duration,
}

/// A multicast message and the local address it is to leave from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    /// The envelope.
    pub data: Vec<u8>,
    /// The host address (and so the interface) to send it from.
    pub via: LocalAddr,
}

struct Slot {
    entry: DeviceEntry,
    metadata_version: u32,
}

/// The responder's state.
pub struct Responder {
    slots: Vec<Slot>,
    extra_types: Vec<QName>,
    extra_scopes: Vec<String>,
    discoverable: bool,
    instance_id: u32,
    message_number: u32,
    locals: Vec<LocalAddr>,
    limiter: RateLimiter,
    recent: Recent,
    counters: Arc<Counters>,
}

impl Responder {
    /// A responder for `instance_id` (the start time, in seconds), adding
    /// `extra_types` and `extra_scopes` to what every device advertises.
    pub fn new(instance_id: u32, extra_types: Vec<QName>, extra_scopes: Vec<String>, limits: Limits) -> Self {
        Self {
            slots: Vec::new(),
            extra_types,
            extra_scopes,
            discoverable: true,
            instance_id,
            message_number: 0,
            locals: Vec::new(),
            limiter: RateLimiter::new(limits),
            recent: Recent::default(),
            counters: Arc::new(Counters::default()),
        }
    }

    /// The counters, shared with whoever logs them.
    pub fn counters(&self) -> Arc<Counters> {
        Arc::clone(&self.counters)
    }

    /// Whether `Probe`s are answered (`SetDiscoveryMode`).
    pub fn discoverable(&self) -> bool {
        self.discoverable
    }

    /// The version a device's metadata is at, if it is known.
    pub fn metadata_version(&self, endpoint: &str) -> Option<u32> {
        self.slots.iter().find(|s| s.entry.endpoint == endpoint).map(|s| s.metadata_version)
    }

    fn next_sequence(&mut self) -> AppSequence {
        self.message_number = self.message_number.wrapping_add(1).max(1);
        AppSequence { instance_id: self.instance_id, sequence_id: None, message_number: self.message_number }
    }

    fn types_of(&self, entry: &DeviceEntry) -> Vec<QName> {
        let mut types = entry.advertised_types();
        for extra in &self.extra_types {
            if !types.contains(extra) {
                types.push(extra.clone());
            }
        }
        types
    }

    fn scopes_of(&self, entry: &DeviceEntry) -> Vec<String> {
        let mut scopes = entry.scopes.clone();
        for extra in &self.extra_scopes {
            if !scopes.contains(extra) {
                scopes.push(extra.clone());
            }
        }
        scopes
    }

    /// One `Hello` per (interface, family) the device is reachable on.
    fn hellos_for(&mut self, index: usize) -> Vec<Announcement> {
        let Some(slot) = self.slots.get(index) else { return Vec::new() };
        let (entry, version) = (slot.entry.clone(), slot.metadata_version);
        let (types, scopes) = (self.types_of(&entry), self.scopes_of(&entry));
        let mut out = Vec::new();
        for via in self.interfaces() {
            let xaddrs = entry.xaddrs_on(&self.locals, &via.interface);
            if xaddrs.is_empty() {
                continue;
            }
            let seq = self.next_sequence();
            let target = Target {
                endpoint: entry.endpoint.clone(),
                types: types.clone(),
                scopes: scopes.clone(),
                xaddrs,
                metadata_version: version,
            };
            let hello = Datagram::hello(Dialect::V10, random_message_id(), seq, target);
            out.push(Announcement { data: hello.build().into_bytes(), via });
            Counters::bump(&self.counters.hellos);
        }
        out
    }

    fn byes_for(&mut self, endpoint: &str, version: u32) -> Vec<Announcement> {
        let mut out = Vec::new();
        for via in self.interfaces() {
            let seq = self.next_sequence();
            let target = Target { endpoint: endpoint.to_string(), metadata_version: version, ..Target::default() };
            let bye = Datagram::bye(Dialect::V10, random_message_id(), seq, target);
            out.push(Announcement { data: bye.build().into_bytes(), via });
            Counters::bump(&self.counters.byes);
        }
        out
    }

    /// One local address per (interface, family): where a multicast leaves.
    fn interfaces(&self) -> Vec<LocalAddr> {
        let mut out: Vec<LocalAddr> = Vec::new();
        for l in &self.locals {
            if !out.iter().any(|o| o.interface == l.interface && o.ip.is_ipv4() == l.ip.is_ipv4()) {
                out.push(l.clone());
            }
        }
        out
    }

    /// The host's addresses changed (a lease renewed, a cable plugged): every
    /// device is announced again, its metadata one version later.
    pub fn set_locals(&mut self, locals: Vec<LocalAddr>) -> Vec<Announcement> {
        if locals == self.locals {
            return Vec::new();
        }
        self.locals = locals;
        for slot in &mut self.slots {
            slot.metadata_version = slot.metadata_version.saturating_add(1);
        }
        if !self.discoverable {
            return Vec::new();
        }
        (0..self.slots.len()).flat_map(|i| self.hellos_for(i)).collect()
    }

    /// The devices are now `devices`: a new one is greeted, one that went is
    /// said goodbye, and one whose identity, scopes or service changed has
    /// its `MetadataVersion` bumped and is greeted again.
    pub fn set_devices(&mut self, devices: Vec<DeviceEntry>) -> Vec<Announcement> {
        let mut out = Vec::new();
        let previous = std::mem::take(&mut self.slots);
        let mut changed = Vec::new();
        for entry in devices {
            let version = match previous.iter().find(|s| s.entry.endpoint == entry.endpoint) {
                Some(old) if old.entry == entry => old.metadata_version,
                Some(old) => old.metadata_version.saturating_add(1),
                None => 1,
            };
            let same = previous.iter().any(|s| s.entry == entry);
            self.slots.push(Slot { entry, metadata_version: version });
            if !same {
                changed.push(self.slots.len() - 1);
            }
        }
        if self.discoverable {
            for old in &previous {
                if !self.slots.iter().any(|s| s.entry.endpoint == old.entry.endpoint) {
                    out.extend(self.byes_for(&old.entry.endpoint, old.metadata_version));
                }
            }
            for index in changed {
                out.extend(self.hellos_for(index));
            }
        }
        out
    }

    /// `SetDiscoveryMode`: `NonDiscoverable` says `Bye` and falls silent,
    /// `Discoverable` greets again.
    pub fn set_discoverable(&mut self, discoverable: bool) -> Vec<Announcement> {
        if self.discoverable == discoverable {
            return Vec::new();
        }
        self.discoverable = discoverable;
        if discoverable { (0..self.slots.len()).flat_map(|i| self.hellos_for(i)).collect() } else { self.goodbyes() }
    }

    /// A `Bye` for every device, for a responder that stops.
    pub fn goodbyes(&mut self) -> Vec<Announcement> {
        let all: Vec<(String, u32)> =
            self.slots.iter().map(|s| (s.entry.endpoint.clone(), s.metadata_version)).collect();
        all.into_iter().flat_map(|(endpoint, version)| self.byes_for(&endpoint, version)).collect()
    }

    /// `Hello` for every device (the start of the responder).
    pub fn greetings(&mut self) -> Vec<Announcement> {
        if !self.discoverable {
            return Vec::new();
        }
        (0..self.slots.len()).flat_map(|i| self.hellos_for(i)).collect()
    }

    /// Decides what, if anything, to answer to a datagram from `from`.
    pub fn handle(&mut self, datagram: &[u8], from: SocketAddr, now: Instant) -> Option<Reply> {
        // A Probe or a Resolve is a few hundred bytes; the group also carries
        // every other device's answers, which are not ours to read.
        let request = (datagram.len() <= MAX_REQUEST).then(|| Datagram::parse(datagram).ok()).flatten();
        let Some(request) = request.filter(|r| matches!(r.message, Message::Probe(_) | Message::Resolve(_))) else {
            Counters::bump(&self.counters.ignored_other);
            return None;
        };
        if !self.discoverable {
            return None;
        }
        if !is_local_source(&self.locals, from.ip()) {
            Counters::bump(&self.counters.dropped_spoofed);
            return None;
        }
        match &request.message {
            Message::Probe(probe) => self.answer_probe(&request, probe, from, now),
            Message::Resolve(endpoint) => {
                let index = self.slots.iter().position(|s| s.entry.endpoint == *endpoint);
                let Some(index) = index else {
                    Counters::bump(&self.counters.ignored_no_match);
                    return None;
                };
                self.admit(&request, from, now)?;
                let reply = self.build_reply(&[index], &request, from)?;
                Counters::bump(&self.counters.resolves_answered);
                Some(reply)
            }
            _ => None,
        }
    }

    fn answer_probe(&mut self, request: &Datagram, probe: &Probe, from: SocketAddr, now: Instant) -> Option<Reply> {
        let matching: Vec<usize> = (0..self.slots.len())
            .filter(|&i| {
                self.slots.get(i).is_some_and(|s| {
                    let (types, scopes) = (self.types_of(&s.entry), self.scopes_of(&s.entry));
                    probe_matches(&probe.match_by, &probe.types, &probe.scopes, &types, &scopes)
                })
            })
            .collect();
        if matching.is_empty() {
            Counters::bump(&self.counters.ignored_no_match);
            return None;
        }
        self.admit(request, from, now)?;
        let reply = self.build_reply(&matching, request, from)?;
        Counters::bump(&self.counters.probes_answered);
        Some(reply)
    }

    /// The repeat check and the rate limit, in that order: a repeat must not
    /// spend a token.
    fn admit(&mut self, request: &Datagram, from: SocketAddr, now: Instant) -> Option<()> {
        if let Some(id) = request.header.message_id.as_deref()
            && self.recent.repeated(from.ip(), id, now)
        {
            Counters::bump(&self.counters.dropped_repeat);
            return None;
        }
        if self.limiter.admit(from.ip(), now) != Verdict::Allow {
            Counters::bump(&self.counters.dropped_rate);
            return None;
        }
        Some(())
    }

    /// The answer to `request` in its own dialect and SOAP version, within
    /// the size bound: first every address and device, then one address each,
    /// then fewer devices.
    fn build_reply(&mut self, indexes: &[usize], request: &Datagram, from: SocketAddr) -> Option<Reply> {
        let mut matches: Vec<Target> = Vec::new();
        for &i in indexes {
            let slot = self.slots.get(i)?;
            let xaddrs = slot.entry.xaddrs_for_peer(&self.locals, from.ip());
            if xaddrs.is_empty() {
                continue;
            }
            matches.push(Target {
                endpoint: slot.entry.endpoint.clone(),
                types: self.types_of(&slot.entry),
                scopes: self.scopes_of(&slot.entry),
                xaddrs,
                metadata_version: slot.metadata_version,
            });
        }
        if matches.is_empty() {
            Counters::bump(&self.counters.dropped_unreachable);
            return None;
        }
        let max = self.limiter.limits().max_answer;
        let seq = self.next_sequence();
        let id = random_message_id();
        let mut keep_all_addresses = true;
        loop {
            let answer = match (&request.message, matches.first()) {
                (Message::Resolve(_), first) => {
                    Datagram::resolve_matches(request, id.clone(), seq.clone(), first.cloned())
                }
                _ => Datagram::probe_matches(request, id.clone(), seq.clone(), matches.clone()),
            };
            let data = answer.build().into_bytes();
            if data.len() <= max {
                let delay = Duration::from_millis(fastrand::u64(0..=APP_MAX_DELAY_MS));
                return Some(Reply { data, to: from, delay });
            }
            if keep_all_addresses {
                keep_all_addresses = false;
                matches.iter_mut().for_each(|m| m.xaddrs.truncate(1));
            } else if matches.len() > 1 {
                matches.pop();
            } else {
                Counters::bump(&self.counters.dropped_size);
                return None;
            }
        }
    }
}

#[cfg(test)]
#[path = "responder_tests.rs"]
mod tests;
