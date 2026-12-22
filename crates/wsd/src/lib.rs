//! WS-Discovery over UDP multicast (OASIS WS-Discovery 1.1, the ONVIF Core
//! discovery chapter): the [`probe::Probe`] client an `onvif://` source or
//! `GET /api/onvif` can drive to find cameras on the LAN, and the responder
//! half (`OVD2`): [`responder::Responder`] decides what to say (what a
//! `Probe` or `Resolve` matches, what is dropped and why, `Hello`, `Bye`,
//! the amplification limits) with no socket, and [`service::ResponderService`]
//! puts it on the wire. go2rtc never answers a `Probe` (measured 2026-12-01:
//! its sockets are its API, RTSP and WebRTC ports only, never 3702) and
//! MediaMTX has no ONVIF.
//!
//! No XML parser is in the dependency graph (`PLAN-F18-ONVIF.md` section
//! 1.1): [`message`] is a small, bounded reader and writer of the handful of
//! elements WS-Discovery needs, written here because this step (`OVD1`) runs
//! before `oxrtc-onvif`'s typed messages (`OVA4`) land. Once they do, this
//! module is replaced by them (its functions are deliberately the same
//! shape: a message in, a message out) and this crate stops carrying its own
//! XML.
//!
//! The socket layer ([`socket`]) does not write its own multicast-membership
//! code: `oxrtc-net`'s [`oxrtc_net::UdpListener`] already joins a group on
//! every up, non-loopback interface (`Interface::All`) with the right
//! `SO_REUSEADDR` handling (port 3702 is shared with the host's own
//! discovery services: on Windows `dasHost.exe` already holds `0.0.0.0:3702`
//! twice, measured 2026-12-01), so [`socket::DiscoveryListener`] is built on
//! it rather than repeating it (`oxrtc-net`'s own `host_interfaces`,
//! `select_v4`/`select_v6` and `Interface` cover the interface selection
//! this crate needs too: no `if-addrs` dependency of its own). Only the
//! *send* side (picking the interface a multicast datagram leaves from,
//! `IP_MULTICAST_IF`) is new: `oxrtc-net` has no sender-side multicast
//! helper yet, and this crate's `Cargo.toml` carries `socket2` for exactly
//! that (already in the graph through `oxrtc-net` and `oxrtc-webrtc`).
#![forbid(unsafe_code)]

pub mod announce;
pub mod collector;
pub mod counters;
pub mod device;
/// Harnesses for the fuzz targets (`fuzz/`) and their stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_responder;
pub mod limiter;
pub mod matching;
pub mod message;
pub mod probe;
pub mod request;
pub mod responder;
pub mod service;
pub mod socket;
pub mod subnets;
#[cfg(test)]
mod test_support;

pub use collector::{DiscoveredDevice, MAX_DEVICES};
pub use probe::{Probe, ProbeError, ProbeSpec};
pub use responder::Responder;
pub use service::{ResponderConfig, ResponderError, ResponderService};
pub use socket::{DiscoverySocketError, MulticastSender};

/// The WS-Discovery multicast group and port every ONVIF device and client
/// uses (OASIS WS-Discovery 1.1): `239.255.255.250:3702` over IPv4.
pub const WSD_PORT: u16 = 3702;

/// The IPv4 WS-Discovery multicast group.
pub const WSD_GROUP_V4: std::net::Ipv4Addr = std::net::Ipv4Addr::new(239, 255, 255, 250);

/// The IPv6 WS-Discovery multicast group (link-local scope, `ff02::c`).
pub const WSD_GROUP_V6: std::net::Ipv6Addr = std::net::Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0x000c);

/// The TTL/hop limit Home Assistant's `WSDiscovery` client uses
/// (`config_flow.py` line 61, `ttl=4`): oxrtc's own sends match it so that a
/// router between the operator and a camera that forwards a TTL-4 ONVIF
/// probe also forwards oxrtc's.
pub const DEFAULT_TTL: u32 = 4;
