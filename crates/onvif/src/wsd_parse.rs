//! Reading a WS-Discovery datagram (F18 OVA4); see [`crate::wsd`].

use crate::match_rules::MatchRule;
use crate::soap::Version;
use crate::tree::{Node, resolve_qname, tree};
use crate::value::{Error as ValueError, NodeExt, parse_u32};
use crate::writer::ns;
use crate::wsd::{
    AppSequence, Datagram, Dialect, Error, Header, Kind, MAX_DATAGRAM, MAX_ITEM, MAX_MATCHES, MAX_SCOPES, MAX_TYPES,
    MAX_XADDRS, Message, NS_DN, Probe, Target,
};
use crate::xml::{Limits, QName};

/// The element budget of one datagram: far above any real device's answer.
const MAX_NODES: usize = 2_000;

/// Prefixes a camera uses in `d:Types` without declaring them, as ONVIF's
/// examples write them.
const KNOWN_PREFIXES: [(&str, &str); 4] = [("dn", NS_DN), ("tds", ns::TDS), ("trt", ns::TRT), ("tt", ns::TT)];

impl Datagram {
    /// Reads one datagram: either dialect, either SOAP version, either
    /// WS-Addressing namespace. The message is the body's element; the
    /// `wsa:Action` is kept as read and not enforced (a camera with a wrong
    /// action and a right body is still read). Anything over a limit is
    /// dropped and [`Datagram::truncated`] set; nothing is a panic.
    pub fn parse(data: &[u8]) -> Result<Datagram, Error> {
        if data.len() > MAX_DATAGRAM {
            return Err(Error::TooLarge(data.len()));
        }
        let limits = Limits { max_bytes: MAX_DATAGRAM, max_depth: 16, max_attrs: 32, ..Limits::DEFAULT };
        let root = tree(data, limits, MAX_NODES)?;
        let soap = root.name.ns.as_deref().and_then(Version::from_ns).filter(|_| root.name.local == "Envelope");
        let soap = soap.ok_or(Error::NotAnEnvelope)?;
        let body = root.first_child(soap.ns(), "Body").ok_or(Error::NotDiscovery)?;
        let el = body.children.first().ok_or(Error::NotDiscovery)?;
        let dialect = el.name.ns.as_deref().and_then(Dialect::from_ns).ok_or(Error::NotDiscovery)?;
        let kind = Kind::from_name(&el.name.local).ok_or(Error::NotDiscovery)?;
        let header = root.first_child(soap.ns(), "Header").map(read_header).unwrap_or_default();
        let mut truncated = false;
        let chain = [&root, body, el];
        let message = match kind {
            Kind::Probe => Message::Probe(read_probe(&chain, &mut truncated)),
            Kind::Hello => Message::Hello(read_target(&chain, &mut truncated)),
            Kind::Bye => Message::Bye(read_target(&chain, &mut truncated)),
            Kind::Resolve => {
                let address = endpoint_of(el).ok_or(ValueError::Missing("EndpointReference/Address"))?;
                Message::Resolve(address)
            }
            Kind::ResolveMatches => {
                let found = el.kid("ResolveMatch").map(|m| read_target(&[&root, body, el, m], &mut truncated));
                Message::ResolveMatches(found)
            }
            Kind::ProbeMatches => {
                let mut all = Vec::new();
                for m in el.kids("ProbeMatch") {
                    if all.len() >= MAX_MATCHES {
                        truncated = true;
                        break;
                    }
                    all.push(read_target(&[&root, body, el, m], &mut truncated));
                }
                Message::ProbeMatches(all)
            }
        };
        Ok(Datagram { soap, dialect, header, message, truncated })
    }
}

fn read_header(h: &Node) -> Header {
    let text = |local: &str| h.kid_text(local).map(str::to_string);
    Header {
        action: text("Action"),
        message_id: text("MessageID"),
        relates_to: text("RelatesTo"),
        to: text("To"),
        app_sequence: h.kid("AppSequence").and_then(read_sequence),
    }
}

fn read_sequence(n: &Node) -> Option<AppSequence> {
    let instance_id = n.attr_any("InstanceId").and_then(parse_u32)?;
    let message_number = n.attr_any("MessageNumber").and_then(parse_u32)?;
    let sequence_id = n.attr_any("SequenceId").map(str::to_string).filter(|s| !s.is_empty());
    Some(AppSequence { instance_id, sequence_id, message_number })
}

fn endpoint_of(n: &Node) -> Option<String> {
    n.path(&["EndpointReference", "Address"]).map(|a| a.text_of().to_string()).filter(|a| !a.is_empty())
}

fn read_probe(chain: &[&Node], truncated: &mut bool) -> Probe {
    let Some(el) = chain.last() else { return Probe::default() };
    let types = read_types(chain, el, truncated);
    let (scopes, match_by) = match el.kid("Scopes") {
        Some(s) => {
            (read_list(s.text_of(), MAX_SCOPES, truncated), MatchRule::from_uri(s.attr_any("MatchBy").unwrap_or("")))
        }
        None => (Vec::new(), MatchRule::default()),
    };
    Probe { types, scopes, match_by }
}

/// A `Hello`, a `Bye`, a `ProbeMatch` or a `ResolveMatch`: `chain` ends at it.
fn read_target(chain: &[&Node], truncated: &mut bool) -> Target {
    let Some(el) = chain.last() else { return Target::default() };
    let scopes = el.kid("Scopes").map(|s| read_list(s.text_of(), MAX_SCOPES, truncated)).unwrap_or_default();
    let mut xaddrs = el.kid("XAddrs").map(|s| read_list(s.text_of(), MAX_XADDRS, truncated)).unwrap_or_default();
    xaddrs.retain(|a| is_http(a));
    Target {
        endpoint: endpoint_of(el).unwrap_or_default(),
        types: read_types(chain, el, truncated),
        scopes,
        xaddrs,
        metadata_version: el.kid_u32("MetadataVersion").unwrap_or(0),
    }
}

fn is_http(addr: &str) -> bool {
    let lower = addr.get(..8).unwrap_or(addr).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// The first `max` whitespace-separated, de-duplicated items under
/// [`MAX_ITEM`] bytes; `truncated` is set when one was left out.
fn read_list(text: &str, max: usize, truncated: &mut bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in text.split_whitespace() {
        if item.len() > MAX_ITEM || out.len() >= max {
            *truncated = true;
            continue;
        }
        if !out.iter().any(|o| o == item) {
            out.push(item.to_string());
        }
    }
    out
}

fn read_types(chain: &[&Node], el: &Node, truncated: &mut bool) -> Vec<QName> {
    let Some(types) = el.kid("Types") else { return Vec::new() };
    let mut scope: Vec<&Node> = chain.to_vec();
    scope.push(types);
    let mut out: Vec<QName> = Vec::new();
    for token in read_list(types.text_of(), MAX_TYPES, truncated) {
        let Some(name) = resolve_qname(&scope, &token).or_else(|| known_prefix(&token)) else { continue };
        // A local name is an NCName: a second colon is no name this crate can write back.
        if name.local.contains(':') {
            continue;
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// A prefix nobody declared: ONVIF's own prefix when it is one of those, the
/// bare local name otherwise.
fn known_prefix(token: &str) -> Option<QName> {
    let (prefix, local) = token.split_once(':')?;
    if local.is_empty() {
        return None;
    }
    let ns = KNOWN_PREFIXES.iter().find(|(p, _)| *p == prefix).map(|(_, ns)| (*ns).to_string());
    Some(QName { ns, local: local.to_string() })
}
