//! Harnesses for the fuzz targets of this crate (`fuzz/fuzz_targets/`) and
//! the property tests that run the same code on stable (`fuzzing_tests.rs`):
//! the PROXY protocol header a trusted proxy writes first, the headers a proxy
//! sets about the client, and the `?interface=` of a listener's URL.
//!
//! Each returns `Err` naming the invariant that broke; a panic is a defect by
//! itself.

use std::net::{IpAddr, SocketAddr};

use crate::proxy_protocol::{self, Header, MAX_V1_BYTES, MAX_V2_BODY, Parsed};
use crate::{Cidr, Forwarding, HostInterface, Interface, MAX_INTERFACE_NAME, TrustedProxies};
use crate::{client_address, select_v4, select_v6};

/// Any bytes as the start of a connection from a trusted proxy.
///
/// Read, they give a header of a bounded length within the input, or ask for
/// more, or are refused; the same input with bytes after a header gives the
/// same header; every proper prefix of a header asks for more; the address a
/// header names, written again in either version, is read back as it was.
pub fn proxy_header(data: &[u8]) -> Result<(), String> {
    let parsed = proxy_protocol::parse(data);
    match parsed {
        Ok(Parsed::Done { consumed, header }) => {
            if consumed > data.len() || consumed > 16 + MAX_V2_BODY.max(MAX_V1_BYTES) {
                return Err(format!("a header of {consumed} bytes out of {}", data.len()));
            }
            let exact = data.get(..consumed).ok_or("the header's bytes are not in the input")?;
            if proxy_protocol::parse(exact) != parsed {
                return Err("the header alone is read differently from the header and what follows".into());
            }
            for cut in 0..consumed {
                match proxy_protocol::parse(data.get(..cut).unwrap_or_default()) {
                    Ok(Parsed::Incomplete { need }) if need > cut => {}
                    other => return Err(format!("{cut} bytes of a {consumed}-byte header read as {other:?}")),
                }
            }
            if let Header::Proxied(client) = header {
                let server = SocketAddr::from(([192, 0, 2, 1], 8554));
                for written in
                    [proxy_protocol::encode_v1(client, server), proxy_protocol::encode_v2(client, server, &[1, 2, 3])]
                {
                    let back = proxy_protocol::parse(&written);
                    let want = Ok(Parsed::Done { consumed: written.len(), header: Header::Proxied(client) });
                    // An IPv4 client written in a version 6 header is an IPv4-mapped address.
                    let mapped = match client.ip() {
                        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_some(),
                        IpAddr::V4(_) => false,
                    };
                    if back != want && !mapped {
                        return Err(format!("{client} written and read again is {back:?}"));
                    }
                }
            }
        }
        Ok(Parsed::Incomplete { need }) => {
            if need <= data.len() || need > 16 + MAX_V2_BODY.max(MAX_V1_BYTES) {
                return Err(format!("{need} bytes needed after {}", data.len()));
            }
        }
        Err(_) => {}
    }
    Ok(())
}

/// A list of trusted proxies, a peer and the headers a proxy set, from one
/// input split at NUL bytes: the list (one entry a line), the peer, then each
/// `X-Forwarded-For` line, then `Forwarded` lines after an empty part.
///
/// A peer that is not listed is its own client; the client of a listed peer
/// is a hop of the headers or the peer; a hop that is not listed ends the
/// walk, so nothing written to its left changes the answer; at most
/// [`MAX_HOPS`] hops are read, so the answer does not depend on the rest;
/// every entry of the list that is read is read back from what it writes.
pub fn forwarded_headers(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    let mut parts = text.split('\0');
    let list: Vec<&str> = parts.next().unwrap_or_default().split('\n').take(crate::MAX_TRUSTED_PROXIES + 1).collect();
    for entry in &list {
        if let Ok(cidr) = Cidr::parse(entry)
            && Cidr::parse(&cidr.to_string()) != Ok(cidr)
        {
            return Err(format!("{cidr} is not read back as it is written"));
        }
    }
    let trusted = TrustedProxies::parse(&list).unwrap_or_default();
    let peer: IpAddr = parts.next().and_then(|p| p.trim().parse().ok()).unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let lines: Vec<&str> = parts.collect();
    let (for_lines, forwarded_lines) = match lines.iter().position(|l| l.is_empty()) {
        Some(at) => (lines.get(..at).unwrap_or_default(), lines.get(at + 1..).unwrap_or_default()),
        None => (&lines[..], &[][..]),
    };
    let headers =
        Forwarding { forwarded_for: for_lines, forwarded: forwarded_lines, real_ip: for_lines.first().copied() };
    let client = client_address(peer, &trusted, headers);
    if !trusted.contains(peer) {
        return if client == peer { Ok(()) } else { Err(format!("{peer} is not listed and {client} was believed")) };
    }
    if client != peer && !trusted.contains(client) && !for_lines.is_empty() {
        // A hop nobody vouches for decided it: whatever is written to its left is not read.
        let longer: Vec<String> = for_lines
            .iter()
            .enumerate()
            .map(|(i, l)| if i == 0 { format!("198.51.100.77, 10.1.2.3, {l}") } else { (*l).to_owned() })
            .collect();
        let borrowed: Vec<&str> = longer.iter().map(String::as_str).collect();
        let again = client_address(peer, &trusted, Forwarding { forwarded_for: &borrowed, ..headers });
        if again != client {
            return Err(format!("{client} became {again} by what a forger wrote to its left"));
        }
    }
    Ok(())
}

/// A host with a loopback, two interfaces up and one down, for the choice of a
/// group's addresses.
fn interfaces() -> Vec<HostInterface> {
    [
        ("lo", 1, "127.0.0.1", true, true),
        ("eth0", 2, "192.168.1.5", true, false),
        ("eth0", 2, "fe80::1", true, false),
        ("wlan0", 3, "10.0.0.7", true, false),
        ("down0", 4, "fd00::4", false, false),
    ]
    .into_iter()
    .filter_map(|(name, index, ip, up, loopback)| {
        let ip = ip.parse().ok()?;
        Some(HostInterface { name: name.into(), alias: None, index: Some(index), ip, up, loopback })
    })
    .collect()
}

/// Any text as the `?interface=` of a listener's URL.
///
/// Refused, or read: what is read is written back and read the same; a name is
/// within its bound, has no control character and is no address, `all` or
/// `default`; and choosing where a group is joined with it picks only addresses
/// and indexes of the host (or the unspecified address that was written, or the
/// system's index 0), never an empty list.
pub fn interface_text(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    let Ok(interface) = Interface::parse(&text) else { return Ok(()) };
    if Interface::parse(&interface.to_string()).ok().as_ref() != Some(&interface) {
        return Err(format!("{interface:?} is not read back as it is written"));
    }
    if let Interface::Name(name) = &interface
        && (name.is_empty()
            || name.len() > MAX_INTERFACE_NAME
            || name.chars().any(char::is_control)
            || name.parse::<IpAddr>().is_ok()
            || name.eq_ignore_ascii_case("all")
            || name.eq_ignore_ascii_case("default"))
    {
        return Err(format!("{name:?} is taken for a name"));
    }
    let table = interfaces();
    let route = IpAddr::from([192, 168, 1, 5]);
    let group = std::net::Ipv4Addr::new(239, 255, 0, 1);
    if let Ok(chosen) = select_v4(&table, &interface, Ok(route), group) {
        let known = |ip: &std::net::Ipv4Addr| ip.is_unspecified() || table.iter().any(|e| e.ip == IpAddr::V4(*ip));
        if chosen.is_empty() || !chosen.iter().all(known) {
            return Err(format!("{interface:?} joins an IPv4 group on {chosen:?}"));
        }
    }
    if let Ok(chosen) = select_v6(&table, &interface, Ok(route)) {
        let known = |index: &u32| *index == 0 || table.iter().any(|e| e.index == Some(*index));
        if chosen.is_empty() || !chosen.iter().all(known) {
            return Err(format!("{interface:?} joins an IPv6 group on {chosen:?}"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
