#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::message::build_probe;

fn probe_of(wire: &[u8]) -> ProbeRequest {
    match parse_request(wire) {
        Request::Probe(p) => p,
        other => panic!("not a probe: {other:?}"),
    }
}

#[test]
fn the_probe_our_own_client_writes_is_read_back() {
    let wire = build_probe(
        "urn:uuid:abc",
        &["dn:NetworkVideoTransmitter", "tds:Device"],
        &["onvif://www.onvif.org/type/video_encoder"],
    );
    let p = probe_of(&wire);
    assert_eq!(p.message_id.as_deref(), Some("urn:uuid:abc"));
    assert_eq!(p.types.len(), 2);
    assert_eq!(p.types[0].local, "NetworkVideoTransmitter");
    assert_eq!(p.types[0].namespace.as_deref(), Some("http://www.onvif.org/ver10/network/wsdl"));
    assert_eq!(p.types[1].namespace.as_deref(), Some("http://www.onvif.org/ver10/device/wsdl"));
    assert_eq!(p.scopes, ["onvif://www.onvif.org/type/video_encoder"]);
    assert_eq!(p.match_by, MATCH_RFC3986);
}

#[test]
fn go2rtcs_probe_with_no_types_and_no_scopes_asks_for_everything() {
    let wire = br#"<?xml version="1.0" encoding="UTF-8"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:a="http://schemas.xmlsoap.org/ws/2004/08/addressing"><s:Header><a:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action><a:MessageID>urn:uuid:1</a:MessageID><a:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To></s:Header><s:Body><Probe xmlns="http://schemas.xmlsoap.org/ws/2005/04/discovery"/></s:Body></s:Envelope>"#;
    let p = probe_of(wire);
    assert!(p.types.is_empty());
    assert!(p.scopes.is_empty());
}

#[test]
fn a_prefix_is_resolved_against_the_declaration_in_scope_not_its_spelling() {
    let wire = br#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope"><e:Body><d:Probe xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery" xmlns:x="http://www.onvif.org/ver10/network/wsdl"><d:Types>x:NetworkVideoTransmitter y:Other</d:Types></d:Probe></e:Body></e:Envelope>"#;
    let p = probe_of(wire);
    assert_eq!(p.types[0].namespace.as_deref(), Some("http://www.onvif.org/ver10/network/wsdl"));
    assert_eq!(p.types[1].namespace, None, "an undeclared prefix names no namespace");
}

#[test]
fn matchby_is_read_from_the_scopes_element() {
    let wire = br#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope"><e:Body><d:Probe xmlns:d="x"><d:Scopes MatchBy="http://schemas.xmlsoap.org/ws/2005/04/discovery/strcmp0">onvif://a</d:Scopes></d:Probe></e:Body></e:Envelope>"#;
    let p = probe_of(wire);
    assert_eq!(p.match_by, MATCH_STRCMP0);
    assert_eq!(p.scopes, ["onvif://a"]);
}

#[test]
fn a_types_element_outside_the_probe_is_not_its_types() {
    let wire =
        br#"<e:Envelope xmlns:e="a"><e:Body><d:Probe xmlns:d="x"/><d:Types>d:Late</d:Types></e:Body></e:Envelope>"#;
    assert!(probe_of(wire).types.is_empty());
}

#[test]
fn a_resolve_names_its_endpoint() {
    let wire = br#"<e:Envelope xmlns:e="a" xmlns:w="b" xmlns:d="c"><e:Header><w:MessageID>urn:uuid:9</w:MessageID></e:Header><e:Body><d:Resolve><w:EndpointReference><w:Address>urn:uuid:dev</w:Address></w:EndpointReference></d:Resolve></e:Body></e:Envelope>"#;
    match parse_request(wire) {
        Request::Resolve(r) => {
            assert_eq!(r.endpoint, "urn:uuid:dev");
            assert_eq!(r.message_id.as_deref(), Some("urn:uuid:9"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_resolve_with_no_endpoint_is_ignored() {
    assert_eq!(parse_request(b"<e:Envelope><e:Body><d:Resolve/></e:Body></e:Envelope>"), Request::Ignored);
}

#[test]
fn another_devices_hello_or_matches_and_garbage_are_ignored() {
    assert_eq!(
        parse_request(b"<e:Envelope><e:Body><d:Hello><d:Types>x</d:Types></d:Hello></e:Body></e:Envelope>"),
        Request::Ignored
    );
    assert_eq!(parse_request(b"<e:Envelope><e:Body><d:ProbeMatches/></e:Body></e:Envelope>"), Request::Ignored);
    assert_eq!(parse_request(&[0xff, 0xfe, 0x00]), Request::Ignored);
    assert_eq!(parse_request(b""), Request::Ignored);
}

#[test]
fn a_request_over_the_bound_is_ignored_unread() {
    let mut wire = b"<d:Probe/>".to_vec();
    wire.resize(MAX_REQUEST + 1, b' ');
    assert_eq!(parse_request(&wire), Request::Ignored);
}

#[test]
fn a_probe_listing_more_types_than_the_bound_keeps_the_bound() {
    let many = (0..100).map(|i| format!("dn:T{i}")).collect::<Vec<_>>().join(" ");
    let wire = format!(
        r#"<e:Envelope xmlns:e="a" xmlns:dn="n"><e:Body><d:Probe xmlns:d="x"><d:Types>{many}</d:Types></d:Probe></e:Body></e:Envelope>"#
    );
    assert_eq!(probe_of(wire.as_bytes()).types.len(), MAX_TOKENS);
}
