//! What the responder says: `Hello`, `Bye`, `ProbeMatches` and
//! `ResolveMatches` (WS-Discovery 1.1 sections 4.1, 4.2, 5.2 and 6.2), as
//! SOAP 1.2 envelopes in the namespaces ONVIF Core fixes and the clients
//! (ONVIF Device Manager, `WSDiscovery` 2.1.2, go2rtc) parse. Every value
//! that came from configuration or from a peer is XML-escaped here, in one
//! place; the layout of an element is written once and shared by the four
//! messages.

use std::fmt::Write as _;

use crate::matching::DeviceType;
use crate::message::{DISCOVERY_TO, NS_ADDRESSING, NS_DEVICE, NS_DEVICE_SERVICE, NS_DISCOVERY, NS_ENVELOPE, escape};

/// `wsa:To` of a reply sent to a prober that named no `ReplyTo`.
const ANONYMOUS: &str = "http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous";
const ACTION_BASE: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery";

/// `d:AppSequence`: the instance (when the responder started) and the
/// number of the message, which lets a client drop a repeated or reordered
/// datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppSequence {
    /// Seconds since the epoch at which the responder started.
    pub instance_id: u32,
    /// 1 for the first message of the instance, counting up.
    pub message_number: u32,
}

/// One device as an answer describes it.
#[derive(Debug, Clone, Copy)]
pub struct Advert<'a> {
    /// `wsa:EndpointReference/wsa:Address`, the device's stable identity.
    pub endpoint: &'a str,
    /// What the device is.
    pub types: &'a [DeviceType],
    /// Its scopes.
    pub scopes: &'a [String],
    /// Where its device service is reachable, for this one recipient.
    pub xaddrs: &'a [String],
    /// Changes whenever the scopes or the services do.
    pub metadata_version: u32,
}

fn open(out: &mut String, message_id: &str, relates_to: Option<&str>, to: &str, action: &str, seq: AppSequence) {
    out.push_str(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = write!(
        out,
        r#"<e:Envelope xmlns:e="{NS_ENVELOPE}" xmlns:w="{NS_ADDRESSING}" xmlns:d="{NS_DISCOVERY}" xmlns:dn="{NS_DEVICE}" xmlns:tds="{NS_DEVICE_SERVICE}"><e:Header>"#
    );
    out.push_str("<w:MessageID>");
    escape(message_id, out);
    out.push_str("</w:MessageID>");
    if let Some(relates) = relates_to {
        out.push_str("<w:RelatesTo>");
        escape(relates, out);
        out.push_str("</w:RelatesTo>");
    }
    let _ = write!(out, "<w:To>{to}</w:To><w:Action>{ACTION_BASE}/{action}</w:Action>");
    let _ = write!(
        out,
        r#"<d:AppSequence InstanceId="{}" MessageNumber="{}"/></e:Header><e:Body>"#,
        seq.instance_id, seq.message_number
    );
}

fn close(out: &mut String) {
    out.push_str("</e:Body></e:Envelope>");
}

/// The children every match-shaped element carries, in the order the schema
/// fixes: endpoint, types, scopes, addresses, metadata version.
fn device(out: &mut String, advert: &Advert<'_>) {
    out.push_str("<w:EndpointReference><w:Address>");
    escape(advert.endpoint, out);
    out.push_str("</w:Address></w:EndpointReference>");
    list(out, "Types", advert.types.iter().map(DeviceType::text));
    list(out, "Scopes", advert.scopes.iter().cloned());
    list(out, "XAddrs", advert.xaddrs.iter().cloned());
    let _ = write!(out, "<d:MetadataVersion>{}</d:MetadataVersion>", advert.metadata_version);
}

fn list(out: &mut String, tag: &str, items: impl Iterator<Item = String>) {
    let _ = write!(out, "<d:{tag}>");
    for (i, item) in items.enumerate() {
        if i > 0 {
            out.push(' ');
        }
        escape(&item, out);
    }
    let _ = write!(out, "</d:{tag}>");
}

/// A `Hello`: the device joining the network, or its metadata changing.
pub fn build_hello(message_id: &str, seq: AppSequence, advert: &Advert<'_>) -> Vec<u8> {
    let mut out = String::with_capacity(1024);
    open(&mut out, message_id, None, DISCOVERY_TO, "Hello", seq);
    out.push_str("<d:Hello>");
    device(&mut out, advert);
    out.push_str("</d:Hello>");
    close(&mut out);
    out.into_bytes()
}

/// A `Bye`: the device leaving. Only the endpoint is required; the version
/// is repeated so a client that keeps one entry per endpoint orders it.
pub fn build_bye(message_id: &str, seq: AppSequence, endpoint: &str, metadata_version: u32) -> Vec<u8> {
    let mut out = String::with_capacity(512);
    open(&mut out, message_id, None, DISCOVERY_TO, "Bye", seq);
    out.push_str("<d:Bye><w:EndpointReference><w:Address>");
    escape(endpoint, &mut out);
    let _ = write!(
        out,
        "</w:Address></w:EndpointReference><d:MetadataVersion>{metadata_version}</d:MetadataVersion></d:Bye>"
    );
    close(&mut out);
    out.into_bytes()
}

/// The unicast answer to a `Probe`: one `ProbeMatch` per matching device.
pub fn build_probe_matches(
    message_id: &str,
    relates_to: Option<&str>,
    seq: AppSequence,
    adverts: &[Advert<'_>],
) -> Vec<u8> {
    let mut out = String::with_capacity(1024);
    open(&mut out, message_id, relates_to, ANONYMOUS, "ProbeMatches", seq);
    out.push_str("<d:ProbeMatches>");
    for advert in adverts {
        out.push_str("<d:ProbeMatch>");
        device(&mut out, advert);
        out.push_str("</d:ProbeMatch>");
    }
    out.push_str("</d:ProbeMatches>");
    close(&mut out);
    out.into_bytes()
}

/// The unicast answer to a `Resolve`: one `ResolveMatch`.
pub fn build_resolve_matches(
    message_id: &str,
    relates_to: Option<&str>,
    seq: AppSequence,
    advert: &Advert<'_>,
) -> Vec<u8> {
    let mut out = String::with_capacity(1024);
    open(&mut out, message_id, relates_to, ANONYMOUS, "ResolveMatches", seq);
    out.push_str("<d:ResolveMatches><d:ResolveMatch>");
    device(&mut out, advert);
    out.push_str("</d:ResolveMatch></d:ResolveMatches>");
    close(&mut out);
    out.into_bytes()
}

#[cfg(test)]
#[path = "announce_tests.rs"]
mod tests;
