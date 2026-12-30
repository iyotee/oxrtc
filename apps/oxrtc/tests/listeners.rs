//! Every socket the crates and the binary open is declared here with what
//! protects it (F20P3). A new listener that nobody declared fails this test:
//! that is how a protocol with its own, ninth, way of checking a password (or
//! none) is prevented. Read from the sources, test code left out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The calls that give a process a socket of its own.
const BINDS: [&str; 11] = [
    "TcpListener::bind(",
    "UnixListener::bind(",
    "UdpSocket::bind(",
    "UdpSocket::from_std(",
    "Socket::new(",
    "UdpListener::bind",
    "DiscoveryListener::bind(",
    "TcpEgress::bind(",
    "MulticastSender::bind_v",
    "bind_udp(",
    "bind_udp_in(",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Guard {
    /// A request is put to an `oxrtc_core::auth::Authorizer`.
    Contract,
    /// A credential of its own, not yet the contract's: the step that moves it
    /// is named.
    OwnCredential,
    /// The socket carries only a session that an authenticated request made.
    Session,
    /// Nothing asks for a credential, and the reason why is here.
    Open,
    /// The process calls out: nothing connects to it uninvited.
    Outbound,
    /// Makes sockets for another row of this table.
    Helper,
}

/// File, number of binding lines in it, what protects the sockets, and how.
const LISTENERS: &[(&str, usize, Guard, &str)] = &[
    (
        "apps/oxrtc/src/app.rs",
        2,
        Guard::Contract,
        "the API, plain and TLS: `oxrtc_api::Auth` (`Auth::Users` asks the contract; the legacy keys compare their own until F20A5 and F20H1)",
    ),
    ("apps/oxrtc/src/diag.rs", 1, Guard::OwnCredential, "`profiling.listen`: the profiler's credential (F20A5)"),
    (
        "apps/oxrtc/src/observe.rs",
        1,
        Guard::OwnCredential,
        "`metrics.listen`: the metrics page's credential (D166; F20A5)",
    ),
    (
        "apps/oxrtc/src/onvif_device.rs",
        1,
        Guard::OwnCredential,
        "`onvif.listen`: WS-Security and Digest of the ONVIF device (D199)",
    ),
    (
        "apps/oxrtc/src/recordings.rs",
        2,
        Guard::OwnCredential,
        "`playback.listen`, plain and TLS: the playback listener's credential (F20A5)",
    ),
    (
        "crates/api/src/edge.rs",
        1,
        Guard::Contract,
        "`api.unix_listen`: the API's router and its `Auth`, plus the socket file's permissions (D62)",
    ),
    (
        "crates/net/src/addr_class.rs",
        1,
        Guard::Outbound,
        "asks the system whether an address is one of this machine's (D238): a free port, closed at once; nothing is read or sent",
    ),
    (
        "crates/net/src/multicast.rs",
        1,
        Guard::Outbound,
        "asks the system which address a multicast group is reached from; nothing is read",
    ),
    ("crates/net/src/udp.rs", 2, Guard::Helper, "`UdpListener`, used by the rows of `rawnet` and `wsd`"),
    (
        "crates/rawnet/src/source.rs",
        1,
        Guard::Open,
        "a `udp://` or `rtp://` source the configuration names: the protocol carries no credential (THREAT_MODEL, the UDP source row)",
    ),
    ("crates/rawnet/src/udp_source.rs", 1, Guard::Open, "the same, the single-socket source"),
    (
        "crates/rtmp/src/server.rs",
        1,
        Guard::Open,
        "`rtmp.listen`, off unless the file gives it: no credential is asked yet, and `publish` and `play` are both refused (D243; SRV7 adds the authentication before either is served)",
    ),
    (
        "crates/rtsp-server/src/lib.rs",
        2,
        Guard::OwnCredential,
        "RTSP and RTSPS: `ReadAuth` and the publish token (F20P1 moves them to the contract)",
    ),
    (
        "crates/rtsp-server/src/udp/mod.rs",
        2,
        Guard::Session,
        "RTP and RTCP over UDP of a session that a SETUP made, taking datagrams from its peer's address only",
    ),
    ("crates/webrtc/src/client/mod.rs", 1, Guard::Outbound, "the media socket of a WebRTC source this server calls"),
    (
        "crates/webrtc/src/server.rs",
        2,
        Guard::Session,
        "WebRTC media over UDP and TCP: ICE credentials and DTLS-SRTP of a session made by an authorized WHEP, WHIP or socket message",
    ),
    ("crates/webrtc/src/socket.rs", 6, Guard::Helper, "`bind_udp` and `bind_udp_in`, used by the rows of `webrtc`"),
    (
        "crates/webrtc/src/tcp.rs",
        1,
        Guard::Session,
        "ICE-TCP: only a connection that opens with a STUN check of a live session is kept",
    ),
    ("crates/webrtc/src/turn/link.rs", 1, Guard::Outbound, "the client's side of a TURN allocation"),
    (
        "crates/wsd/src/probe.rs",
        2,
        Guard::Outbound,
        "the ONVIF discovery client: probes out, reads the answers to its own probe",
    ),
    (
        "crates/wsd/src/service.rs",
        3,
        Guard::Open,
        "WS-Discovery on the LAN's multicast group: the protocol has no credential; off unless configured (D102)",
    ),
    (
        "crates/wsd/src/socket.rs",
        6,
        Guard::Helper,
        "`DiscoveryListener` and `MulticastSender`, used by the other two rows of `wsd`",
    ),
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether the file holds only test code, by its name.
fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with("_tests.rs")
        || name.ends_with("_fake.rs")
        || path.contains("/fake/")
        || path.contains("/tests/")
        || name.starts_with("fuzzing")
        || name.starts_with("testing")
        || name == "testkit.rs"
}

/// The lines of `source` that bind a socket outside its inline test module.
fn binding_lines(source: &str) -> usize {
    let mut lines = source.lines().peekable();
    let mut count = 0;
    while let Some(line) = lines.next() {
        // An inline test module is the end of a file's production code.
        if line.starts_with("#[cfg(test)]") {
            let next = lines.peek().copied().unwrap_or_default();
            if next.starts_with("mod ") && next.trim_end().ends_with('{') {
                break;
            }
        }
        let code = line.split("//").next().unwrap_or_default();
        if BINDS.iter().any(|call| code.contains(call)) {
            count += 1;
        }
    }
    count
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

fn scanned() -> BTreeMap<String, usize> {
    let mut found = BTreeMap::new();
    for top in ["crates", "apps"] {
        for member in std::fs::read_dir(root().join(top)).unwrap() {
            let src = member.unwrap().path().join("src");
            if !src.is_dir() {
                continue;
            }
            let mut files = Vec::new();
            rust_files(&src, &mut files);
            for file in files {
                let shown = file.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/");
                if is_test_file(&shown) {
                    continue;
                }
                let count = binding_lines(&std::fs::read_to_string(&file).unwrap());
                if count > 0 {
                    found.insert(shown, count);
                }
            }
        }
    }
    found
}

#[test]
fn every_socket_is_declared_with_what_protects_it() {
    let declared: BTreeMap<String, usize> =
        LISTENERS.iter().map(|(file, count, ..)| ((*file).to_owned(), *count)).collect();
    assert_eq!(declared.len(), LISTENERS.len(), "a file is declared twice");
    let found = scanned();
    assert_eq!(
        found, declared,
        "left: the sockets the sources open; right: LISTENERS in apps/oxrtc/tests/listeners.rs. A new socket needs \
         its row, with the Authorizer that protects it or why none does"
    );
}

#[test]
fn a_row_that_claims_the_contract_reaches_it() {
    // `Contract` is a claim about the code, not a wish: the API's middleware is
    // where those rows' requests go, and it asks an `Authorizer`.
    let gate = std::fs::read_to_string(root().join("crates/api/src/authz/gate.rs")).unwrap();
    assert!(gate.contains("oxrtc_core::auth::"), "the API's gate no longer asks the contract");
    for (file, _, guard, how) in LISTENERS {
        assert!(!how.is_empty(), "{file} says nothing");
        if *guard == Guard::Contract {
            assert!(how.contains("Auth"), "{file} claims the contract and names no Auth");
        }
    }
}

#[test]
fn the_scan_sees_a_socket_and_skips_comments_and_test_modules() {
    let source = "fn a() { TcpListener::bind(x); }\n// UdpSocket::bind(y)\nfn b() {\n    socket2::Socket::new(d, t, p);\n}\n\
                  #[cfg(test)]\nmod tests {\n    fn c() { TcpListener::bind(z); }\n}\n";
    assert_eq!(binding_lines(source), 2);
    assert!(is_test_file("crates/webrtc/src/source/whep_fake.rs"));
    assert!(!is_test_file("crates/webrtc/src/server.rs"));
}
