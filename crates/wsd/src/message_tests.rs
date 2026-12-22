#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

#[test]
fn a_probe_names_its_message_id_and_the_discovery_action() {
    let wire = build_probe(
        "urn:uuid:abc",
        &["dn:NetworkVideoTransmitter", "tds:Device"],
        &["onvif://www.onvif.org/type/video_encoder"],
    );
    let text = String::from_utf8(wire).unwrap();
    assert!(text.contains("<w:MessageID>urn:uuid:abc</w:MessageID>"));
    assert!(text.contains("http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe"));
    assert!(text.contains("<d:Types>dn:NetworkVideoTransmitter tds:Device</d:Types>"));
    assert!(text.contains("<d:Scopes>onvif://www.onvif.org/type/video_encoder</d:Scopes>"));
}

#[test]
fn a_probe_with_no_types_or_scopes_omits_both_elements() {
    let wire = build_probe("urn:uuid:abc", &[], &[]);
    let text = String::from_utf8(wire).unwrap();
    assert!(!text.contains("<d:Types>"));
    assert!(!text.contains("<d:Scopes>"));
    assert!(text.contains("<d:Probe></d:Probe>"));
}

#[test]
fn random_message_ids_are_unique_and_rfc4122_shaped() {
    let a = random_message_id();
    let b = random_message_id();
    assert_ne!(a, b);
    assert!(a.starts_with("urn:uuid:"));
    let uuid = a.strip_prefix("urn:uuid:").unwrap();
    let parts: Vec<&str> = uuid.split('-').collect();
    assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), vec![8, 4, 4, 4, 12]);
    assert_eq!(parts.get(2).unwrap().chars().next(), Some('4'));
}

fn probe_matches_envelope(relates_to: &str, matches_xml: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery">
        <e:Header><w:RelatesTo>{relates_to}</w:RelatesTo></e:Header>
        <e:Body><d:ProbeMatches>{matches_xml}</d:ProbeMatches></e:Body></e:Envelope>"#
    )
    .into_bytes()
}

fn one_match(xaddrs: &str) -> String {
    format!(
        r#"<d:ProbeMatch>
            <w:EndpointReference><w:Address>urn:uuid:cam-1</w:Address></w:EndpointReference>
            <d:Types>dn:NetworkVideoTransmitter tds:Device</d:Types>
            <d:Scopes>onvif://www.onvif.org/name/Cam1 onvif://www.onvif.org/hardware/CamModel</d:Scopes>
            <d:XAddrs>{xaddrs}</d:XAddrs>
            <d:MetadataVersion>3</d:MetadataVersion>
        </d:ProbeMatch>"#
    )
}

#[test]
fn a_probe_matches_envelope_is_read_back_whole() {
    let wire = probe_matches_envelope("urn:uuid:our-probe", &one_match("http://192.168.1.10/onvif/device_service"));
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.relates_to, Some("urn:uuid:our-probe".to_string()));
    assert_eq!(parsed.matches.len(), 1);
    let m = &parsed.matches[0];
    assert_eq!(m.endpoint, Some("urn:uuid:cam-1".to_string()));
    assert_eq!(m.types, vec!["dn:NetworkVideoTransmitter", "tds:Device"]);
    assert_eq!(m.scopes.len(), 2);
    assert_eq!(m.xaddrs, vec!["http://192.168.1.10/onvif/device_service"]);
    assert_eq!(m.metadata_version, Some(3));
}

#[test]
fn every_xaddr_of_a_two_address_camera_is_kept() {
    // go2rtc's DiscoveryStreamingDevices keeps the whole XAddrs string as
    // one URL and breaks on a two-address camera: oxrtc does not.
    let wire = probe_matches_envelope(
        "urn:uuid:p",
        &one_match("http://192.168.1.10/onvif/device_service http://[fe80::1]/onvif/device_service"),
    );
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches[0].xaddrs.len(), 2);
}

#[test]
fn several_matches_in_one_envelope_are_all_read() {
    let body = format!("{}{}", one_match("http://10.0.0.1/onvif"), one_match("http://10.0.0.2/onvif"));
    let wire = probe_matches_envelope("urn:uuid:p", &body);
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches.len(), 2);
}

#[test]
fn a_hello_with_no_relates_to_is_still_read_as_a_match() {
    let wire = format!(
        r#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery">
        <e:Body><d:Hello>{}</d:Hello></e:Body></e:Envelope>"#,
        one_match("http://10.0.0.5/onvif")
    )
    .into_bytes();
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.relates_to, None);
    assert_eq!(parsed.matches.len(), 1);
    assert_eq!(parsed.matches[0].xaddrs, vec!["http://10.0.0.5/onvif"]);
}

#[test]
fn a_bye_is_flagged_and_its_endpoint_kept() {
    let wire = br#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery">
        <e:Body><d:Bye><w:EndpointReference><w:Address>urn:uuid:cam-1</w:Address></w:EndpointReference></d:Bye></e:Body></e:Envelope>"#;
    let parsed = parse_envelope(wire);
    assert!(parsed.bye);
    assert_eq!(parsed.matches[0].endpoint, Some("urn:uuid:cam-1".to_string()));
}

#[test]
fn a_self_closing_scopes_element_is_empty_not_missing() {
    let body = r#"<d:ProbeMatch><d:Scopes/><d:XAddrs>http://1.2.3.4/onvif</d:XAddrs></d:ProbeMatch>"#;
    let wire = probe_matches_envelope("urn:uuid:p", body);
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches[0].scopes, Vec::<String>::new());
    assert_eq!(parsed.matches[0].xaddrs, vec!["http://1.2.3.4/onvif"]);
}

#[test]
fn garbage_bytes_never_panic_and_read_nothing() {
    assert_eq!(parse_envelope(b""), ParsedEnvelope::default());
    assert_eq!(parse_envelope(b"<<<<<<<<<"), ParsedEnvelope::default());
    assert_eq!(parse_envelope(&[0xff, 0xfe, 0x00, 0x01]), ParsedEnvelope::default());
    assert_eq!(
        parse_envelope(b"<d:ProbeMatches><d:ProbeMatch>"),
        ParsedEnvelope { matches: vec![], ..Default::default() }
    );
}

#[test]
fn an_oversized_envelope_is_refused_without_scanning_it() {
    let huge = vec![b'x'; MAX_ENVELOPE + 1];
    assert_eq!(parse_envelope(&huge), ParsedEnvelope::default());
}

#[test]
fn more_matches_than_the_bound_are_capped() {
    let body = one_match("http://10.0.0.1/onvif").repeat(MAX_MATCHES + 10);
    let wire = probe_matches_envelope("urn:uuid:p", &body);
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches.len(), MAX_MATCHES);
}

#[test]
fn an_entity_in_a_scope_is_unescaped() {
    let body = r#"<d:ProbeMatch><d:Scopes>onvif://name/Caf&amp;%20B&amp;B &lt;x&gt;</d:Scopes></d:ProbeMatch>"#;
    let wire = probe_matches_envelope("urn:uuid:p", body);
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches[0].scopes, vec!["onvif://name/Caf&%20B&B", "<x>"]);
}

#[test]
fn a_match_hidden_only_inside_a_sibling_tag_name_is_not_confused_with_it() {
    // "XAddrsFoo" must not be read as "XAddrs".
    let body = r#"<d:ProbeMatch><d:XAddrsFoo>http://wrong</d:XAddrsFoo><d:XAddrs>http://right/onvif</d:XAddrs></d:ProbeMatch>"#;
    let wire = probe_matches_envelope("urn:uuid:p", body);
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches[0].xaddrs, vec!["http://right/onvif"]);
}

#[test]
fn a_probe_declares_every_prefix_a_type_can_use() {
    let wire =
        String::from_utf8(build_probe("urn:uuid:m", &["dn:NetworkVideoTransmitter", "tds:Device"], &[])).unwrap();
    assert!(wire.contains("xmlns:dn=\"http://www.onvif.org/ver10/network/wsdl\""));
    assert!(wire.contains("xmlns:tds=\"http://www.onvif.org/ver10/device/wsdl\""));
}
