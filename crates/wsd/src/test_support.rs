//! What the live tests of this crate share: the interface they multicast on
//! and the one place they skip themselves.

use std::net::{IpAddr, Ipv4Addr};

use oxrtc_net::host_interfaces;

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
