//! The harness of the `wsd_responder` fuzz target (`fuzz/`) and its stable
//! property tests: a stream of datagrams, from sources on and off the local
//! subnets, at moments the input chooses, fed to a [`Responder`] that holds
//! two devices. What a hostile LAN peer can make the responder say is
//! bounded here: never more answers than the limits allow, never one larger
//! than 4 KiB, never one to a source off every local subnet, never one to a
//! datagram that is not a `Probe` or a `Resolve` or that matches no device,
//! and never a panic.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use oxrtc_onvif::match_rules::probe_matches;
use oxrtc_onvif::wsd::{Datagram, Message};

use crate::device::{DeviceEntry, onvif_types};
use crate::fuzzing::decode_stream;
use crate::limiter::Limits;
use crate::responder::{APP_MAX_DELAY, MAX_REQUEST, Responder};
use crate::subnets::LocalAddr;

/// The documented bounds (`docs/DECISIONS.md`), written out here and not read
/// from `Limits::default()`: a limit loosened by mistake must fail this
/// target, not move it along.
const PER_SECOND: usize = 2;
const PER_MINUTE: usize = 10;
const GLOBAL_PER_SECOND: usize = 50;
const MAX_ANSWER: usize = 4096;

fn local(ip: [u8; 4], prefix: u8, name: &str) -> LocalAddr {
    LocalAddr { ip: IpAddr::V4(Ipv4Addr::from(ip)), prefix, interface: name.into(), index: Some(1) }
}

fn device(endpoint: &str, scopes: &[&str]) -> DeviceEntry {
    DeviceEntry {
        endpoint: endpoint.into(),
        types: Vec::new(),
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        listen: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        port: 8080,
        path: "/onvif/device_service".into(),
        tls: false,
    }
}

/// The source address a byte stands for: on the first local subnet, on the
/// second, off both (a spoofed or routed source), or this host's loopback.
fn source_of(byte: u8) -> SocketAddr {
    let ip = match byte & 3 {
        0 => [192, 168, 1, byte | 1],
        1 => [10, 0, 0, byte | 1],
        2 => [203, 0, 113, byte | 1],
        _ => [127, 0, 0, 1],
    };
    SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), 4000 + u16::from(byte))
}

/// The fuzz target's entry point.
pub fn wsd_responder(data: &[u8]) -> Result<(), String> {
    let limits = Limits::default();
    let mut responder = Responder::new(1, Vec::new(), Vec::new(), limits);
    responder.set_locals(vec![local([192, 168, 1, 10], 24, "eth0"), local([10, 0, 0, 1], 24, "eth1")]);
    let devices = vec![
        device("urn:uuid:cam-a", &["onvif://www.onvif.org/type/video_encoder", "onvif://www.onvif.org/name/A"]),
        device("urn:uuid:cam-b", &["onvif://www.onvif.org/Profile/S", "onvif://www.onvif.org/name/B"]),
    ];
    responder.set_devices(devices.clone());
    let types = onvif_types();

    let base = Instant::now();
    let mut clock = Duration::ZERO;
    let mut answered: Vec<(IpAddr, Duration)> = Vec::new();
    for (byte, datagram) in decode_stream(data) {
        // The first byte of the datagram's own first two bytes moves the
        // clock, so a stream can sit inside one second or span minutes.
        clock += Duration::from_millis(u64::from(datagram.first().copied().unwrap_or(0)) * 4);
        let from = source_of(byte);
        let request = (datagram.len() <= MAX_REQUEST).then(|| Datagram::parse(&datagram).ok()).flatten();
        let must_stay_silent = match request.as_ref().map(|r| &r.message) {
            Some(Message::Probe(p)) => {
                !devices.iter().any(|d| probe_matches(&p.match_by, &p.types, &p.scopes, &types, &d.scopes))
            }
            Some(Message::Resolve(endpoint)) => !devices.iter().any(|d| d.endpoint == *endpoint),
            _ => true,
        };
        let Some(reply) = responder.handle(&datagram, from, base + clock) else { continue };
        if must_stay_silent {
            return Err(format!("answered a request that matches nothing: {request:?}"));
        }
        if reply.data.len() > MAX_ANSWER {
            return Err(format!("an answer of {} bytes, bound {MAX_ANSWER}", reply.data.len()));
        }
        if reply.to != from || reply.delay > APP_MAX_DELAY {
            return Err("an answer to the wrong address or later than APP_MAX_DELAY".into());
        }
        if byte & 3 == 2 {
            return Err(format!("answered a source off every local subnet: {from}"));
        }
        let named = match Datagram::parse(&reply.data).map(|d| d.message) {
            Ok(Message::ProbeMatches(all)) => all,
            Ok(Message::ResolveMatches(found)) => found.into_iter().collect(),
            other => return Err(format!("an answer that is no answer: {other:?}")),
        };
        for target in named {
            if !devices.iter().any(|d| d.endpoint == target.endpoint) {
                return Err(format!("an answer naming an unknown device: {:?}", target.endpoint));
            }
        }
        answered.push((from.ip(), clock));
        let within = |window: Duration, who: Option<IpAddr>| {
            answered.iter().filter(|(ip, t)| who.is_none_or(|w| *ip == w) && clock.saturating_sub(*t) < window).count()
        };
        if within(Duration::from_secs(1), Some(from.ip())) > PER_SECOND
            || within(Duration::from_secs(60), Some(from.ip())) > PER_MINUTE
            || within(Duration::from_secs(1), None) > GLOBAL_PER_SECOND
        {
            return Err("the rate limits were exceeded".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_responder_tests.rs"]
mod tests;
