//! The `Transport` header of a `SETUP`: what a client offers, which offer this
//! server takes, and the answer, written from numbers this server chose.
//!
//! The header is read whole by a parser of its own (RFC 2326 section 12.39,
//! ports as RFC 3550; `rtsp-types`' reader of this header indexes and
//! asserts on a lone quote in `mode=` and `dest_addr=`, so a request could
//! stop its connection's task): every
//! offer of the list, in the client's order, each as a typed [`Offer`] (lower
//! transport, profile, interleaved channels, ports, mode, and the
//! destination, source, TTL and SSRC when they are well formed). The first
//! offer, in that order, that this server's `rtsp.transports` allows and it
//! can run is the one answered ([`choose`]), as gortsplib does for MediaMTX;
//! when none is, the request is `461`. A header that is too long, lists too
//! many offers or is not well formed is `400`.
//!
//! Nothing a client wrote is ever written back: the answer ([`tcp_answer`])
//! is made of the channels and SSRC the server granted. A `destination=`
//! names an address to send to, which is never the client's to choose (a
//! reflection), so no text of it is kept at all: it is an address or nothing.

use std::net::IpAddr;

use crate::conn::Req;

/// Most offers a `Transport` header may list. A client names a handful (TCP,
/// UDP, multicast, with and without SRTP); more is a probe.
pub(crate) const MAX_OFFERS: usize = 8;

/// Longest `Transport` header, in bytes.
pub(crate) const MAX_HEADER_BYTES: usize = 512;

/// How a session's media travel (`rtsp.transports`, MediaMTX's
/// `rtspTransports`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LowerTransport {
    /// RTP interleaved in the RTSP connection (`RTP/AVP/TCP`).
    Tcp,
    /// RTP over UDP to the client (`RTP/AVP;unicast`).
    Udp,
    /// RTP over UDP to a multicast group (`RTP/AVP;multicast`).
    Multicast,
}

impl LowerTransport {
    /// The name a configuration uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Multicast => "multicast",
        }
    }
}

/// What always runs: TCP. UDP runs when the shared sockets are bound
/// (`rtsp.udp_listen`, F13S2); multicast is the step after (F13S4), and a set
/// that names it still answers `461` to its offers until it runs.
const RUNNING: [LowerTransport; 1] = [LowerTransport::Tcp];

/// Which end of a session asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// A reader: `DESCRIBE`, `SETUP`, `PLAY`.
    Reader,
    /// A publisher: `ANNOUNCE`, `SETUP`, `RECORD`.
    Publisher,
}

/// The RTP profile of an offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    /// `RTP/AVP`.
    Avp,
    /// `RTP/SAVP` (SRTP).
    Savp,
    /// `AVPF`, `SAVPF` or one this server does not know.
    Other,
}

/// One offer of a `Transport` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Offer {
    /// How the media would travel; `None` for a transport this server does
    /// not know (SCTP, a non-RTP one).
    pub(crate) lower: Option<LowerTransport>,
    pub(crate) profile: Profile,
    /// `interleaved=a-b`, as a pair (`a-(a+1)` for a lone `a`).
    pub(crate) channels: Option<(u8, u8)>,
    /// `client_port=a-b`, as a pair.
    pub(crate) client_ports: Option<(u16, u16)>,
    /// `server_port=a-b`, as a pair.
    pub(crate) server_ports: Option<(u16, u16)>,
    /// `destination=` when it is an IP address. Never used to send anywhere
    /// but where the client's connection comes from.
    pub(crate) destination: Option<IpAddr>,
    /// `source=` when it is an IP address.
    pub(crate) source: Option<IpAddr>,
    pub(crate) ttl: Option<u8>,
    /// The first `ssrc=` that is a number.
    pub(crate) ssrc: Option<u32>,
    /// `mode=` names PLAY.
    pub(crate) mode_play: bool,
    /// `mode=` names RECORD.
    pub(crate) mode_record: bool,
}

/// Why a header is refused (`400`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bad {
    TooLong,
    TooMany,
    NotWellFormed,
    /// `interleaved=` that is no pair of channels (the same twice, backwards,
    /// or a lone 255, whose RTCP channel does not exist).
    Channels,
    /// `client_port=` or `server_port=` that is no pair of ports (zero,
    /// backwards, or a lone 65535).
    Ports,
}

impl Bad {
    /// A sentence for a log line; never quotes the header.
    pub(crate) fn why(self) -> &'static str {
        match self {
            Self::TooLong => "Transport header too long",
            Self::TooMany => "Transport header lists too many offers",
            Self::NotWellFormed => "Transport header not well formed",
            Self::Channels => "interleaved channels are no pair",
            Self::Ports => "ports are no pair",
        }
    }
}

fn channel_pair(first: u8, second: Option<u8>) -> Result<(u8, u8), Bad> {
    let second = match second {
        Some(second) => second,
        None => first.checked_add(1).ok_or(Bad::Channels)?,
    };
    if second <= first {
        return Err(Bad::Channels);
    }
    Ok((first, second))
}

fn port_pair(first: u16, second: Option<u16>) -> Result<(u16, u16), Bad> {
    let second = match second {
        Some(second) => second,
        None => first.checked_add(1).ok_or(Bad::Ports)?,
    };
    if first == 0 || second <= first {
        return Err(Bad::Ports);
    }
    Ok((first, second))
}

/// Splits `text` at `separator`, except inside a double-quoted string (a
/// backslash escapes the next byte there). `None` when a quote is left open.
fn split_outside_quotes(text: &str, separator: u8) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0usize, false, false);
    for (at, byte) in text.bytes().enumerate() {
        match (quoted, escaped, byte) {
            (true, true, _) => escaped = false,
            (true, false, b'\\') => escaped = true,
            (true, false, b'"') => quoted = false,
            (false, _, b'"') => quoted = true,
            (false, _, b) if b == separator => {
                parts.push(text.get(start..at)?);
                start = at + 1;
            }
            _ => {}
        }
    }
    if quoted {
        return None;
    }
    parts.push(text.get(start..)?);
    Some(parts)
}

/// `a` or `a-b`, two numbers.
fn pair<T: std::str::FromStr>(value: &str) -> Result<(T, Option<T>), ()> {
    let (first, second) = match value.split_once('-') {
        Some((first, second)) => (first, Some(second)),
        None => (value, None),
    };
    let number = |text: &str| text.trim().parse::<T>().map_err(|_| ());
    Ok((number(first)?, second.map(number).transpose()?))
}

fn unquoted(value: &str) -> &str {
    let value = value.trim();
    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value)
}

fn offer(text: &str) -> Result<Offer, Bad> {
    let parts = split_outside_quotes(text, b';').ok_or(Bad::NotWellFormed)?;
    let (spec, params) = parts.split_first().ok_or(Bad::NotWellFormed)?;
    let mut offer = Offer {
        lower: None,
        profile: Profile::Other,
        channels: None,
        client_ports: None,
        server_ports: None,
        destination: None,
        source: None,
        ttl: None,
        ssrc: None,
        mode_play: false,
        mode_record: false,
    };
    // `RTP/AVP`, `RTP/AVP/TCP`, `RTP/SAVP/UDP`: anything else is a
    // transport this server does not know, kept in the list for its place.
    let words: Vec<String> = spec.split('/').map(|w| w.trim().to_ascii_uppercase()).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (profile, lower) = match words.as_slice() {
        ["RTP", profile] => (*profile, Some("UDP")),
        ["RTP", profile, lower] => (*profile, Some(*lower)),
        _ => return Ok(offer),
    };
    offer.profile = match profile {
        "AVP" => Profile::Avp,
        "SAVP" => Profile::Savp,
        _ => Profile::Other,
    };
    let (mut unicast, mut multicast) = (false, false);
    for param in params {
        let (name, value) = match param.split_once('=') {
            Some((name, value)) => (name.trim().to_ascii_lowercase(), Some(value)),
            None => (param.trim().to_ascii_lowercase(), None),
        };
        match (name.as_str(), value) {
            ("unicast", _) => unicast = true,
            ("multicast", _) => multicast = true,
            ("interleaved", Some(value)) => {
                let (first, second) = pair::<u8>(value).map_err(|()| Bad::Channels)?;
                offer.channels = Some(channel_pair(first, second)?);
            }
            ("client_port", Some(value)) => {
                let (first, second) = pair::<u16>(value).map_err(|()| Bad::Ports)?;
                offer.client_ports = Some(port_pair(first, second)?);
            }
            ("server_port", Some(value)) => {
                let (first, second) = pair::<u16>(value).map_err(|()| Bad::Ports)?;
                offer.server_ports = Some(port_pair(first, second)?);
            }
            // A number promised and not given is not "no preference".
            ("interleaved", None) => return Err(Bad::Channels),
            ("client_port" | "server_port", None) => return Err(Bad::Ports),
            // What follows is advice, read when well formed and left alone
            // when not: an address is an address or nothing, so that no text
            // of the client's can be written back.
            ("destination", Some(value)) => offer.destination = unquoted(value).parse().ok(),
            ("source", Some(value)) => offer.source = unquoted(value).parse().ok(),
            ("ttl", Some(value)) => offer.ttl = value.trim().parse().ok(),
            ("ssrc", Some(value)) => {
                offer.ssrc = value.split('/').next().and_then(|first| u32::from_str_radix(first.trim(), 16).ok());
            }
            ("mode", Some(value)) => {
                let modes = split_outside_quotes(unquoted(value), b',').ok_or(Bad::NotWellFormed)?;
                for mode in modes {
                    match unquoted(mode).to_ascii_uppercase().as_str() {
                        "PLAY" => offer.mode_play = true,
                        "RECORD" => offer.mode_record = true,
                        _ => {}
                    }
                }
            }
            // `append`, `RTCP-mux`, `dest_addr`, `port` and what comes next.
            _ => {}
        }
    }
    offer.lower = match lower {
        Some("TCP") => Some(LowerTransport::Tcp),
        // RTP/AVP is RTP/AVP/UDP (RFC 2326); multicast unless the offer
        // also says unicast.
        Some("UDP") if multicast && !unicast => Some(LowerTransport::Multicast),
        Some("UDP") => Some(LowerTransport::Udp),
        _ => None,
    };
    Ok(offer)
}

/// The offers of a request's `Transport` header, in the client's order;
/// `None` when it has none.
pub(crate) fn offers(request: &Req) -> Result<Option<Vec<Offer>>, Bad> {
    let Some(value) = request.header(&rtsp_types::headers::TRANSPORT) else { return Ok(None) };
    parse(value.as_str()).map(Some)
}

/// The offers of one `Transport` header value.
pub(crate) fn parse(value: &str) -> Result<Vec<Offer>, Bad> {
    if value.len() > MAX_HEADER_BYTES {
        return Err(Bad::TooLong);
    }
    if !value.bytes().all(|b| b == b'\t' || (0x20..0x7f).contains(&b)) {
        return Err(Bad::NotWellFormed);
    }
    let entries = split_outside_quotes(value, b',').ok_or(Bad::NotWellFormed)?;
    if entries.len() > MAX_OFFERS {
        return Err(Bad::TooMany);
    }
    entries
        .into_iter()
        .map(|entry| if entry.trim().is_empty() { Err(Bad::NotWellFormed) } else { offer(entry) })
        .collect()
}

/// The first offer, in the client's order, that `allowed` (`rtsp.transports`)
/// lets in, this server can run, and `role` can use: plain RTP/AVP, and a
/// mode that is not the other end's (a reader does not `RECORD`). TCP is what
/// always runs; [`choose_among`] names the others that do.
pub(crate) fn choose<'a>(offers: &'a [Offer], allowed: &[LowerTransport], role: Role) -> Option<&'a Offer> {
    choose_among(offers, allowed, &RUNNING, role)
}

/// [`choose`] for a server that runs `running` (TCP, and UDP when its sockets
/// are bound and the client's address can be sent to).
pub(crate) fn choose_among<'a>(
    offers: &'a [Offer],
    allowed: &[LowerTransport],
    running: &[LowerTransport],
    role: Role,
) -> Option<&'a Offer> {
    offers.iter().find(|offer| {
        let mode_fits = match role {
            Role::Reader => offer.mode_play || !offer.mode_record,
            Role::Publisher => offer.mode_record || !offer.mode_play,
        };
        offer.profile == Profile::Avp
            && mode_fits
            && offer.lower.is_some_and(|lower| allowed.contains(&lower) && running.contains(&lower))
    })
}

/// What `rtsp.transports` offers a peer at `ip`: the list, and TCP for a
/// peer on this machine whatever the list says. The server's own FFmpeg
/// publishes its transcodes and reads its inputs over TCP on loopback, and a
/// list is about what travels over the network (F13S3 review).
pub(crate) fn listed_for(listed: &[LowerTransport], ip: IpAddr) -> Vec<LowerTransport> {
    let mut listed = listed.to_vec();
    if crate::conn::is_loopback(ip) && !listed.contains(&LowerTransport::Tcp) {
        listed.push(LowerTransport::Tcp);
    }
    listed
}

/// Where the channels of a track go: the ones the client named, or the lowest
/// free pair. `taken` are the pairs of the tracks already set up; none may
/// share a channel with the new one (a client could not tell them apart).
/// `None` is a `400`.
pub(crate) fn assign_channels(asked: Option<(u8, u8)>, taken: &[(u8, u8)]) -> Option<(u8, u8)> {
    let clash = |(first, second): (u8, u8)| taken.iter().any(|&(a, b)| first <= b && a <= second);
    match asked {
        Some(pair) => (!clash(pair)).then_some(pair),
        None => (0..=127u8).map(|n| (n * 2, n * 2 + 1)).find(|&pair| !clash(pair)),
    }
}

/// The `Transport` answer for RTP over TCP: the channels granted, the
/// server's SSRC for a reader, and the mode. Numbers only.
pub(crate) fn tcp_answer(channels: (u8, u8), ssrc: Option<u32>, role: Role) -> String {
    let mode = match role {
        Role::Reader => "play",
        Role::Publisher => "record",
    };
    match ssrc {
        Some(ssrc) => {
            format!("RTP/AVP/TCP;unicast;interleaved={}-{};ssrc={ssrc:08X};mode={mode}", channels.0, channels.1)
        }
        None => format!("RTP/AVP/TCP;unicast;interleaved={}-{};mode={mode}", channels.0, channels.1),
    }
}

/// The `Transport` answer for RTP over UDP to a reader: the client's own
/// ports, the server's pair, and the SSRC. The one place numbers a client
/// wrote are written back, and only a `u16` pair that passed as a real pair.
pub(crate) fn udp_answer(client: (u16, u16), server: (u16, u16), ssrc: u32) -> String {
    format!(
        "RTP/AVP;unicast;client_port={}-{};server_port={}-{};ssrc={ssrc:08X};mode=play",
        client.0, client.1, server.0, server.1
    )
}

/// The `Transport` answer for RTP over UDP to a publisher: the ports it
/// sends from, written back as a pair, and the server's.
pub(crate) fn udp_record_answer(client: (u16, u16), server: (u16, u16)) -> String {
    format!("RTP/AVP;unicast;client_port={}-{};server_port={}-{};mode=record", client.0, client.1, server.0, server.1)
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
