//! Which of the peer's candidates a pulled session may dial (F29 WP3).
//!
//! ICE connectivity checks are packets this server sends to an address the
//! PEER chose. Left unchecked that is an SSRF and a port scan: a source whose
//! signalling is reached over the internet could list `127.0.0.1:6379`,
//! `192.168.1.1:80` or the cloud metadata address among its candidates, and
//! this server would send them datagrams (and, over ICE-TCP, connect to
//! them). Neither go2rtc nor MediaMTX checks this; oxrtc does.
//!
//! The rule: a candidate is dialled only when its address class is not more
//! internal than the class of the address the signalling went to (public,
//! then private, link-local, loopback), unless the operator wrote
//! `#candidates=any`. Always refused, whatever the option: port 0, an
//! unspecified, multicast or broadcast address, a name (mDNS `.local` names
//! included: str0m cannot resolve them), and the cloud metadata address
//! unless it is the signalling host itself. At most 64 candidates are taken
//! over a session's life, from the SDP and from trickle together.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use oxrtc_core::peer::MAX_CANDIDATES_PER_SESSION;

/// How internal an address is, least to most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Class {
    /// Anything routable.
    Public,
    /// RFC 1918, carrier-grade NAT (100.64/10), unique local (fc00::/7) and
    /// the deprecated site-local range.
    Private,
    /// 169.254.0.0/16 and fe80::/10.
    LinkLocal,
    /// 127.0.0.0/8 and ::1.
    Loopback,
}

impl Class {
    /// Its name in a log line.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::LinkLocal => "link-local",
            Self::Loopback => "loopback",
        }
    }
}

/// The class of an address; an IPv4 address written as IPv6 (`::ffff:a.b.c.d`)
/// is the IPv4 address.
pub(crate) fn class_of(ip: IpAddr) -> Class {
    match unmap(ip) {
        IpAddr::V4(v4) => class_v4(v4),
        IpAddr::V6(v6) => class_v6(v6),
    }
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

fn class_v4(ip: Ipv4Addr) -> Class {
    let [a, b, ..] = ip.octets();
    if ip.is_loopback() {
        Class::Loopback
    } else if ip.is_link_local() {
        Class::LinkLocal
    } else if ip.is_private() || (a == 100 && (64..128).contains(&b)) {
        Class::Private
    } else {
        Class::Public
    }
}

fn class_v6(ip: Ipv6Addr) -> Class {
    let first = ip.segments().first().copied().unwrap_or(0);
    if ip.is_loopback() {
        Class::Loopback
    } else if first & 0xffc0 == 0xfe80 {
        Class::LinkLocal
    } else if first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfec0 {
        Class::Private
    } else {
        Class::Public
    }
}

/// The cloud providers' instance metadata address (AWS, GCP, Azure, and
/// OpenStack at 169.254.169.254; AWS's IPv6 one).
fn is_metadata(ip: IpAddr) -> bool {
    match unmap(ip) {
        IpAddr::V4(v4) => v4 == Ipv4Addr::new(169, 254, 169, 254),
        IpAddr::V6(v6) => v6 == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254),
    }
}

/// Why a candidate was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Not a candidate line.
    Malformed,
    /// Port 0.
    Port,
    /// 0.0.0.0, ::, 0.0.0.0/8.
    Unspecified,
    /// A multicast or broadcast address.
    Multicast,
    /// A host name: mDNS (`.local`) or DNS, neither resolved by the session.
    Name,
    /// Its class is more internal than the signalling host's.
    MoreInternal(Class),
    /// The cloud metadata address, and the signalling host is not it.
    Metadata,
    /// The session already took its 64.
    TooMany,
}

impl Refusal {
    /// A short word for the log and the counters.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Port => "port 0",
            Self::Unspecified => "unspecified address",
            Self::Multicast => "multicast address",
            Self::Name => "a name, not an address",
            Self::MoreInternal(class) => class.as_str(),
            Self::Metadata => "cloud metadata address",
            Self::TooMany => "past the candidate bound",
        }
    }
}

/// The address and port of one candidate line, with no leading `a=`.
fn endpoint(line: &str) -> Result<(&str, u16), Refusal> {
    let line = line.trim();
    let line = line.strip_prefix("a=").unwrap_or(line);
    let line = line.strip_prefix("candidate:").ok_or(Refusal::Malformed)?;
    let mut fields = line.split_ascii_whitespace();
    // foundation, component, transport, priority, address, port, "typ", type
    let (address, port) = (fields.nth(4), fields.next());
    let (Some(address), Some(port)) = (address, port) else { return Err(Refusal::Malformed) };
    if fields.next() != Some("typ") || fields.next().is_none() {
        return Err(Refusal::Malformed);
    }
    Ok((address, port.parse().map_err(|_| Refusal::Malformed)?))
}

/// How long a signalling host's name may take to resolve before the peer
/// is treated as public, the strictest class.
const RESOLVE_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

/// The first address a signalling host's name resolves to. The signalling
/// itself resolved it a moment ago, so the system's cache usually answers.
pub(crate) async fn resolve(name: &str) -> Option<IpAddr> {
    let lookup = tokio::net::lookup_host((name, 0));
    let found = tokio::time::timeout(RESOLVE_BOUND, lookup).await.ok()?.ok()?;
    strictest(found.map(|a| a.ip()))
}

/// The least internal of the addresses a name resolved to. The signalling
/// went to one of them, which this session cannot tell: a name that lists a
/// public address and a loopback one must not raise the ceiling to loopback,
/// so the strictest class stands for the name.
fn strictest(addresses: impl IntoIterator<Item = IpAddr>) -> Option<IpAddr> {
    addresses.into_iter().min_by_key(|ip| class_of(*ip))
}

/// The lines of an SDP with their terminators, cut at `\r\n`, at `\n` and at
/// a lone `\r`. str0m 0.25 ends a line at the first two only and refuses an
/// SDP with a lone `\r` (measured, `tests/pull_admission.rs`), so a candidate
/// hidden behind one is not reachable today; the rule does not lean on that
/// and reads a lone `\r` as a line end too, so a parser that accepted it
/// would find the candidate checked.
fn lines_of(sdp: &str) -> impl Iterator<Item = &str> {
    let mut rest = sdp;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(['\r', '\n']).map_or(rest.len(), |at| {
            let after = at + 1;
            if rest.get(at..after) == Some("\r") && rest.get(after..after + 1) == Some("\n") {
                after + 1
            } else {
                after
            }
        });
        let (line, tail) = rest.split_at(end);
        rest = tail;
        Some(line)
    })
}

/// What the session admits from a peer: its signalling host's address, the
/// option and the running count.
#[derive(Debug, Clone)]
pub(crate) struct Admission {
    signalling: Option<IpAddr>,
    any: bool,
    taken: usize,
    refused: u64,
}

impl Admission {
    /// `signalling` is the address the signalling went to (`None`: unknown,
    /// treated as public, the strictest), `any` is `#candidates=any`.
    pub(crate) fn new(signalling: Option<IpAddr>, any: bool) -> Self {
        Self { signalling, any, taken: 0, refused: 0 }
    }

    /// Records the signalling host's address, resolved after the session was
    /// opened. Only a still-unknown address is set.
    pub(crate) fn set_signalling(&mut self, ip: IpAddr) {
        self.signalling.get_or_insert(ip);
    }

    /// Whether the signalling host's class is still unknown.
    pub(crate) fn signalling_unknown(&self) -> bool {
        self.signalling.is_none()
    }

    /// Candidates refused so far, for any reason.
    pub(crate) fn refused(&self) -> u64 {
        self.refused
    }

    /// Candidates taken so far.
    #[cfg(test)]
    pub(crate) fn taken(&self) -> usize {
        self.taken
    }

    /// The rule alone, with no count.
    pub(crate) fn check(&self, line: &str) -> Result<(), Refusal> {
        let (address, port) = endpoint(line)?;
        if port == 0 {
            return Err(Refusal::Port);
        }
        let Ok(ip) = address.parse::<IpAddr>() else { return Err(Refusal::Name) };
        let ip = unmap(ip);
        if ip.is_unspecified() || matches!(ip, IpAddr::V4(v4) if v4.octets().first() == Some(&0)) {
            return Err(Refusal::Unspecified);
        }
        if ip.is_multicast() || matches!(ip, IpAddr::V4(v4) if v4.is_broadcast()) {
            return Err(Refusal::Multicast);
        }
        if is_metadata(ip) && self.signalling.map(unmap) != Some(ip) {
            return Err(Refusal::Metadata);
        }
        let class = class_of(ip);
        let ceiling = self.signalling.map_or(Class::Public, class_of);
        if class > ceiling && !self.any {
            return Err(Refusal::MoreInternal(class));
        }
        Ok(())
    }

    /// Takes one candidate: the rule, then the session's bound.
    pub(crate) fn admit(&mut self, line: &str) -> Result<(), Refusal> {
        let verdict = match self.check(line) {
            Ok(()) if self.taken >= MAX_CANDIDATES_PER_SESSION => Err(Refusal::TooMany),
            other => other,
        };
        match verdict {
            Ok(()) => self.taken += 1,
            Err(_) => self.refused += 1,
        }
        verdict
    }

    /// The SDP with each `a=candidate:` line the peer may not have removed,
    /// as str0m reads candidates only from what it is given. Other lines,
    /// their order and their line ends are untouched.
    pub(crate) fn filter_sdp(&mut self, sdp: &str) -> String {
        let mut out = String::with_capacity(sdp.len());
        for line in lines_of(sdp) {
            if line.starts_with("a=candidate:")
                && let Err(why) = self.admit(line)
            {
                tracing::debug!(why = why.as_str(), "a candidate of the peer's SDP was not taken");
                continue;
            }
            out.push_str(line);
        }
        out
    }
}

#[cfg(test)]
#[path = "admit_tests.rs"]
mod tests;
