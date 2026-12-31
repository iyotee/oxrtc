//! The one place the integration tests draw a port from, for a program that
//! binds it itself a moment later (go2rtc, MediaMTX, FFmpeg, oxrtc's own
//! binary). Included by path, so that a crate's tests take no dependency for it:
//! `#[path = "../../net/tests/ports/mod.rs"] mod ports;`.
//!
//! A port got from a bind to port 0 and released is one the system hands out
//! again: to another test's listener, to any connection's own end, or to the
//! very dial that waits for the program, which is then connected to itself and
//! reads nothing for ever. A test that keeps its listener has no such trouble
//! and binds to port 0.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::hash::{BuildHasher, Hasher};
use std::net::{TcpListener, UdpSocket};
use std::sync::{Mutex, PoisonError};

/// Below the ports a system gives by itself (32768 and up on Linux, 49152 and
/// up on Windows), and clear of the ones openIVR's own instances listen on on a
/// developer's machine (21984, 28554).
const DRAWN_PORTS: std::ops::Range<u16> = 22_000..28_000;

/// The ports this process drew: two tests of one binary never get the same.
static DRAWN: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

/// A port of 127.0.0.1 that TCP and UDP could both bind a moment ago (two
/// questions on Windows, where Hyper-V reserves ranges per protocol), and that
/// no other test of this process was given. Always even, with the UDP port after
/// it free too: an RTP sender's RTCP goes there.
pub fn free_port() -> u16 {
    let bound = |port: u16| UdpSocket::bind(("127.0.0.1", port)).is_ok();
    for _ in 0..500 {
        // The standard library's per-instance hash seed: random enough here, and
        // different in the test binaries that run beside this one.
        let draw = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let pairs = u64::from((DRAWN_PORTS.end - DRAWN_PORTS.start) / 2);
        let port = DRAWN_PORTS.start + u16::try_from(draw % pairs).unwrap() * 2;
        let free = TcpListener::bind(("127.0.0.1", port)).is_ok() && bound(port) && bound(port + 1);
        if free && DRAWN.lock().unwrap_or_else(PoisonError::into_inner).insert(port) {
            return port;
        }
    }
    panic!("no free port in 500 draws of {DRAWN_PORTS:?}");
}
