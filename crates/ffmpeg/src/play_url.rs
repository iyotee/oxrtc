//! The address part of a URL a request names as a sound to play
//! (`talk.allow_private_urls`, D65): which host it reaches, and whether that
//! host is one a server exposed to the internet may be made to read.
//!
//! FFmpeg resolves the host itself, so the names are judged by what they say
//! (an address written out, `localhost`, a name of the local network) and a
//! host that resolves to a private address through a public name is not seen
//! here: THREAT_MODEL.md says so. An address written the way `inet_aton`
//! reads it (`2130706433`, `0x7f.1`, `127.1`, octal parts) is read the same,
//! because the resolver FFmpeg calls reads it so.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The host of an authority (`user:pass@host:port`), and why the URL is not
/// one when it is not.
pub(crate) fn host_of(authority: &str) -> Result<&str, &'static str> {
    // User information ends at the last `@`.
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, rest)| rest);
    let host = if let Some(inner) = host_port.strip_prefix('[') {
        let (address, after) = inner.split_once(']').ok_or("an IPv6 address without its closing bracket")?;
        match after {
            "" => {}
            _ => port_of(after.strip_prefix(':').ok_or("text after an IPv6 address")?)?,
        }
        if address.parse::<Ipv6Addr>().is_err() {
            return Err("an IPv6 address that does not parse");
        }
        address
    } else {
        let (host, port) = match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        };
        if let Some(port) = port {
            port_of(port)?;
        }
        if host.is_empty() {
            return Err("no host");
        }
        if host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')) {
            return Err("a host name with characters a name does not have");
        }
        host
    };
    Ok(host)
}

fn port_of(port: &str) -> Result<(), &'static str> {
    match port.parse::<u16>() {
        Ok(p) if p != 0 && port.bytes().all(|b| b.is_ascii_digit()) => Ok(()),
        _ => Err("a port that is not 1 to 65535"),
    }
}

/// Whether `host` (as [`host_of`] gives it) is one the local network or this
/// machine answers: refused when the server may not read private addresses.
pub(crate) fn is_private_host(host: &str) -> bool {
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = name.parse::<Ipv6Addr>() {
        return !is_global(IpAddr::V6(ip));
    }
    if let Some(ip) = inet_aton(&name) {
        return !is_global(IpAddr::V4(ip));
    }
    // A name with one label (resolved through a search domain of the local
    // network), or one of the suffixes of local and cloud-internal names.
    !name.contains('.')
        || ["localhost", "local", "localdomain", "lan", "internal", "home.arpa", "intranet", "corp", "home"]
            .iter()
            .any(|suffix| name == *suffix || name.strip_suffix(suffix).is_some_and(|rest| rest.ends_with('.')))
}

/// An IPv4 address as the C library's `inet_aton` reads it: one to four
/// parts, each decimal, octal (leading 0) or hexadecimal (0x), the last
/// filling the bytes left.
fn inet_aton(text: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in &parts {
        let (digits, radix) = match part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            Some(hex) => (hex, 16),
            None if part.len() > 1 && part.starts_with('0') => (part.get(1..)?, 8),
            None => (*part, 10),
        };
        if digits.is_empty() && radix == 16 {
            return None;
        }
        numbers.push(u64::from_str_radix(digits, radix).ok()?);
    }
    let (last, leading) = numbers.split_last()?;
    let room = 8 * (5 - numbers.len() as u32);
    if leading.iter().any(|n| *n > 255) || *last >= 1u64 << room {
        return None;
    }
    let mut value = *last;
    for (i, n) in leading.iter().enumerate() {
        value |= n << (24 - 8 * i as u32);
    }
    u32::try_from(value).ok().map(Ipv4Addr::from)
}

/// Whether the address is an ordinary public one: not loopback, private,
/// link-local (the cloud metadata address is 169.254.169.254), shared
/// (100.64/10), unspecified, multicast, documentation or reserved.
fn is_global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_global(IpAddr::V4(v4));
            }
            let segments = v6.segments();
            let first = segments.first().copied().unwrap_or(0);
            // NAT64 (64:ff9b::/96) and the deprecated IPv4-compatible form
            // carry an IPv4 address in the last 32 bits.
            let embedded = || {
                let [.., hi, lo] = segments;
                let [a, b] = hi.to_be_bytes();
                let [c, d] = lo.to_be_bytes();
                IpAddr::V4(Ipv4Addr::new(a, b, c, d))
            };
            if (first == 0x64 && segments.get(1) == Some(&0xff9b)) || segments.iter().take(6).all(|s| *s == 0) {
                if v6.is_unspecified() || v6.is_loopback() {
                    return false;
                }
                return is_global(embedded());
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || (first & 0xffc0) == 0xfec0
                || (first == 0x2001 && segments.get(1) == Some(&0x0db8)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_is_what_follows_the_user_information() {
        assert_eq!(host_of("user:pa@ss@example.com:8080"), Ok("example.com"));
        assert_eq!(host_of("[::1]:80"), Ok("::1"));
        assert_eq!(host_of("example.com"), Ok("example.com"));
        for bad in [
            "",
            ":80",
            "a b",
            "ex ample.com",
            "[::1",
            "[::1]x",
            "[zz]",
            "host:0",
            "host:65536",
            "host:8x",
            "h\u{e9}.com",
        ] {
            assert!(host_of(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn private_hosts_are_known_by_every_spelling_the_resolver_reads() {
        for private in [
            "127.0.0.1",
            "127.1",
            "2130706433",
            "0x7f.1",
            "0177.0.0.1",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "64:ff9b::7f00:1",
            "::7f00:1",
            "localhost",
            "LOCALHOST.",
            "app.localhost",
            "printer.local",
            "metadata.google.internal",
            "nas",
            "router.lan",
            "x.home.arpa",
            "2001:db8::1",
            "198.18.0.1",
            "240.0.0.1",
        ] {
            assert!(is_private_host(private), "{private}");
        }
        for public in ["8.8.8.8", "93.184.216.34", "example.com", "a.b.example.org", "2606:4700::1111", "1.1.1.1"] {
            assert!(!is_private_host(public), "{public}");
        }
    }

    #[test]
    fn inet_aton_reads_what_the_c_library_reads() {
        assert_eq!(inet_aton("127.0.0.1"), Some(Ipv4Addr::LOCALHOST));
        assert_eq!(inet_aton("127.1"), Some(Ipv4Addr::LOCALHOST));
        assert_eq!(inet_aton("0x7f000001"), Some(Ipv4Addr::LOCALHOST));
        assert_eq!(inet_aton("017700000001"), Some(Ipv4Addr::LOCALHOST));
        assert_eq!(inet_aton("1.2.3.256"), None);
        assert_eq!(inet_aton("1.2.3.4.5"), None);
        assert_eq!(inet_aton("256.1"), None);
        assert_eq!(inet_aton("0x"), None);
        assert_eq!(inet_aton("example"), None);
        assert_eq!(inet_aton("08"), None);
    }
}
