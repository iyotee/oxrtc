//! The host's interfaces and the membership of a multicast group on them.
//!
//! MediaMTX 1.21.3 (`internal/protocols/udp`) joins an IPv4 group on the
//! interface a UDP dial to the group would use, on the one `?interface=`
//! names, or on every interface for `?interface=all`. oxrtc does the same and
//! adds IPv6 groups, an interface named by one of its addresses, and the
//! source-specific membership (`IP_ADD_SOURCE_MEMBERSHIP`) of IPv4 for a
//! listener given a `source`.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::str::FromStr;

use socket2::Socket;

use crate::udp::UdpError;

/// The longest interface name taken (Windows' friendly names reach 256).
pub const MAX_INTERFACE_NAME: usize = 256;

/// Which interface a multicast group is joined on, or an unspecified unicast
/// address is narrowed to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Interface {
    /// The one the system would send to the group from (the route's source
    /// address), as MediaMTX does when `?interface=` is absent.
    #[default]
    Default,
    /// An interface by its name (on Windows its friendly name or adapter id).
    Name(String),
    /// An interface by one of its addresses: works on every system.
    Addr(IpAddr),
    /// Every interface that is up and not a loopback (`?interface=all`).
    All,
}

impl Interface {
    /// Reads the value of `?interface=`: empty or `default` is [`Interface::Default`],
    /// `all` is [`Interface::All`], an address is [`Interface::Addr`], any
    /// other text a name.
    pub fn parse(text: &str) -> Result<Self, UdpError> {
        if text.is_empty() {
            return Ok(Self::Default);
        }
        if text.eq_ignore_ascii_case("all") {
            return Ok(Self::All);
        }
        if text.eq_ignore_ascii_case("default") {
            return Ok(Self::Default);
        }
        if let Ok(ip) = IpAddr::from_str(text) {
            return Ok(Self::Addr(ip));
        }
        if text.len() > MAX_INTERFACE_NAME || text.chars().any(char::is_control) {
            return Err(UdpError::Invalid(format!(
                "interface: a name of at most {MAX_INTERFACE_NAME} characters, no control character"
            )));
        }
        Ok(Self::Name(text.to_owned()))
    }
}

impl fmt::Display for Interface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("default"),
            Self::Name(name) => f.write_str(name),
            Self::Addr(ip) => ip.fmt(f),
            Self::All => f.write_str("all"),
        }
    }
}

/// One address of one interface of the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInterface {
    /// The interface's name.
    pub name: String,
    /// Windows' adapter id, the other name of the interface there.
    pub alias: Option<String>,
    /// Its index, where the system gives one.
    pub index: Option<u32>,
    /// This address.
    pub ip: IpAddr,
    /// Whether the interface is operationally up.
    pub up: bool,
    /// Whether it is a loopback.
    pub loopback: bool,
}

/// The host's interfaces, one entry per address.
pub fn host_interfaces() -> io::Result<Vec<HostInterface>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .map(|i| HostInterface {
            ip: i.addr.ip(),
            up: i.is_oper_up(),
            loopback: i.is_loopback(),
            index: i.index,
            #[cfg(windows)]
            alias: Some(i.adapter_name.clone()),
            #[cfg(not(windows))]
            alias: None,
            name: i.name,
        })
        .collect())
}

pub(crate) fn named(entry: &HostInterface, name: &str) -> bool {
    entry.name.eq_ignore_ascii_case(name) || entry.alias.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(name))
}

/// The address a datagram to `group:port` would leave from: a UDP socket
/// connected to it sends nothing, and says which address the route picked.
pub fn route_source(group: IpAddr, port: u16) -> io::Result<IpAddr> {
    let any = if group.is_ipv4() { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V6(Ipv6Addr::UNSPECIFIED) };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0))?;
    socket.connect(SocketAddr::new(group, port.max(1)))?;
    Ok(socket.local_addr()?.ip())
}

fn push_unique<T: PartialEq>(out: &mut Vec<T>, item: T) {
    if !out.contains(&item) {
        out.push(item);
    }
}

/// The IPv4 addresses a group is joined on for `interface`, from the host's
/// `table` and `route` (the address the route to the group leaves from).
pub fn select_v4(
    table: &[HostInterface],
    interface: &Interface,
    route: io::Result<IpAddr>,
    group: Ipv4Addr,
) -> Result<Vec<Ipv4Addr>, UdpError> {
    let v4 = |e: &HostInterface| match e.ip {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    };
    match interface {
        Interface::Default => match route {
            Ok(IpAddr::V4(ip)) => Ok(vec![ip]),
            _ => Err(UdpError::NoRoute { group: IpAddr::V4(group) }),
        },
        Interface::Addr(IpAddr::V4(ip)) => {
            if table.iter().any(|e| e.ip == IpAddr::V4(*ip)) || ip.is_unspecified() {
                Ok(vec![*ip])
            } else {
                Err(UdpError::NotLocal { addr: IpAddr::V4(*ip) })
            }
        }
        Interface::Addr(ip) => Err(UdpError::Invalid(format!("interface {ip} is not an IPv4 address, the group is"))),
        Interface::Name(name) => {
            let entries: Vec<&HostInterface> = table.iter().filter(|e| named(e, name)).collect();
            if entries.is_empty() {
                return Err(UdpError::NoSuchInterface(name.clone()));
            }
            let mut out = Vec::new();
            entries.iter().filter_map(|e| v4(e)).for_each(|ip| push_unique(&mut out, ip));
            if out.is_empty() { Err(UdpError::NoAddress { interface: name.clone(), family: "IPv4" }) } else { Ok(out) }
        }
        Interface::All => {
            let mut out = Vec::new();
            table.iter().filter(|e| e.up && !e.loopback).filter_map(v4).for_each(|ip| push_unique(&mut out, ip));
            if out.is_empty() { Err(UdpError::NoAddress { interface: "all".into(), family: "IPv4" }) } else { Ok(out) }
        }
    }
}

/// The interface indexes an IPv6 group is joined on; 0 lets the system choose.
pub fn select_v6(
    table: &[HostInterface],
    interface: &Interface,
    route: io::Result<IpAddr>,
) -> Result<Vec<u32>, UdpError> {
    let index = |e: &HostInterface| e.index;
    match interface {
        Interface::Default => {
            let by_route = route.ok().and_then(|ip| table.iter().find(|e| e.ip == ip).and_then(index));
            Ok(vec![by_route.unwrap_or(0)])
        }
        Interface::Addr(ip @ IpAddr::V6(_)) => match table.iter().find(|e| e.ip == *ip) {
            Some(e) => e.index.map(|i| vec![i]).ok_or_else(|| UdpError::NoAddress {
                interface: ip.to_string(),
                family: "an interface index (IPv6 needs one)",
            }),
            None => Err(UdpError::NotLocal { addr: *ip }),
        },
        Interface::Addr(ip) => Err(UdpError::Invalid(format!("interface {ip} is not an IPv6 address, the group is"))),
        Interface::Name(name) => {
            let mut out = Vec::new();
            let mut found = false;
            for e in table.iter().filter(|e| named(e, name)) {
                found = true;
                if let Some(i) = index(e) {
                    push_unique(&mut out, i);
                }
            }
            match (found, out.is_empty()) {
                (false, _) => Err(UdpError::NoSuchInterface(name.clone())),
                (true, true) => Err(UdpError::NoAddress { interface: name.clone(), family: "an interface index" }),
                (true, false) => Ok(out),
            }
        }
        Interface::All => {
            let mut out = Vec::new();
            table
                .iter()
                .filter(|e| e.up && !e.loopback && e.ip.is_ipv6())
                .filter_map(index)
                .for_each(|i| push_unique(&mut out, i));
            if out.is_empty() { Err(UdpError::NoAddress { interface: "all".into(), family: "IPv6" }) } else { Ok(out) }
        }
    }
}

/// Joins `group` on `socket` for `interface`, in the source-specific form
/// where `source` is an IPv4 address; the interfaces joined, for the log.
/// An interface that refuses is skipped and said at debug level: only none
/// joined at all is an error, with the first refusal as its cause.
pub(crate) fn join(
    socket: &Socket,
    group: IpAddr,
    port: u16,
    source: Option<IpAddr>,
    interface: &Interface,
) -> Result<Vec<String>, UdpError> {
    let table = host_interfaces().unwrap_or_default();
    let mut joined = Vec::new();
    let mut first_error = None;
    let mut note = |label: String, result: io::Result<()>| match result {
        Ok(()) => joined.push(label),
        Err(error) => {
            tracing::debug!(%group, interface = %label, %error, "udp: a multicast join was refused");
            first_error.get_or_insert((label, error));
        }
    };
    match group {
        IpAddr::V4(g) => {
            let route = if matches!(interface, Interface::Default) { route_source(group, port) } else { Ok(group) };
            for ip in select_v4(&table, interface, route, g)? {
                let result = match source {
                    Some(IpAddr::V4(s)) => socket.join_ssm_v4(&s, &g, &ip),
                    _ => socket.join_multicast_v4(&g, &ip),
                };
                note(ip.to_string(), result);
            }
        }
        IpAddr::V6(g) => {
            let route = if matches!(interface, Interface::Default) { route_source(group, port) } else { Ok(group) };
            for index in select_v6(&table, interface, route)? {
                note(format!("index {index}"), socket.join_multicast_v6(&g, index));
            }
        }
    }
    match (joined.is_empty(), first_error) {
        (true, Some((interface, error))) => Err(UdpError::Join { group, interface, source: error }),
        (true, None) => {
            Err(UdpError::NoAddress { interface: interface.to_string(), family: "a multicast-capable address" })
        }
        (false, _) => Ok(joined),
    }
}
