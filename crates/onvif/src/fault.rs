//! SOAP faults, in both versions, with the ONVIF subcodes (ONVIF Core's
//! error-handling annex: a fault's side (`Sender`/`Receiver`, SOAP 1.1's
//! `Client`/`Server`) and an optional ONVIF-defined subcode, carried in
//! `detail` for 1.1 and in `Code/Subcode` for 1.2) and the HTTP status the
//! SOAP 1.2 HTTP binding ONVIF Core adopts gives each side.

use crate::soap::{Envelope, EnvelopeBuilder, Version};
use crate::tree::Node;
use crate::writer::{self, Writer};

/// The ONVIF subcodes this crate names (ONVIF Core's fault table); a
/// camera or client fault not in this list is still read, with
/// [`Fault::subcode`] holding its raw text.
pub mod subcode {
    /// `ter:NotAuthorized`.
    pub const NOT_AUTHORIZED: &str = "ter:NotAuthorized";
    /// `ter:ActionNotSupported`.
    pub const ACTION_NOT_SUPPORTED: &str = "ter:ActionNotSupported";
    /// `ter:InvalidArgVal`.
    pub const INVALID_ARG_VAL: &str = "ter:InvalidArgVal";
    /// `ter:NoProfile`.
    pub const NO_PROFILE: &str = "ter:NoProfile";
    /// `ter:NoConfig`.
    pub const NO_CONFIG: &str = "ter:NoConfig";
    /// `ter:ServiceNotSupported`.
    pub const SERVICE_NOT_SUPPORTED: &str = "ter:ServiceNotSupported";
    /// `ter:Action`.
    pub const ACTION: &str = "ter:Action";
    /// `wsse:FailedAuthentication`.
    pub const FAILED_AUTHENTICATION: &str = "wsse:FailedAuthentication";
    /// `wsse:InvalidSecurity`.
    pub const INVALID_SECURITY: &str = "wsse:InvalidSecurity";
}

/// Which side of the exchange a fault blames: the SOAP 1.2 names, which
/// this crate uses for 1.1 faults too (`Client` reads as `Sender`, `Server`
/// as `Receiver`: the same HTTP statuses follow either way).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The request was at fault (SOAP 1.1 `Client`); HTTP `400`.
    Sender,
    /// The server was at fault (SOAP 1.1 `Server`); HTTP `500`.
    Receiver,
}

/// A SOAP fault: which side it blames, its ONVIF subcode when one was
/// given, the human-readable reason, and any extra detail text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// `Sender` or `Receiver`.
    pub side: Side,
    /// An ONVIF subcode such as [`subcode::NOT_AUTHORIZED`], when the
    /// fault named one.
    pub subcode: Option<String>,
    /// The fault's reason text (`faultstring` in 1.1, `Reason/Text` in
    /// 1.2).
    pub reason: String,
    /// Any further detail text, kept as the plain text of the `detail`
    /// (1.1) or `Detail` (1.2) element when it carries some.
    pub detail: Option<String>,
}

impl Fault {
    /// The HTTP status the SOAP 1.2 HTTP binding gives this fault's side
    /// (ONVIF Core adopts it for both SOAP versions): `400` for `Sender`,
    /// `500` for `Receiver`.
    pub fn http_status(&self) -> u16 {
        match self.side {
            Side::Sender => 400,
            Side::Receiver => 500,
        }
    }

    /// Reads `envelope` as a fault, when its body is one (`None` for an
    /// envelope that carries a normal operation).
    pub fn parse(envelope: &Envelope) -> Option<Fault> {
        if !envelope.body.name.is(envelope.version.ns(), "Fault") {
            return None;
        }
        match envelope.version {
            Version::V11 => parse_v11(&envelope.body),
            Version::V12 => parse_v12(&envelope.body, envelope.version.ns()),
        }
    }

    /// Builds a whole SOAP envelope (not only the `Fault` element) carrying
    /// this fault, in `version`.
    pub fn build(&self, version: Version) -> String {
        let body = match version {
            Version::V11 => build_v11(self),
            Version::V12 => build_v12(self),
        };
        EnvelopeBuilder::new(version).body_fragment(body).build()
    }
}

fn side_from_code_text(text: &str) -> Side {
    let last = text.rsplit(':').next().unwrap_or(text);
    if last.eq_ignore_ascii_case("server") || last.eq_ignore_ascii_case("receiver") {
        Side::Receiver
    } else {
        Side::Sender
    }
}

/// `detail`'s own text, when it has some directly (not only in a child
/// element): good enough for this step's fixtures, refined by later ones
/// if a real camera's shape needs more.
fn detail_text(detail: &Node) -> Option<String> {
    let text = detail.text_of();
    if text.is_empty() { None } else { Some(text.to_string()) }
}

/// The first `Value` text found anywhere under `node` (depth one or two:
/// `Subcode/Value` in 1.1's `detail`, `Code/Subcode/Value` in 1.2).
fn first_value_text(node: &Node) -> Option<String> {
    for child in &node.children {
        if child.name.local == "Value" {
            let text = child.text_of();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
        if let Some(found) = first_value_text(child) {
            return Some(found);
        }
    }
    None
}

fn parse_v11(fault_el: &Node) -> Option<Fault> {
    let faultcode = fault_el.children.iter().find(|c| c.name.local == "faultcode")?.text_of();
    let side = side_from_code_text(faultcode);
    let reason = fault_el
        .children
        .iter()
        .find(|c| c.name.local == "faultstring")
        .map(|c| c.text_of().to_string())
        .unwrap_or_default();
    let detail_el = fault_el.children.iter().find(|c| c.name.local == "detail");
    let subcode = detail_el.and_then(first_value_text);
    let detail = detail_el.and_then(detail_text);
    Some(Fault { side, subcode, reason, detail })
}

fn parse_v12(fault_el: &Node, env_ns: &str) -> Option<Fault> {
    let code = fault_el.first_child(env_ns, "Code")?;
    let value = code.first_child(env_ns, "Value")?.text_of();
    let side = side_from_code_text(value);
    let subcode = code
        .first_child(env_ns, "Subcode")
        .and_then(|s| s.first_child(env_ns, "Value"))
        .map(|v| v.text_of().to_string());
    let reason = fault_el
        .first_child(env_ns, "Reason")
        .and_then(|r| r.children.first())
        .map(|t| t.text_of().to_string())
        .unwrap_or_default();
    let detail = fault_el.first_child(env_ns, "Detail").and_then(detail_text);
    Some(Fault { side, subcode, reason, detail })
}

/// The declaration the prefix of `subcode` needs. A subcode is a QName in
/// text, and a client that resolves it (onvif-zeep-async fails the whole
/// answer with "No namespace defined for 'ter'", measured) finds the prefix
/// declared in scope or not at all.
fn subcode_namespace(subcode: Option<&str>) -> Option<(&'static str, &'static str)> {
    match subcode?.split_once(':')?.0 {
        "ter" => Some(("xmlns:ter", writer::ns::TER)),
        "wsse" => Some(("xmlns:wsse", writer::ns::WSSE)),
        _ => None,
    }
}

fn build_v11(fault: &Fault) -> String {
    let code_text = match fault.side {
        Side::Sender => "SOAP-ENV:Client",
        Side::Receiver => "SOAP-ENV:Server",
    };
    let mut w = Writer::new();
    let declared = subcode_namespace(fault.subcode.as_deref());
    let mut attrs = vec![("xmlns:SOAP-ENV", writer::ns::SOAP11)];
    attrs.extend(declared);
    w.open("SOAP-ENV", "Fault", &attrs);
    w.element("", "faultcode", &[], code_text);
    w.element("", "faultstring", &[], &fault.reason);
    if fault.subcode.is_some() || fault.detail.is_some() {
        w.open("", "detail", &[]);
        if let Some(subcode) = &fault.subcode {
            w.open("SOAP-ENV", "Subcode", &[]);
            w.element("SOAP-ENV", "Value", &[], subcode);
            w.close("SOAP-ENV", "Subcode");
        }
        if let Some(detail) = &fault.detail {
            w.raw(&writer::escape_text(detail));
        }
        w.close("", "detail");
    }
    w.close("SOAP-ENV", "Fault");
    w.finish()
}

fn build_v12(fault: &Fault) -> String {
    let value_text = match fault.side {
        Side::Sender => "env:Sender",
        Side::Receiver => "env:Receiver",
    };
    let mut w = Writer::new();
    let declared = subcode_namespace(fault.subcode.as_deref());
    let mut attrs = vec![("xmlns:env", writer::ns::SOAP12)];
    attrs.extend(declared);
    w.open("env", "Fault", &attrs);
    w.open("env", "Code", &[]);
    w.element("env", "Value", &[], value_text);
    if let Some(subcode) = &fault.subcode {
        w.open("env", "Subcode", &[]);
        w.element("env", "Value", &[], subcode);
        w.close("env", "Subcode");
    }
    w.close("env", "Code");
    w.open("env", "Reason", &[]);
    w.element("env", "Text", &[("xml:lang", "en")], &fault.reason);
    w.close("env", "Reason");
    if let Some(detail) = &fault.detail {
        w.open("env", "Detail", &[]);
        w.raw(&writer::escape_text(detail));
        w.close("env", "Detail");
    }
    w.close("env", "Fault");
    w.finish()
}

#[cfg(test)]
#[path = "fault_tests.rs"]
mod tests;
