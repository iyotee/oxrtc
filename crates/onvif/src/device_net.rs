//! Device service messages (F18 OVA3), part two: the network. `GetHostname`,
//! `GetDNS`, `GetNTP`, `GetNetworkInterfaces` (with the hardware address
//! Home Assistant reads to name a camera), `GetNetworkProtocols` and
//! `GetNetworkDefaultGateway`.

use crate::op::{Operation, body, expect_response, unit_request};
use crate::tree::Node;
use crate::value::{Error, MAX_ENTRIES, NodeExt, bool_text, is_name, limited, parse_bool, parse_u32};
use crate::writer::{Writer, ns};

/// What `GetHostname` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hostname {
    /// Whether DHCP gave it.
    pub from_dhcp: bool,
    /// The name, when set.
    pub name: Option<String>,
}

/// What `GetDNS` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dns {
    /// Whether DHCP gave the servers.
    pub from_dhcp: bool,
    /// The search domains.
    pub search_domain: Vec<String>,
    /// The servers, manual ones first, as addresses.
    pub servers: Vec<String>,
}

/// What `GetNTP` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ntp {
    /// Whether DHCP gave the servers.
    pub from_dhcp: bool,
    /// The servers (an address or a DNS name each), manual ones first.
    pub servers: Vec<String>,
}

/// One network interface.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetworkInterface {
    /// Its token.
    pub token: String,
    /// Whether it is enabled.
    pub enabled: bool,
    /// Its name (`eth0`).
    pub name: String,
    /// Its hardware (MAC) address, as written.
    pub hw_address: String,
    /// Its MTU.
    pub mtu: Option<u32>,
    /// Its IPv4 addresses with their prefix length.
    pub ipv4: Vec<(String, u32)>,
    /// Whether IPv4 comes from DHCP.
    pub dhcp: bool,
}

/// One entry of `GetNetworkProtocols`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetworkProtocol {
    /// `HTTP`, `HTTPS` or `RTSP`.
    pub name: String,
    /// Whether it is on.
    pub enabled: bool,
    /// Its ports.
    pub ports: Vec<u32>,
}

fn each<'a, T>(body: &'a Node, local: &'a str, f: impl FnMut(&'a Node) -> T) -> Vec<T> {
    limited(body.kids(local).map(f), MAX_ENTRIES).0
}

/// The address of a `tt:IPAddress` (`IPv4Address`, `IPv6Address`) or of a
/// `tt:NetworkHost` (`DNSname` too).
fn address_of(node: &Node) -> Option<String> {
    ["IPv4Address", "IPv6Address", "DNSname"].iter().find_map(|k| node.kid_text(k)).map(str::to_string)
}

fn write_address(w: &mut Writer, wrapper: &str, addr: &str, allow_name: bool) {
    w.open("tt", wrapper, &[]);
    let (kind, tag) = if addr.parse::<std::net::Ipv4Addr>().is_ok() {
        ("IPv4", "IPv4Address")
    } else if addr.parse::<std::net::Ipv6Addr>().is_ok() {
        ("IPv6", "IPv6Address")
    } else if allow_name {
        ("DNS", "DNSname")
    } else {
        ("IPv4", "IPv4Address")
    };
    w.element("tt", "Type", &[], kind);
    w.element("tt", tag, &[], addr);
    w.close("tt", wrapper);
}

/// `GetHostname`.
pub struct GetHostname;

impl Operation for GetHostname {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetHostname";
    type Request = ();
    type Response = Hostname;
    unit_request!();

    fn build_response(r: &Hostname) -> String {
        body(Self::NS, "GetHostnameResponse", |w, _| {
            w.open("tds", "HostnameInformation", &[]);
            w.element("tt", "FromDHCP", &[], bool_text(r.from_dhcp));
            if let Some(n) = &r.name {
                w.element("tt", "Name", &[], n);
            }
            w.close("tds", "HostnameInformation");
        })
    }

    fn parse_response(b: &Node) -> Result<Hostname, Error> {
        expect_response::<Self>(b)?;
        let info = b.kid("HostnameInformation").unwrap_or(b);
        Ok(Hostname {
            from_dhcp: info.kid_bool("FromDHCP").unwrap_or(false),
            name: info.kid_text("Name").map(str::to_string),
        })
    }
}

/// `GetDNS`.
pub struct GetDns;

impl Operation for GetDns {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetDNS";
    type Request = ();
    type Response = Dns;
    unit_request!();

    fn build_response(r: &Dns) -> String {
        body(Self::NS, "GetDNSResponse", |w, _| {
            w.open("tds", "DNSInformation", &[]);
            w.element("tt", "FromDHCP", &[], bool_text(r.from_dhcp));
            for d in &r.search_domain {
                w.element("tt", "SearchDomain", &[], d);
            }
            let wrapper = if r.from_dhcp { "DNSFromDHCP" } else { "DNSManual" };
            for s in &r.servers {
                write_address(w, wrapper, s, false);
            }
            w.close("tds", "DNSInformation");
        })
    }

    fn parse_response(b: &Node) -> Result<Dns, Error> {
        expect_response::<Self>(b)?;
        let info = b.kid("DNSInformation").unwrap_or(b);
        let mut servers = each(info, "DNSManual", address_of);
        servers.extend(each(info, "DNSFromDHCP", address_of));
        Ok(Dns {
            from_dhcp: info.kid_bool("FromDHCP").unwrap_or(false),
            search_domain: each(info, "SearchDomain", |n| n.text_of().to_string())
                .into_iter()
                .filter(|d| !d.is_empty())
                .collect(),
            servers: servers.into_iter().flatten().collect(),
        })
    }
}

/// `GetNTP`.
pub struct GetNtp;

impl Operation for GetNtp {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetNTP";
    type Request = ();
    type Response = Ntp;
    unit_request!();

    fn build_response(r: &Ntp) -> String {
        body(Self::NS, "GetNTPResponse", |w, _| {
            w.open("tds", "NTPInformation", &[]);
            w.element("tt", "FromDHCP", &[], bool_text(r.from_dhcp));
            let wrapper = if r.from_dhcp { "NTPFromDHCP" } else { "NTPManual" };
            for s in &r.servers {
                write_address(w, wrapper, s, true);
            }
            w.close("tds", "NTPInformation");
        })
    }

    fn parse_response(b: &Node) -> Result<Ntp, Error> {
        expect_response::<Self>(b)?;
        let info = b.kid("NTPInformation").unwrap_or(b);
        let mut servers = each(info, "NTPManual", address_of);
        servers.extend(each(info, "NTPFromDHCP", address_of));
        Ok(Ntp {
            from_dhcp: info.kid_bool("FromDHCP").unwrap_or(false),
            servers: servers.into_iter().flatten().collect(),
        })
    }
}

fn parse_interface(n: &Node) -> NetworkInterface {
    let info = n.kid("Info");
    let config = n.path(&["IPv4", "Config"]);
    let mut ipv4: Vec<(String, u32)> = Vec::new();
    for key in ["Manual", "FromDHCP", "LinkLocal"] {
        for a in config.into_iter().flat_map(|c| c.kids(key)) {
            if let Some(addr) = a.kid_text("Address") {
                ipv4.push((addr.to_string(), a.kid_u32("PrefixLength").unwrap_or(0)));
            }
        }
    }
    ipv4.truncate(MAX_ENTRIES);
    NetworkInterface {
        token: n.attr_any("token").unwrap_or_default().to_string(),
        enabled: n.kid_bool("Enabled").unwrap_or(false),
        name: info.and_then(|i| i.kid_text("Name")).unwrap_or_default().to_string(),
        hw_address: info.and_then(|i| i.kid_text("HwAddress")).unwrap_or_default().to_string(),
        mtu: info.and_then(|i| i.kid_u32("MTU")),
        ipv4,
        dhcp: config.and_then(|c| c.kid_bool("DHCP")).unwrap_or(false),
    }
}

fn write_interface(w: &mut Writer, i: &NetworkInterface) {
    w.open("tds", "NetworkInterfaces", &[("token", &i.token)]);
    w.element("tt", "Enabled", &[], bool_text(i.enabled));
    w.open("tt", "Info", &[]);
    w.element("tt", "Name", &[], &i.name);
    w.element("tt", "HwAddress", &[], &i.hw_address);
    if let Some(m) = i.mtu {
        w.element("tt", "MTU", &[], &m.to_string());
    }
    w.close("tt", "Info");
    w.open("tt", "IPv4", &[]);
    w.element("tt", "Enabled", &[], "true");
    w.open("tt", "Config", &[]);
    for (addr, prefix) in &i.ipv4 {
        w.open("tt", "Manual", &[]);
        w.element("tt", "Address", &[], addr);
        w.element("tt", "PrefixLength", &[], &prefix.to_string());
        w.close("tt", "Manual");
    }
    w.element("tt", "DHCP", &[], bool_text(i.dhcp));
    w.close("tt", "Config");
    w.close("tt", "IPv4");
    w.close("tds", "NetworkInterfaces");
}

/// `GetNetworkInterfaces`.
pub struct GetNetworkInterfaces;

impl Operation for GetNetworkInterfaces {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetNetworkInterfaces";
    type Request = ();
    type Response = Vec<NetworkInterface>;
    unit_request!();

    fn build_response(r: &Vec<NetworkInterface>) -> String {
        body(Self::NS, "GetNetworkInterfacesResponse", |w, _| r.iter().for_each(|i| write_interface(w, i)))
    }

    fn parse_response(b: &Node) -> Result<Vec<NetworkInterface>, Error> {
        expect_response::<Self>(b)?;
        Ok(each(b, "NetworkInterfaces", parse_interface))
    }
}

/// `GetNetworkProtocols`.
pub struct GetNetworkProtocols;

impl Operation for GetNetworkProtocols {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetNetworkProtocols";
    type Request = ();
    type Response = Vec<NetworkProtocol>;
    unit_request!();

    fn build_response(r: &Vec<NetworkProtocol>) -> String {
        body(Self::NS, "GetNetworkProtocolsResponse", |w, _| {
            for p in r.iter().filter(|p| is_name(&p.name)) {
                w.open("tds", "NetworkProtocols", &[]);
                w.element("tt", "Name", &[], &p.name);
                w.element("tt", "Enabled", &[], bool_text(p.enabled));
                for port in &p.ports {
                    w.element("tt", "Port", &[], &port.to_string());
                }
                w.close("tds", "NetworkProtocols");
            }
        })
    }

    fn parse_response(b: &Node) -> Result<Vec<NetworkProtocol>, Error> {
        expect_response::<Self>(b)?;
        Ok(each(b, "NetworkProtocols", |n| NetworkProtocol {
            name: n.kid_text("Name").unwrap_or_default().to_string(),
            enabled: n.kid_text("Enabled").and_then(parse_bool).unwrap_or(false),
            ports: n.kids("Port").filter_map(|p| parse_u32(p.text_of())).take(MAX_ENTRIES).collect(),
        }))
    }
}

/// `GetNetworkDefaultGateway`: the gateway addresses.
pub struct GetNetworkDefaultGateway;

impl Operation for GetNetworkDefaultGateway {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetNetworkDefaultGateway";
    type Request = ();
    type Response = Vec<String>;
    unit_request!();

    fn build_response(r: &Vec<String>) -> String {
        body(Self::NS, "GetNetworkDefaultGatewayResponse", |w, _| {
            w.open("tds", "NetworkGateway", &[]);
            for g in r {
                let tag = if g.parse::<std::net::Ipv6Addr>().is_ok() { "IPv6Address" } else { "IPv4Address" };
                w.element("tt", tag, &[], g);
            }
            w.close("tds", "NetworkGateway");
        })
    }

    fn parse_response(b: &Node) -> Result<Vec<String>, Error> {
        expect_response::<Self>(b)?;
        let gw = b.kid("NetworkGateway").unwrap_or(b);
        let v4 = gw.kids("IPv4Address");
        let v6 = gw.kids("IPv6Address");
        Ok(v4.chain(v6).map(|n| n.text_of().to_string()).filter(|a| !a.is_empty()).take(MAX_ENTRIES).collect())
    }
}
