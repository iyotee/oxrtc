//! The one place a test of this crate skips itself, for the unit tests (which
//! include this file) and the integration tests alike.

/// Skips where this host lacks what a test needs, and fails where
/// `OXRTC_NO_SKIP` is set: CI has it all (FFmpeg, a multicast-capable
/// interface, IPv6 in its containers too), so a skip there hides a test.
pub fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}
