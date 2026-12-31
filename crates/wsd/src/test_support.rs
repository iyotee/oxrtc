//! What the live tests of this crate share: the interface they multicast on
//! and the one place they skip themselves.

use std::net::{IpAddr, Ipv4Addr};

use oxrtc_net::host_interfaces;
use oxrtc_onvif::writer::ns;
use oxrtc_onvif::wsd::{Datagram, Dialect, Message, NS_DN, Probe, Target};
use oxrtc_onvif::xml::QName;

/// Every live test of this crate multicasts on the same group and port 3702 of
/// the same interface, so a fixture or a responder started by one test answers
/// the probe of another (a spoofed-answer test would then see the other test's
/// device). The live tests take this lock in turn instead of running side by
/// side.
pub static LIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Skips where this host lacks what a test needs, and fails where
/// `OXRTC_NO_SKIP` is set (CI): a skip there would hide a test that never ran.
pub fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

/// The interface a live test multicasts on.
///
/// This programme's LAN courtesy (`PLAN-F18-ONVIF.md` section 0): on the
/// development PC every live test is pinned to one of its Hyper-V interfaces
/// (`ipconfig`, 2026-12-08), never to the owner's LAN. Where `OXRTC_NO_SKIP`
/// is set (CI: a runner whose only networks are its own) the first up,
/// non-loopback, non-link-local IPv4 interface is used instead, so the tests
/// run there too. `None` otherwise: the test then skips instead of touching
/// whatever interface happens to be there.
pub fn live_interface() -> Option<Ipv4Addr> {
    let table = host_interfaces().ok()?;
    let known = [Ipv4Addr::new(172, 18, 160, 1), Ipv4Addr::new(172, 26, 112, 1)];
    if let Some(ip) = known.into_iter().find(|ip| table.iter().any(|e| e.ip == IpAddr::V4(*ip) && e.up)) {
        return Some(ip);
    }
    // Outside CI nothing else is touched.
    std::env::var_os("OXRTC_NO_SKIP")?;
    table.into_iter().find_map(|e| match e.ip {
        IpAddr::V4(ip) if e.up && !e.loopback && !ip.is_link_local() => Some(ip),
        _ => None,
    })
}

/// A Probe as a client sends it: `dn:` and `tds:` types, any scopes.
pub fn build_probe(message_id: &str, types: &[&str], scopes: &[&str]) -> Vec<u8> {
    let types = types
        .iter()
        .map(|t| match t.split_once(':') {
            Some(("dn", local)) => QName::new(NS_DN, local),
            Some(("tds", local)) => QName::new(ns::TDS, local),
            _ => QName::local(*t),
        })
        .collect();
    let probe = Probe { types, scopes: scopes.iter().map(|s| (*s).to_string()).collect(), ..Probe::default() };
    Datagram::probe(Dialect::V10, message_id.to_string(), probe).build().into_bytes()
}

/// What a test asks of a datagram it heard.
#[derive(Debug, Default)]
pub struct Heard {
    pub relates_to: Option<String>,
    pub matches: Vec<Target>,
    pub bye: bool,
}

pub fn parse_envelope(data: &[u8]) -> Heard {
    let Ok(datagram) = Datagram::parse(data) else { return Heard::default() };
    let mut heard = Heard { relates_to: datagram.header.relates_to, ..Heard::default() };
    match datagram.message {
        Message::ProbeMatches(all) => heard.matches = all,
        Message::Hello(t) => heard.matches = vec![t],
        Message::Bye(t) => {
            heard.matches = vec![t];
            heard.bye = true;
        }
        Message::ResolveMatches(found) => heard.matches = found.into_iter().collect(),
        Message::Probe(_) | Message::Resolve(_) => {}
    }
    heard
}
