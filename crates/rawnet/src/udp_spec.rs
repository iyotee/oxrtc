//! The plan of a listening MPEG-TS source, read from its spec:
//! `udp://0.0.0.0:1234`, `udp+mpegts://239.1.2.3:1234?source=10.0.0.5&interface=eth0`
//! and the fragments `#source=`, `#interface=`, `#buffer=KiB`, `#timeout=N`,
//! `#program=N`, `#probe=ms`, `#format=` and `#max_pps=`.
//!
//! MediaMTX 1.21.3's `udp://` and `udp+mpegts://` take an address and the
//! query `?source=` and `?interface=`; go2rtc 1.9.15 has no such source (its
//! users write `ffmpeg:udp://...`). The query is read as MediaMTX reads it and
//! the fragments are oxrtc's own, so a stream's source stays one string.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use oxrtc_core::{SourceSpec, SpecError};
use oxrtc_net::Interface;
use oxrtc_rawfmt::Format;

use crate::spec::{DEFAULT_MAX_PPS, MAX_MAX_PPS, address, invalid, number, query_value};

/// The schemes of the MPEG-TS listening source: MediaMTX's two spellings.
pub const UDP_SCHEMES: [&str; 2] = ["udp", "udp+mpegts"];

/// How long a transport stream is read before the tracks that have a picture
/// are announced without the others (`#probe=`).
pub const DEFAULT_PROBE_MS: u32 = 1000;
/// The shortest and longest `#probe=`.
pub const PROBE_MS_RANGE: (u32, u32) = (100, 30_000);

/// What a listening MPEG-TS (or raw bitstream) source listens for and how.
#[derive(Debug, Clone)]
pub struct UdpPlan {
    /// The address to listen on: a unicast address or a group.
    pub addr: SocketAddr,
    /// Only this sender's datagrams (`?source=` or `#source=`).
    pub source: Option<IpAddr>,
    /// The interface of a group.
    pub interface: Interface,
    /// The receive buffer asked for, in KiB.
    pub rcvbuf_kib: usize,
    /// Datagrams a second accepted.
    pub max_pps: u32,
    /// `#timeout=N`: how long the source may stay silent.
    pub timeout: Option<Duration>,
    /// `#probe=ms`: how much of the stream's own time is read before the
    /// tracks are announced.
    pub probe_ms: u32,
    /// `#program=N`: the program of a transport stream to read.
    pub program: Option<u16>,
    /// What the datagrams carry: MPEG-TS unless `#format=` says a raw
    /// bitstream.
    pub format: Format,
    /// `#fps=N` or `N/D` for a bitstream that does not say its rate.
    pub fps: Option<(u32, u32)>,
}

/// A value given in the query and in the fragment must be one value.
fn either<'a>(query: Option<&'a str>, fragment: Option<&'a str>, key: &str) -> Result<Option<&'a str>, SpecError> {
    match (query_value(query, key), fragment) {
        (Some(a), Some(b)) if a != b => Err(invalid(format!("?{key}= and #{key}= say two different things: give one"))),
        (Some(a), _) => Ok(Some(a)),
        (None, b) => Ok(b),
    }
}

fn fps(text: &str) -> Result<(u32, u32), SpecError> {
    let bad = || invalid("#fps is a rate such as 25 or 30000/1001");
    let (n, d) = match text.split_once('/') {
        Some((n, d)) => (n.parse::<u32>().map_err(|_| bad())?, d.parse::<u32>().map_err(|_| bad())?),
        None => (text.parse::<u32>().map_err(|_| bad())?, 1),
    };
    if n == 0 || d == 0 || n / d > 1000 {
        return Err(bad());
    }
    Ok((n, d))
}

impl UdpPlan {
    /// Reads a `udp:` or `udp+mpegts:` spec. `default_rcvbuf_kib` is
    /// `sources.udp_read_buffer_kib`.
    ///
    /// # Errors
    ///
    /// What is wrong with the spec, in words that never repeat a value it was
    /// given.
    pub fn parse(spec: &SourceSpec, default_rcvbuf_kib: usize) -> Result<Self, SpecError> {
        let (addr, query) = address(spec.target(), spec.scheme())?;
        let source = match either(query, spec.fragment("source"), "source")? {
            Some(ip) => Some(ip.parse::<IpAddr>().map_err(|_| invalid("the source is not an IP address"))?),
            None => None,
        };
        let interface = match either(query, spec.fragment("interface"), "interface")? {
            Some(text) => Interface::parse(text).map_err(|e| invalid(e.to_string()))?,
            None => Interface::Default,
        };
        let rcvbuf_kib = match spec.fragment("buffer") {
            Some(kib) => {
                let kib: usize = number(kib, "#buffer")?;
                if kib > oxrtc_net::MAX_UDP_READ_BUFFER_KIB {
                    return Err(invalid(format!("#buffer is at most {} KiB", oxrtc_net::MAX_UDP_READ_BUFFER_KIB)));
                }
                kib
            }
            None => default_rcvbuf_kib,
        };
        let max_pps = match spec.fragment("max_pps") {
            Some(pps) => number::<u32>(pps, "#max_pps")?.clamp(1, MAX_MAX_PPS),
            None => DEFAULT_MAX_PPS,
        };
        let timeout = match spec.fragment("timeout") {
            Some(_) => Some(spec.timeout(Duration::ZERO)?),
            None => None,
        };
        let probe_ms = match spec.fragment("probe") {
            Some(ms) => {
                let ms: u32 = number(ms, "#probe")?;
                if !(PROBE_MS_RANGE.0..=PROBE_MS_RANGE.1).contains(&ms) {
                    return Err(invalid(format!("#probe is {} to {} ms", PROBE_MS_RANGE.0, PROBE_MS_RANGE.1)));
                }
                ms
            }
            None => DEFAULT_PROBE_MS,
        };
        let program = spec.fragment("program").map(|n| number::<u16>(n, "#program")).transpose()?;
        let format = match spec.fragment("format") {
            Some(hint) => Format::parse_hint(hint).map_err(|e| invalid(e.to_string()))?,
            None => Format::MpegTs { stride: 188 },
        };
        if spec.scheme() == "udp+mpegts" && !matches!(format, Format::MpegTs { .. }) {
            return Err(invalid("udp+mpegts:// carries MPEG-TS: use udp:// with #format= for another format"));
        }
        if program.is_some() && !matches!(format, Format::MpegTs { .. }) {
            return Err(invalid("#program= selects a program of a transport stream"));
        }
        let fps = spec.fragment("fps").map(fps).transpose()?;
        Ok(Self { addr, source, interface, rcvbuf_kib, max_pps, timeout, probe_ms, program, format, fps })
    }

    /// Whether the datagrams are a transport stream.
    pub fn is_ts(&self) -> bool {
        matches!(self.format, Format::MpegTs { .. })
    }
}

#[cfg(test)]
#[path = "udp_spec_tests.rs"]
mod tests;
