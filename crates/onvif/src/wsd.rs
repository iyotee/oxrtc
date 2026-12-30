//! WS-Discovery messages as ONVIF Core section 7 uses them (F18 OVA4): the
//! SOAP-over-UDP datagrams `Probe`, `ProbeMatches`, `Hello`, `Bye`,
//! `Resolve` and `ResolveMatches`, with their `wsa:` headers and the
//! `d:AppSequence`, in WS-Discovery 1.0 (2005/04, what ONVIF names and every
//! camera speaks) and 1.1 (2009/01, OASIS, which a few devices answer with).
//!
//! [`Datagram::parse`] reads either dialect, either SOAP version and either
//! WS-Addressing namespace (cameras mix them), keeps every address of
//! `d:XAddrs` (a space-separated list: go2rtc 1.9.15 keeps the whole string,
//! which does not parse as a URL for a camera that lists two), and resolves
//! the `d:Types` qualified names against the declarations in scope, falling
//! back to the prefixes ONVIF's examples use (`dn`, `tds`) for the camera that
//! forgets to declare them. [`Datagram::build`] writes one back; the two
//! agree on everything a responder or a fixture writes.
//!
//! No socket and no clock: a datagram's id and instance numbers are the
//! caller's ([`uuid_urn`] formats random bytes the caller drew).

use thiserror::Error;

use crate::match_rules::MatchRule;
use crate::soap;
use crate::value;
use crate::xml::{self, QName};

/// The ONVIF network wsdl namespace: `dn:NetworkVideoTransmitter` lives here.
pub const NS_DN: &str = "http://www.onvif.org/ver10/network/wsdl";

/// The largest datagram read (a UDP datagram cannot be larger).
pub const MAX_DATAGRAM: usize = 64 * 1024;
/// The most `d:XAddrs` addresses kept from one message.
pub const MAX_XADDRS: usize = 16;
/// The most scopes kept from one message.
pub const MAX_SCOPES: usize = 128;
/// The longest address or scope kept (longer ones are dropped).
pub const MAX_ITEM: usize = 512;
/// The most types kept from one message.
pub const MAX_TYPES: usize = 64;
/// The most `ProbeMatch` entries kept from one `ProbeMatches`.
pub const MAX_MATCHES: usize = 64;

/// The version of WS-Discovery a datagram speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dialect {
    /// WS-Discovery 1.0 (April 2005), with WS-Addressing 2004/08: ONVIF's.
    #[default]
    V10,
    /// WS-Discovery 1.1 (OASIS, 2009), with WS-Addressing 1.0.
    V11,
}

impl Dialect {
    /// The namespace of `d:Probe` and the rest.
    pub fn ns(self) -> &'static str {
        match self {
            Dialect::V10 => "http://schemas.xmlsoap.org/ws/2005/04/discovery",
            Dialect::V11 => "urn:docs-oasis-open-org:ws-dd:ns:discovery:2009:01",
        }
    }

    /// The dialect whose message namespace is `ns`.
    pub fn from_ns(ns: &str) -> Option<Dialect> {
        [Dialect::V10, Dialect::V11].into_iter().find(|d| d.ns() == ns)
    }

    /// The WS-Addressing namespace this dialect writes.
    pub fn wsa_ns(self) -> &'static str {
        match self {
            Dialect::V10 => "http://schemas.xmlsoap.org/ws/2004/08/addressing",
            Dialect::V11 => "http://www.w3.org/2005/08/addressing",
        }
    }

    /// The `wsa:To` of a multicast message of this dialect.
    pub fn to_uri(self) -> &'static str {
        match self {
            Dialect::V10 => "urn:schemas-xmlsoap-org:ws:2005:04:discovery",
            Dialect::V11 => "urn:docs-oasis-open-org:ws-dd:ns:discovery:2009:01",
        }
    }

    /// The prefix of the action URIs (`.../Probe`) and of the `MatchBy` rules.
    pub fn match_base(self) -> &'static str {
        match self {
            Dialect::V10 => "http://schemas.xmlsoap.org/ws/2005/04/discovery/",
            Dialect::V11 => "http://docs.oasis-open.org/ws-dd/ns/discovery/2009/01/",
        }
    }

    /// The anonymous reply address of this dialect's WS-Addressing.
    pub fn anonymous(self) -> &'static str {
        match self {
            Dialect::V10 => "http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous",
            Dialect::V11 => "http://www.w3.org/2005/08/addressing/anonymous",
        }
    }

    /// The `wsa:Action` of `kind` in this dialect.
    pub fn action(self, kind: Kind) -> String {
        format!("{}{}", self.match_base(), kind.name())
    }
}

/// Which of the six messages a datagram is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A device announces itself.
    Hello,
    /// A device leaves.
    Bye,
    /// A client searches.
    Probe,
    /// A device answers a Probe.
    ProbeMatches,
    /// A client asks for one device's addresses by its endpoint.
    Resolve,
    /// A device answers a Resolve.
    ResolveMatches,
}

impl Kind {
    /// The body element's local name, which is the action's last segment.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Hello => "Hello",
            Kind::Bye => "Bye",
            Kind::Probe => "Probe",
            Kind::ProbeMatches => "ProbeMatches",
            Kind::Resolve => "Resolve",
            Kind::ResolveMatches => "ResolveMatches",
        }
    }

    /// The kind a body element's local name names.
    pub fn from_name(local: &str) -> Option<Kind> {
        [Kind::Hello, Kind::Bye, Kind::Probe, Kind::ProbeMatches, Kind::Resolve, Kind::ResolveMatches]
            .into_iter()
            .find(|k| k.name() == local)
    }
}

/// `d:AppSequence`: lets a client order a device's announcements and notice a
/// restart (the instance id grows when the device restarts, the message
/// number with each message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSequence {
    /// Changes (grows) each time the device restarts.
    pub instance_id: u32,
    /// Names a sequence when the device keeps several.
    pub sequence_id: Option<String>,
    /// Grows with each message of the instance.
    pub message_number: u32,
}

/// The addressing headers of a datagram.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Header {
    /// `wsa:Action` as read; [`Datagram::build`] always writes the one of
    /// the message's kind, so this is information on a parsed message only.
    pub action: Option<String>,
    /// `wsa:MessageID`, `urn:uuid:...`.
    pub message_id: Option<String>,
    /// `wsa:RelatesTo`: the id of the message this one answers.
    pub relates_to: Option<String>,
    /// `wsa:To`.
    pub to: Option<String>,
    /// `d:AppSequence`.
    pub app_sequence: Option<AppSequence>,
}

impl Header {
    /// The header of an answer to the message with this header: the
    /// anonymous address, `RelatesTo` the request's id.
    pub fn reply(&self, dialect: Dialect, message_id: String, app_sequence: Option<AppSequence>) -> Header {
        Header {
            action: None,
            message_id: Some(message_id),
            relates_to: self.message_id.clone(),
            to: Some(dialect.anonymous().to_string()),
            app_sequence,
        }
    }
}

/// What a device says about itself in a `Hello`, a `Bye`, a `ProbeMatch` or a
/// `ResolveMatch`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Target {
    /// `wsa:EndpointReference/wsa:Address`: `urn:uuid:...`, stable across
    /// restarts and addresses (empty when the message carried none).
    pub endpoint: String,
    /// `d:Types`, resolved.
    pub types: Vec<QName>,
    /// `d:Scopes`, one URI each.
    pub scopes: Vec<String>,
    /// `d:XAddrs`: every address the device can be reached at, `http` or
    /// `https`, IPv4 or IPv6 (scope ids kept), in the order written.
    pub xaddrs: Vec<String>,
    /// `d:MetadataVersion`: grows when the device's metadata changes.
    pub metadata_version: u32,
}

/// A client's search.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Probe {
    /// The types a device must have (none: any).
    pub types: Vec<QName>,
    /// The scopes a device must match (none: any).
    pub scopes: Vec<String>,
    /// How the scopes are compared.
    pub match_by: MatchRule,
}

/// The six messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// A device announces itself.
    Hello(Target),
    /// A device leaves.
    Bye(Target),
    /// A client searches.
    Probe(Probe),
    /// A device answers a Probe: zero or more matches in one message.
    ProbeMatches(Vec<Target>),
    /// A client resolves an endpoint reference (its address).
    Resolve(String),
    /// A device answers a Resolve (`None`: an empty answer).
    ResolveMatches(Option<Target>),
}

impl Message {
    /// Which message this is.
    pub fn kind(&self) -> Kind {
        match self {
            Message::Hello(_) => Kind::Hello,
            Message::Bye(_) => Kind::Bye,
            Message::Probe(_) => Kind::Probe,
            Message::ProbeMatches(_) => Kind::ProbeMatches,
            Message::Resolve(_) => Kind::Resolve,
            Message::ResolveMatches(_) => Kind::ResolveMatches,
        }
    }
}

/// One datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datagram {
    /// The SOAP version of the envelope (1.2 is what WS-Discovery asks for).
    pub soap: soap::Version,
    /// The WS-Discovery version.
    pub dialect: Dialect,
    /// The addressing headers.
    pub header: Header,
    /// The message.
    pub message: Message,
    /// Set by [`Datagram::parse`] when something over a limit was dropped
    /// (more addresses, scopes, types or matches than kept, or one too long).
    pub truncated: bool,
}

impl Datagram {
    /// A SOAP 1.2 datagram of WS-Discovery 1.0.
    pub fn new(header: Header, message: Message) -> Datagram {
        Datagram { soap: soap::Version::V12, dialect: Dialect::V10, header, message, truncated: false }
    }

    /// A multicast Probe: `To` the discovery address.
    pub fn probe(dialect: Dialect, message_id: String, probe: Probe) -> Datagram {
        let header =
            Header { message_id: Some(message_id), to: Some(dialect.to_uri().to_string()), ..Header::default() };
        Datagram { dialect, ..Datagram::new(header, Message::Probe(probe)) }
    }

    /// A multicast Hello, with the device's next message number.
    pub fn hello(dialect: Dialect, message_id: String, seq: AppSequence, target: Target) -> Datagram {
        let header = Header {
            message_id: Some(message_id),
            to: Some(dialect.to_uri().to_string()),
            app_sequence: Some(seq),
            ..Header::default()
        };
        Datagram { dialect, ..Datagram::new(header, Message::Hello(target)) }
    }

    /// A multicast Bye.
    pub fn bye(dialect: Dialect, message_id: String, seq: AppSequence, target: Target) -> Datagram {
        let mut d = Datagram::hello(dialect, message_id, seq, target);
        if let Message::Hello(t) = d.message {
            d.message = Message::Bye(t);
        }
        d
    }

    /// A unicast Resolve of `endpoint`.
    pub fn resolve(dialect: Dialect, message_id: String, endpoint: String) -> Datagram {
        let header =
            Header { message_id: Some(message_id), to: Some(dialect.to_uri().to_string()), ..Header::default() };
        Datagram { dialect, ..Datagram::new(header, Message::Resolve(endpoint)) }
    }

    /// The answer to `request` (a Probe): the matches, in the request's
    /// dialect and SOAP version, `RelatesTo` its id.
    pub fn probe_matches(request: &Datagram, message_id: String, seq: AppSequence, matches: Vec<Target>) -> Datagram {
        Datagram {
            soap: request.soap,
            dialect: request.dialect,
            header: request.header.reply(request.dialect, message_id, Some(seq)),
            message: Message::ProbeMatches(matches),
            truncated: false,
        }
    }

    /// The answer to `request` (a Resolve).
    pub fn resolve_matches(
        request: &Datagram,
        message_id: String,
        seq: AppSequence,
        found: Option<Target>,
    ) -> Datagram {
        Datagram {
            soap: request.soap,
            dialect: request.dialect,
            header: request.header.reply(request.dialect, message_id, Some(seq)),
            message: Message::ResolveMatches(found),
            truncated: false,
        }
    }
}

/// Everything reading a datagram can fail on.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    /// More bytes than a UDP datagram holds.
    #[error("datagram of {0} bytes, over the {MAX_DATAGRAM} bytes read")]
    TooLarge(usize),
    /// The XML underneath did not parse.
    #[error(transparent)]
    Xml(#[from] xml::Error),
    /// The root is not a SOAP 1.1 or 1.2 envelope.
    #[error("not a SOAP envelope")]
    NotAnEnvelope,
    /// The body holds no WS-Discovery message.
    #[error("no WS-Discovery message in the body")]
    NotDiscovery,
    /// A required element is missing or a value does not read.
    #[error(transparent)]
    Value(#[from] value::Error),
}

/// `bytes` as the `urn:uuid:` URN of an RFC 4122 version 4 UUID (the
/// version and variant bits are set on the copy; the caller draws the bytes).
pub fn uuid_urn(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h = |range: std::ops::Range<usize>| -> String {
        bytes.get(range).unwrap_or(&[]).iter().map(|b| format!("{b:02x}")).collect()
    };
    format!("urn:uuid:{}-{}-{}-{}-{}", h(0..4), h(4..6), h(6..8), h(8..10), h(10..16))
}

#[cfg(test)]
#[path = "wsd_tests.rs"]
mod tests;
