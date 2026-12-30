#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use crate::match_rules::MatchRule;
use crate::writer::ns;

fn qn(ns: &str, local: &str) -> QName {
    QName::new(ns, local)
}

fn parse(text: &str) -> Datagram {
    Datagram::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn target() -> Target {
    Target {
        endpoint: "urn:uuid:9f0c1d2e-3a4b-4c5d-8e6f-7a8b9c0d1e2f".into(),
        types: vec![qn(NS_DN, "NetworkVideoTransmitter"), qn(ns::TDS, "Device")],
        scopes: vec![
            "onvif://www.onvif.org/name/Front%20Door".into(),
            "onvif://www.onvif.org/hardware/IPC-1".into(),
            "onvif://www.onvif.org/Profile/S".into(),
        ],
        xaddrs: vec![
            "http://192.168.1.50/onvif/device_service".into(),
            "https://192.168.1.50/onvif/device_service".into(),
        ],
        metadata_version: 3,
    }
}

fn seq(n: u32) -> AppSequence {
    AppSequence { instance_id: 1_700_000_000, sequence_id: None, message_number: n }
}

/// What a Hikvision camera answers: SOAP 1.2, its own prefixes, `dn` on the envelope.
const HIKVISION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://www.w3.org/2003/05/soap-envelope" xmlns:SOAP-ENC="http://www.w3.org/2003/05/soap-encoding" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:wsa="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:wsdd="http://schemas.xmlsoap.org/ws/2005/04/discovery" xmlns:chan="http://schemas.microsoft.com/ws/2005/02/duplex" xmlns:wsa5="http://www.w3.org/2005/08/addressing" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:tds="http://www.onvif.org/ver10/device/wsdl" xmlns:dn="http://www.onvif.org/ver10/network/wsdl"><SOAP-ENV:Header><wsa:MessageID>uuid:cfbc9a64-98c4-4a8a-a6d0-9e0a1b2c3d4e</wsa:MessageID><wsa:RelatesTo>uuid:3d1c8f5a-1111-4222-8333-444455556666</wsa:RelatesTo><wsa:To SOAP-ENV:mustUnderstand="true">http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous</wsa:To><wsa:Action SOAP-ENV:mustUnderstand="true">http://schemas.xmlsoap.org/ws/2005/04/discovery/ProbeMatches</wsa:Action><wsdd:AppSequence InstanceId="1667000000" MessageNumber="12"></wsdd:AppSequence></SOAP-ENV:Header><SOAP-ENV:Body><wsdd:ProbeMatches><wsdd:ProbeMatch><wsa:EndpointReference><wsa:Address>urn:uuid:2419d68a-2dd2-21b2-a205-c056e3aabbcc</wsa:Address></wsa:EndpointReference><wsdd:Types>dn:NetworkVideoTransmitter tds:Device</wsdd:Types><wsdd:Scopes>onvif://www.onvif.org/type/video_encoder onvif://www.onvif.org/location/country/china onvif://www.onvif.org/name/DS-2CD2143G0-I onvif://www.onvif.org/hardware/DS-2CD2143G0-I onvif://www.onvif.org/Profile/Streaming onvif://www.onvif.org/Profile/S</wsdd:Scopes><wsdd:XAddrs>http://192.168.1.64/onvif/device_service</wsdd:XAddrs><wsdd:MetadataVersion>10</wsdd:MetadataVersion></wsdd:ProbeMatch></wsdd:ProbeMatches></SOAP-ENV:Body></SOAP-ENV:Envelope>"#;

#[test]
fn a_hikvision_answer_is_read() {
    let d = parse(HIKVISION);
    assert_eq!((d.soap, d.dialect), (soap::Version::V12, Dialect::V10));
    assert_eq!(d.header.relates_to.as_deref(), Some("uuid:3d1c8f5a-1111-4222-8333-444455556666"));
    assert_eq!(
        d.header.app_sequence,
        Some(AppSequence { instance_id: 1_667_000_000, sequence_id: None, message_number: 12 })
    );
    assert!(d.header.action.as_deref().is_some_and(|a| a.ends_with("/ProbeMatches")));
    let Message::ProbeMatches(m) = &d.message else { panic!("{:?}", d.message) };
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].endpoint, "urn:uuid:2419d68a-2dd2-21b2-a205-c056e3aabbcc");
    assert_eq!(m[0].types, [qn(NS_DN, "NetworkVideoTransmitter"), qn(ns::TDS, "Device")]);
    assert_eq!(m[0].scopes.len(), 6);
    assert_eq!(m[0].xaddrs, ["http://192.168.1.64/onvif/device_service"]);
    assert_eq!(m[0].metadata_version, 10);
    assert!(!d.truncated);
}

#[test]
fn a_camera_listing_two_addresses_keeps_both() {
    let text = HIKVISION.replace(
        "<wsdd:XAddrs>http://192.168.1.64/onvif/device_service</wsdd:XAddrs>",
        "<wsdd:XAddrs>http://192.168.1.64/onvif/device_service\n  http://[fe80::c256:e3ff:feaa:bbcc%25eth0]:80/onvif/device_service https://192.168.1.64:443/onvif/device_service</wsdd:XAddrs>",
    );
    let Message::ProbeMatches(m) = parse(&text).message else { panic!() };
    assert_eq!(m[0].xaddrs.len(), 3);
    assert!(m[0].xaddrs[1].contains("%25eth0"));
}

#[test]
fn types_without_a_declaration_fall_back_to_onvif_prefixes() {
    let text = HIKVISION.replace(" xmlns:dn=\"http://www.onvif.org/ver10/network/wsdl\"", "");
    let Message::ProbeMatches(m) = parse(&text).message else { panic!() };
    assert_eq!(m[0].types, [qn(NS_DN, "NetworkVideoTransmitter"), qn(ns::TDS, "Device")]);
    // An unknown prefix nobody declared keeps its local name, no namespace.
    let text = HIKVISION.replace("dn:NetworkVideoTransmitter tds:Device", "zz:Thing Bare");
    let Message::ProbeMatches(m) = parse(&text).message else { panic!() };
    assert_eq!(m[0].types, [QName::local("Thing"), QName::local("Bare")]);
}

#[test]
fn types_are_resolved_against_the_closest_declaration() {
    let text = HIKVISION.replace(
        "<wsdd:Types>dn:NetworkVideoTransmitter",
        "<wsdd:Types xmlns:dn=\"urn:other\">dn:NetworkVideoTransmitter",
    );
    let Message::ProbeMatches(m) = parse(&text).message else { panic!() };
    assert_eq!(m[0].types[0], qn("urn:other", "NetworkVideoTransmitter"));
}

#[test]
fn the_default_namespace_and_the_other_dialect_and_soap_version_are_read() {
    let text = r#"<e:Envelope xmlns:e="http://schemas.xmlsoap.org/soap/envelope/" xmlns:w="http://www.w3.org/2005/08/addressing" xmlns:d="urn:docs-oasis-open-org:ws-dd:ns:discovery:2009:01"><e:Header><w:MessageID>urn:uuid:1</w:MessageID></e:Header><e:Body><d:Hello><w:EndpointReference><w:Address>urn:uuid:2</w:Address></w:EndpointReference><d:Types xmlns="http://www.onvif.org/ver10/device/wsdl">Device</d:Types><d:MetadataVersion>1</d:MetadataVersion></d:Hello></e:Body></e:Envelope>"#;
    let d = parse(text);
    assert_eq!((d.soap, d.dialect), (soap::Version::V11, Dialect::V11));
    let Message::Hello(t) = d.message else { panic!() };
    assert_eq!(t.types, [qn(ns::TDS, "Device")]);
    assert!(t.xaddrs.is_empty() && t.scopes.is_empty());
}

#[test]
fn a_probe_with_a_match_rule_is_read() {
    let text = format!(
        r#"<s:Envelope xmlns:s="{}" xmlns:a="{}" xmlns:d="{}" xmlns:dn="{NS_DN}"><s:Header><a:Action>x</a:Action><a:MessageID>urn:uuid:7</a:MessageID></s:Header><s:Body><d:Probe><d:Types>dn:NetworkVideoTransmitter</d:Types><d:Scopes MatchBy="http://schemas.xmlsoap.org/ws/2005/04/discovery/strcmp0">onvif://www.onvif.org/name/x onvif://www.onvif.org/name/y</d:Scopes></d:Probe></s:Body></s:Envelope>"#,
        ns::SOAP12,
        Dialect::V10.wsa_ns(),
        Dialect::V10.ns()
    );
    let Message::Probe(p) = parse(&text).message else { panic!() };
    assert_eq!(p.match_by, MatchRule::Strcmp0);
    assert_eq!(p.scopes.len(), 2);
    assert_eq!(p.types, [qn(NS_DN, "NetworkVideoTransmitter")]);
}

#[test]
fn go2rtcs_probe_is_read_as_an_empty_search() {
    // The exact message go2rtc 1.9.15 sends (empty Types and Scopes).
    let text = "<?xml version=\"1.0\" ?>\n<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\">\n\t<s:Header xmlns:a=\"http://schemas.xmlsoap.org/ws/2004/08/addressing\">\n\t\t<a:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action>\n\t\t<a:MessageID>urn:uuid:0f0e1d2c-0000-4000-8000-000000000001</a:MessageID>\n\t\t<a:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To>\n\t</s:Header>\n\t<s:Body>\n\t\t<d:Probe xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\">\n\t\t\t<d:Types />\n\t\t\t<d:Scopes />\n\t\t</d:Probe>\n\t</s:Body>\n</s:Envelope>";
    let d = parse(text);
    assert_eq!(d.message, Message::Probe(Probe::default()));
    assert_eq!(d.header.to.as_deref(), Some("urn:schemas-xmlsoap-org:ws:2005:04:discovery"));
}

#[test]
fn every_message_builds_and_reads_back() {
    let t = target();
    let probe = Probe {
        types: vec![qn(NS_DN, "NetworkVideoTransmitter"), qn("urn:vendor:x", "Thing"), QName::local("Bare")],
        scopes: vec!["onvif://www.onvif.org/type/video_encoder".into()],
        match_by: MatchRule::Ldap,
    };
    for dialect in [Dialect::V10, Dialect::V11] {
        let request = Datagram::probe(dialect, uuid_urn([7; 16]), probe.clone());
        let messages = [
            request.clone(),
            Datagram::hello(dialect, uuid_urn([1; 16]), seq(1), t.clone()),
            Datagram::bye(
                dialect,
                uuid_urn([2; 16]),
                seq(2),
                Target { endpoint: t.endpoint.clone(), ..Target::default() },
            ),
            Datagram::resolve(dialect, uuid_urn([3; 16]), t.endpoint.clone()),
            Datagram::probe_matches(&request, uuid_urn([4; 16]), seq(3), vec![t.clone(), Target::default()]),
            Datagram::resolve_matches(&request, uuid_urn([5; 16]), seq(4), Some(t.clone())),
            Datagram::resolve_matches(&request, uuid_urn([6; 16]), seq(5), None),
        ];
        for mut m in messages {
            for soap in [soap::Version::V11, soap::Version::V12] {
                m.soap = soap;
                let text = m.build();
                let mut back = parse(&text);
                assert_eq!(back.header.action, Some(dialect.action(m.message.kind())));
                back.header.action = None;
                assert_eq!(back, m, "{text}");
            }
        }
    }
}

#[test]
fn a_reply_relates_to_the_probe_and_goes_to_the_anonymous_address() {
    let request = Datagram::probe(Dialect::V10, uuid_urn([9; 16]), Probe::default());
    let reply = Datagram::probe_matches(&request, uuid_urn([8; 16]), seq(1), vec![target()]);
    assert_eq!(reply.header.relates_to, request.header.message_id);
    assert_eq!(reply.header.to.as_deref(), Some("http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous"));
    assert!(reply.build().contains("<a:RelatesTo>urn:uuid:"));
}

#[test]
fn the_sequence_id_is_kept() {
    let s = AppSequence { instance_id: 5, sequence_id: Some("urn:uuid:abc".into()), message_number: 9 };
    let m = Datagram::hello(Dialect::V10, uuid_urn([1; 16]), s.clone(), target());
    assert_eq!(parse(&m.build()).header.app_sequence, Some(s));
}

#[test]
fn a_broken_sequence_is_dropped_not_an_error() {
    let text = HIKVISION.replace("InstanceId=\"1667000000\"", "InstanceId=\"abc\"");
    assert_eq!(parse(&text).header.app_sequence, None);
}

#[test]
fn limits_drop_and_flag() {
    let many: String = (0..40).map(|i| format!("http://10.0.0.{i}/onvif/device_service ")).collect();
    let text = HIKVISION.replace("http://192.168.1.64/onvif/device_service", &many);
    let d = parse(&text);
    let Message::ProbeMatches(m) = &d.message else { panic!() };
    assert_eq!(m[0].xaddrs.len(), MAX_XADDRS);
    assert!(d.truncated);

    let long = format!("http://10.0.0.1/{}", "a".repeat(MAX_ITEM));
    let text = HIKVISION.replace("http://192.168.1.64/onvif/device_service", &format!("{long} http://10.0.0.2/x"));
    let d = parse(&text);
    let Message::ProbeMatches(m) = &d.message else { panic!() };
    assert_eq!(m[0].xaddrs, ["http://10.0.0.2/x"]);
    assert!(d.truncated);

    let scopes: String = (0..200).map(|i| format!("onvif://www.onvif.org/type/t{i} ")).collect();
    let text = HIKVISION.replace("onvif://www.onvif.org/type/video_encoder", &scopes);
    let Message::ProbeMatches(m) = parse(&text).message else { panic!() };
    assert_eq!(m[0].scopes.len(), MAX_SCOPES);
}

#[test]
fn a_datagram_over_64_kib_is_refused() {
    let big = vec![b' '; MAX_DATAGRAM + 1];
    assert_eq!(Datagram::parse(&big), Err(Error::TooLarge(MAX_DATAGRAM + 1)));
}

#[test]
fn what_is_not_discovery_is_refused_with_a_reason() {
    assert!(matches!(Datagram::parse(b"hello"), Err(Error::Xml(_))));
    assert!(matches!(Datagram::parse(b"<a/>"), Err(Error::NotAnEnvelope)));
    let other = format!("<s:Envelope xmlns:s=\"{}\"><s:Body><x/></s:Body></s:Envelope>", ns::SOAP12);
    assert!(matches!(Datagram::parse(other.as_bytes()), Err(Error::NotDiscovery)));
    let empty = format!("<s:Envelope xmlns:s=\"{}\"><s:Body/></s:Envelope>", ns::SOAP12);
    assert!(matches!(Datagram::parse(empty.as_bytes()), Err(Error::NotDiscovery)));
    let doctype = "<!DOCTYPE a [<!ENTITY x \"y\">]><a/>";
    assert!(matches!(Datagram::parse(doctype.as_bytes()), Err(Error::Xml(_))));
    let no_address = format!(
        "<s:Envelope xmlns:s=\"{}\" xmlns:d=\"{}\"><s:Body><d:Resolve/></s:Body></s:Envelope>",
        ns::SOAP12,
        Dialect::V10.ns()
    );
    assert!(matches!(Datagram::parse(no_address.as_bytes()), Err(Error::Value(_))));
}

#[test]
fn a_uuid_urn_has_the_version_and_variant_bits() {
    assert_eq!(uuid_urn([0xff; 16]), "urn:uuid:ffffffff-ffff-4fff-bfff-ffffffffffff");
    assert_eq!(uuid_urn([0; 16]), "urn:uuid:00000000-0000-4000-8000-000000000000");
}

#[test]
fn text_with_markup_characters_is_escaped_both_ways() {
    let mut t = target();
    t.scopes = vec!["onvif://www.onvif.org/name/a&b%3Cc".into()];
    t.xaddrs = vec!["http://10.0.0.1/x?a=1&b=2".into()];
    let m = Datagram::hello(Dialect::V10, uuid_urn([1; 16]), seq(1), t.clone());
    let Message::Hello(back) = parse(&m.build()).message else { panic!() };
    assert_eq!(back, t);
}
