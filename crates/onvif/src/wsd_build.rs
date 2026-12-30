//! Writing a WS-Discovery datagram (F18 OVA4); see [`crate::wsd`].

use crate::writer::{Writer, ns};
use crate::wsd::{AppSequence, Datagram, Dialect, Header, Message, NS_DN, Probe, Target};
use crate::xml::QName;

impl Datagram {
    /// The datagram's text: a SOAP envelope of its version with the `a:`
    /// (WS-Addressing) and `d:` (WS-Discovery) prefixes declared once on it,
    /// the header blocks that are set, and the message. The `wsa:Action` is
    /// the one of the message's kind, whatever [`Header::action`] holds.
    pub fn build(&self) -> String {
        let dialect = self.dialect;
        let mut w = Writer::new();
        w.raw("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        w.open(
            "s",
            "Envelope",
            &[("xmlns:s", self.soap.ns()), ("xmlns:a", dialect.wsa_ns()), ("xmlns:d", dialect.ns())],
        );
        w.open("s", "Header", &[]);
        w.element("a", "Action", &[], &dialect.action(self.message.kind()));
        write_header(&mut w, &self.header);
        w.close("s", "Header");
        w.open("s", "Body", &[]);
        write_message(&mut w, dialect, &self.message);
        w.close("s", "Body");
        w.close("s", "Envelope");
        w.finish()
    }
}

fn write_header(w: &mut Writer, h: &Header) {
    if let Some(id) = &h.message_id {
        w.element("a", "MessageID", &[], id);
    }
    if let Some(id) = &h.relates_to {
        w.element("a", "RelatesTo", &[], id);
    }
    if let Some(to) = &h.to {
        w.element("a", "To", &[], to);
    }
    if let Some(seq) = &h.app_sequence {
        write_sequence(w, seq);
    }
}

fn write_sequence(w: &mut Writer, seq: &AppSequence) {
    let instance = seq.instance_id.to_string();
    let number = seq.message_number.to_string();
    let mut attrs: Vec<(&str, &str)> = vec![("InstanceId", &instance)];
    if let Some(id) = &seq.sequence_id {
        attrs.push(("SequenceId", id));
    }
    attrs.push(("MessageNumber", &number));
    w.element("d", "AppSequence", &attrs, "");
}

fn write_message(w: &mut Writer, dialect: Dialect, message: &Message) {
    let kind = message.kind().name();
    w.open("d", kind, &[]);
    match message {
        Message::Probe(p) => write_probe(w, dialect, p),
        Message::Hello(t) | Message::Bye(t) => write_target(w, t),
        Message::Resolve(endpoint) => write_endpoint(w, endpoint),
        Message::ProbeMatches(all) => {
            for t in all {
                w.open("d", "ProbeMatch", &[]);
                write_target(w, t);
                w.close("d", "ProbeMatch");
            }
        }
        Message::ResolveMatches(found) => {
            if let Some(t) = found {
                w.open("d", "ResolveMatch", &[]);
                write_target(w, t);
                w.close("d", "ResolveMatch");
            }
        }
    }
    w.close("d", kind);
}

fn write_endpoint(w: &mut Writer, endpoint: &str) {
    w.open("a", "EndpointReference", &[]);
    w.element("a", "Address", &[], endpoint);
    w.close("a", "EndpointReference");
}

fn write_probe(w: &mut Writer, dialect: Dialect, p: &Probe) {
    write_types(w, &p.types);
    let match_by = p.match_by.uri(dialect);
    if !p.scopes.is_empty() || match_by.is_some() {
        let attrs: Vec<(&str, &str)> = match_by.as_deref().map(|m| ("MatchBy", m)).into_iter().collect();
        w.element("d", "Scopes", &attrs, &p.scopes.join(" "));
    }
}

fn write_target(w: &mut Writer, t: &Target) {
    write_endpoint(w, &t.endpoint);
    write_types(w, &t.types);
    if !t.scopes.is_empty() {
        w.element("d", "Scopes", &[], &t.scopes.join(" "));
    }
    if !t.xaddrs.is_empty() {
        w.element("d", "XAddrs", &[], &t.xaddrs.join(" "));
    }
    w.element("d", "MetadataVersion", &[], &t.metadata_version.to_string());
}

/// `d:Types` with the namespace of every name declared on the element
/// itself: the well-known prefixes of this crate where there is one (`dn`,
/// `tds`...), `n0`, `n1`... for the others; a name with no namespace bare.
fn write_types(w: &mut Writer, types: &[QName]) {
    if types.is_empty() {
        return;
    }
    let mut decls: Vec<(String, String)> = Vec::new();
    let mut tokens: Vec<String> = Vec::new();
    for t in types {
        let Some(uri) = t.ns.as_deref() else {
            tokens.push(t.local.clone());
            continue;
        };
        let prefix = match decls.iter().find(|(_, u)| u == uri) {
            Some((p, _)) => p.clone(),
            None => {
                let fixed = match uri {
                    NS_DN => Some("dn"),
                    ns::TDS => Some("tds"),
                    ns::TRT => Some("trt"),
                    ns::TT => Some("tt"),
                    _ => None,
                };
                let prefix = fixed.map_or_else(|| format!("n{}", decls.len()), str::to_string);
                decls.push((prefix.clone(), uri.to_string()));
                prefix
            }
        };
        tokens.push(format!("{prefix}:{}", t.local));
    }
    let names: Vec<String> = decls.iter().map(|(p, _)| format!("xmlns:{p}")).collect();
    let attrs: Vec<(&str, &str)> =
        names.iter().map(String::as_str).zip(decls.iter().map(|(_, u)| u.as_str())).collect();
    w.element("d", "Types", &attrs, &tokens.join(" "));
}
