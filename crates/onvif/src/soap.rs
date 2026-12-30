//! SOAP 1.1 and 1.2 envelopes: which version a document or a `Content-Type`
//! names, the envelope's header blocks and its body's first element (an
//! operation's name, by this crate's convention: its namespace URI and
//! local name together, the way ONVIF operations are always read whatever
//! prefix a camera or a client happened to write), and a small builder for
//! the two versions' different wrapping.

use crate::tree::{self, Node};
use crate::writer::{self, Writer};
use crate::xml::{self, Limits, QName};
use thiserror::Error;

/// The most elements one SOAP envelope (header and body together) may hold.
/// An NVR answers `GetProfiles` for every channel: a profile is about sixty
/// elements here and more than a hundred on a camera with PTZ and analytics,
/// so 64 channels with three streams each (192 profiles) are 12,000 to 20,000
/// of them inside one MiB. The old bound of 16,384 refused such an answer
/// whole, where the typed list would have kept 64 profiles and said it cut.
/// The reader's 100,000 events (two for an element, one more for its text)
/// bound a tree to about 50,000 elements, a few MiB, whatever this says.
const MAX_NODES: usize = 50_000;

/// Which SOAP envelope namespace a document uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// `http://schemas.xmlsoap.org/soap/envelope/`.
    V11,
    /// `http://www.w3.org/2003/05/soap-envelope`.
    V12,
}

impl Version {
    /// The envelope namespace URI of this version.
    pub fn ns(self) -> &'static str {
        match self {
            Version::V11 => writer::ns::SOAP11,
            Version::V12 => writer::ns::SOAP12,
        }
    }

    /// The version whose envelope namespace is `ns`, if any.
    pub fn from_ns(ns: &str) -> Option<Version> {
        match ns {
            writer::ns::SOAP11 => Some(Version::V11),
            writer::ns::SOAP12 => Some(Version::V12),
            _ => None,
        }
    }

    /// The version a `Content-Type` header names: `application/soap+xml`
    /// (with or without `;action=...`/`;charset=...`) is 1.2, `text/xml`
    /// (with `SOAPAction` carried separately, as the header of the same
    /// name) is 1.1.
    pub fn from_content_type(content_type: &str) -> Option<Version> {
        let base = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        match base.as_str() {
            "application/soap+xml" => Some(Version::V12),
            "text/xml" => Some(Version::V11),
            _ => None,
        }
    }
}

/// Everything parsing a SOAP envelope can fail on.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    /// The XML underneath did not parse (see [`xml::Error`]'s variants).
    #[error(transparent)]
    Xml(#[from] xml::Error),
    /// The root element is not a SOAP `Envelope` in a version this crate
    /// knows (SOAP 1.1 or 1.2).
    #[error("not a SOAP envelope")]
    NotAnEnvelope,
    /// There is no `Body` element, or `Body` has no element in it.
    #[error("the envelope has no body")]
    NoBody,
}

/// A parsed envelope: its version, its header's blocks (the `Header`
/// element's own children, each a whole subtree), the operation named by
/// the body's first (and only expected) element, and that element itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// The version read from the envelope's own namespace.
    pub version: Version,
    /// The header's blocks, in document order; empty when there is no
    /// `Header` element or it is empty (`mustUnderstand` is not enforced:
    /// this crate never claims to be a full node on the header's behalf).
    pub header: Vec<Node>,
    /// The namespace and local name of the body's element: an ONVIF
    /// operation such as `GetDeviceInformation`, or `Fault`.
    pub operation: QName,
    /// The body's element, whole: its own attributes and children are the
    /// operation's own parameters or answer (typed by later steps).
    pub body: Node,
}

impl Envelope {
    /// Reads `data` as a whole SOAP envelope, bounded by `limits`.
    pub fn parse(data: &[u8], limits: Limits) -> Result<Envelope, Error> {
        let root = tree::tree(data, limits, MAX_NODES)?;
        let Some(ns) = root.name.ns.as_deref() else { return Err(Error::NotAnEnvelope) };
        let Some(version) = Version::from_ns(ns) else { return Err(Error::NotAnEnvelope) };
        if root.name.local != "Envelope" {
            return Err(Error::NotAnEnvelope);
        }
        let env_ns = version.ns();
        let header = root.first_child(env_ns, "Header").map(|h| h.children.clone()).unwrap_or_default();
        let body_el = root.first_child(env_ns, "Body").ok_or(Error::NoBody)?;
        let operation_el = body_el.children.first().ok_or(Error::NoBody)?;
        // A qualified name held in the body's text (an event's topic) is
        // declared by any ancestor, the envelope included: the body keeps them.
        let mut body = operation_el.clone();
        body.decls = [&root.decls, &body_el.decls, &operation_el.decls].into_iter().flatten().cloned().collect();
        Ok(Envelope { version, header, operation: operation_el.name.clone(), body })
    }
}

/// Builds a SOAP envelope's text: the fixed shell of either version around
/// header blocks and a body the caller already wrote as XML fragments (the
/// typed per-message builders of later steps supply them; this step's own
/// tests write theirs by hand, which is all `EnvelopeBuilder` itself needs
/// to prove).
#[derive(Debug)]
pub struct EnvelopeBuilder {
    version: Version,
    header: Vec<String>,
    body: String,
}

impl EnvelopeBuilder {
    /// A builder for `version`, with no header and an empty body.
    pub fn new(version: Version) -> Self {
        EnvelopeBuilder { version, header: Vec::new(), body: String::new() }
    }

    /// Adds one header block (an already-serialized fragment, such as a
    /// `wsse:Security` element).
    pub fn header_fragment(mut self, fragment: impl Into<String>) -> Self {
        self.header.push(fragment.into());
        self
    }

    /// Sets the body to `fragment` (an already-serialized element: the
    /// operation's request, its answer, or a `Fault`).
    pub fn body_fragment(mut self, fragment: impl Into<String>) -> Self {
        self.body = fragment.into();
        self
    }

    /// The envelope's text, with an XML declaration, the fixed `s` prefix
    /// bound to this builder's version, and the header only when at least
    /// one block was added.
    pub fn build(self) -> String {
        let mut w = Writer::new();
        w.raw("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        let s_ns = self.version.ns();
        w.open("s", "Envelope", &[("xmlns:s", s_ns)]);
        if !self.header.is_empty() {
            w.open("s", "Header", &[]);
            for block in &self.header {
                w.raw(block);
            }
            w.close("s", "Header");
        }
        w.open("s", "Body", &[]);
        w.raw(&self.body);
        w.close("s", "Body");
        w.close("s", "Envelope");
        w.finish()
    }
}

#[cfg(test)]
#[path = "soap_tests.rs"]
mod tests;
