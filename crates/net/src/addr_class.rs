//! How far inside a network an address is: the scale of the HLS source's
//! SSRF rule (D238). A playlist is chosen by whoever runs its origin, and it
//! names every later address; a target may not be in a more private class
//! than the playlist that named it.
//!
//! The order is the order of trust a request leaves behind it: the public
//! internet, a private network (RFC 1918, unique-local, shared 100.64/10,
//! every reserved range no route reaches), the link-local range with the
//! cloud metadata services, and this machine.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A class of addresses, least private first: `Public < Private < LinkLocal <
/// Loopback`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// An address anyone on the internet can have.
    Public,
    /// A private network: RFC 1918, unique-local `fc00::/7`, shared
    /// 100.64.0.0/10, and every other range no public route reaches
    /// (multicast, documentation, benchmarking, reserved).
    Private,
    /// 169.254.0.0/16 and `fe80::/10`, where cloud metadata services live
    /// (169.254.169.254, `fd00:ec2::254`, Azure's 168.63.129.16, Alibaba's
    /// 100.100.100.200).
    LinkLocal,
    /// This machine: 127.0.0.0/8, `::1`, and the unspecified address, which
    /// connects to it.
    Loopback,
}

impl Class {
    /// The word an error and a counter use.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::LinkLocal => "link-local",
            Self::Loopback => "loopback",
        }
    }
}

/// The class of `ip`. An IPv4 address carried by an IPv6 one (`::ffff:a.b.c.d`,
/// NAT64 `64:ff9b::/96`, the deprecated `::a.b.c.d`, 6to4 `2002::/16`,
/// Teredo `2001::/32`) takes the class of the IPv4 address inside, the most
/// private of the two Teredo carries.
#[must_use]
pub fn classify(ip: IpAddr) -> Class {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(ip: Ipv4Addr) -> Class {
    let [a, b, c, d] = ip.octets();
    match (a, b, c, d) {
        (127 | 0, ..) => Class::Loopback,
        (169, 254, ..) | (168, 63, 129, 16) | (100, 100, 100, 200) => Class::LinkLocal,
        (10, ..) | (192, 168, ..) | (255, ..) => Class::Private,
        (172, 16..=31, ..) | (100, 64..=127, ..) | (198, 18..=19, ..) | (192, 0, 0, _) => Class::Private,
        _ if ip.is_multicast() || ip.is_documentation() || a >= 240 => Class::Private,
        _ => Class::Public,
    }
}

fn classify_v6(ip: Ipv6Addr) -> Class {
    if ip.is_loopback() || ip.is_unspecified() {
        return Class::Loopback;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return classify_v4(v4);
    }
    let [s0, s1, s2, s3, s4, s5, s6, s7] = ip.segments();
    let v4_of = |hi: u16, lo: u16| {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        Ipv4Addr::new(a, b, c, d)
    };
    // NAT64 and the deprecated IPv4-compatible form: the IPv4 address is the
    // last 32 bits.
    let nat64 = s0 == 0x64 && s1 == 0xff9b;
    if (nat64 && [s2, s3, s4, s5].iter().all(|s| *s == 0)) || [s0, s1, s2, s3, s4, s5].iter().all(|s| *s == 0) {
        return classify_v4(v4_of(s6, s7));
    }
    // Local-use NAT64 (RFC 8215): a private translation prefix.
    if nat64 && s2 == 1 {
        return Class::Private;
    }
    // 6to4: the IPv4 address is bits 16 to 48.
    if s0 == 0x2002 {
        return classify_v4(v4_of(s1, s2));
    }
    // Teredo: the server's IPv4 address in bits 32 to 64, the client's, with
    // every bit flipped, in the last 32.
    if s0 == 0x2001 && s1 == 0 {
        return classify_v4(v4_of(s2, s3)).max(classify_v4(v4_of(!s6, !s7)));
    }
    if (s0 & 0xffc0) == 0xfe80 {
        return Class::LinkLocal;
    }
    // AWS's IPv6 metadata endpoint fd00:ec2::254 is unique-local on paper.
    if s0 == 0xfd00 && s1 == 0x0ec2 {
        return Class::LinkLocal;
    }
    let documentation = s0 == 0x2001 && s1 == 0x0db8;
    if (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfec0 || ip.is_multicast() || documentation {
        return Class::Private;
    }
    Class::Public
}

/// Whether `ip` is an address of this machine: a socket can be bound to it
/// (the loopback and unspecified addresses included). A listener on `0.0.0.0`
/// or `[::]` answers on every one of them, and they are asked of the system
/// here rather than listed once, so an address the machine gained since it
/// started is counted.
#[must_use]
pub fn is_this_host(ip: IpAddr) -> bool {
    std::net::UdpSocket::bind((ip.to_canonical(), 0)).is_ok()
}

/// The class a host *name* has before it is resolved: `localhost` and every
/// name under it (RFC 6761), with or without the trailing dot. `None` for a
/// name only a resolution can place.
#[must_use]
pub fn classify_name(name: &str) -> Option<Class> {
    let name = name.trim_end_matches('.');
    let lower = name.to_ascii_lowercase();
    (lower == "localhost" || lower.ends_with(".localhost")).then_some(Class::Loopback)
}

#[cfg(test)]
#[path = "addr_class_tests.rs"]
mod tests;
