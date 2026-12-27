#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::message::parse_envelope;

const SEQ: AppSequence = AppSequence { instance_id: 1_765_000_000, message_number: 7 };

fn types() -> Vec<DeviceType> {
    vec![DeviceType::network("NetworkVideoTransmitter"), DeviceType::device("Device")]
}

fn scopes() -> Vec<String> {
    vec!["onvif://www.onvif.org/type/video_encoder".into(), "onvif://www.onvif.org/name/Front%20door".into()]
}

fn xaddrs() -> Vec<String> {
    vec!["http://192.168.1.10:8080/onvif/device_service".into()]
}

fn advert<'a>(t: &'a [DeviceType], s: &'a [String], x: &'a [String]) -> Advert<'a> {
    Advert {
        endpoint: "urn:uuid:11111111-2222-4333-8444-555555555555",
        types: t,
        scopes: s,
        xaddrs: x,
        metadata_version: 3,
    }
}

#[test]
fn a_hello_is_read_back_by_the_clients_reader() {
    let (t, s, x) = (types(), scopes(), xaddrs());
    let wire = build_hello("urn:uuid:m1", SEQ, &advert(&t, &s, &x));
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches.len(), 1);
    let m = &parsed.matches[0];
    assert_eq!(m.endpoint.as_deref(), Some("urn:uuid:11111111-2222-4333-8444-555555555555"));
    assert_eq!(m.types, ["dn:NetworkVideoTransmitter", "tds:Device"]);
    assert_eq!(m.scopes, scopes());
    assert_eq!(m.xaddrs, xaddrs());
    assert_eq!(m.metadata_version, Some(3));
    let text = String::from_utf8(wire).unwrap();
    assert!(text.contains("<w:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Hello</w:Action>"));
    assert!(text.contains(r#"<d:AppSequence InstanceId="1765000000" MessageNumber="7"/>"#));
}

#[test]
fn probe_matches_repeat_the_probes_message_id_in_relates_to() {
    let (t, s, x) = (types(), scopes(), xaddrs());
    let wire = build_probe_matches("urn:uuid:m2", Some("urn:uuid:probe"), SEQ, &[advert(&t, &s, &x)]);
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.relates_to.as_deref(), Some("urn:uuid:probe"));
    assert_eq!(parsed.matches.len(), 1);
    let text = String::from_utf8(wire).unwrap();
    assert!(text.contains("/discovery/ProbeMatches</w:Action>"));
    assert!(text.contains("<w:To>http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous</w:To>"));
}

#[test]
fn several_devices_make_several_probe_matches() {
    let (t, s, x) = (types(), scopes(), xaddrs());
    let a = advert(&t, &s, &x);
    let wire = build_probe_matches("urn:uuid:m", None, SEQ, &[a, a, a]);
    assert_eq!(parse_envelope(&wire).matches.len(), 3);
}

#[test]
fn a_resolve_match_carries_the_same_fields() {
    let (t, s, x) = (types(), scopes(), xaddrs());
    let wire = build_resolve_matches("urn:uuid:m", Some("urn:uuid:r"), SEQ, &advert(&t, &s, &x));
    let text = String::from_utf8(wire).unwrap();
    assert!(text.contains("<d:ResolveMatches><d:ResolveMatch>"));
    assert!(text.contains("/discovery/ResolveMatches</w:Action>"));
    assert!(text.contains("<w:RelatesTo>urn:uuid:r</w:RelatesTo>"));
    assert!(text.contains("<d:XAddrs>http://192.168.1.10:8080/onvif/device_service</d:XAddrs>"));
}

#[test]
fn a_bye_names_the_endpoint_and_is_read_as_a_bye() {
    let wire = build_bye("urn:uuid:m", SEQ, "urn:uuid:dev", 4);
    let parsed = parse_envelope(&wire);
    assert!(parsed.bye);
    assert_eq!(parsed.matches[0].endpoint.as_deref(), Some("urn:uuid:dev"));
    assert_eq!(parsed.matches[0].metadata_version, Some(4));
}

#[test]
fn what_a_peer_or_a_config_wrote_is_escaped() {
    let t = types();
    let s = vec!["onvif://x/a&b<c>".to_owned()];
    let x = vec!["http://h/\"q\"".to_owned()];
    let a = Advert { endpoint: "urn:uuid:a&b", types: &t, scopes: &s, xaddrs: &x, metadata_version: 1 };
    let wire = build_probe_matches("id<>", Some("rel&"), SEQ, &[a]);
    let text = String::from_utf8(wire.clone()).unwrap();
    assert!(!text.contains("a&b<c>"));
    assert!(text.contains("a&amp;b&lt;c&gt;"));
    assert!(text.contains("<w:RelatesTo>rel&amp;</w:RelatesTo>"));
    let parsed = parse_envelope(&wire);
    assert_eq!(parsed.matches[0].scopes, s, "unescaped back to what was written");
}

#[test]
fn an_answer_to_a_normal_probe_stays_far_below_the_4_kib_bound() {
    let (t, s, x) = (types(), scopes(), xaddrs());
    assert!(build_probe_matches("urn:uuid:m", Some("urn:uuid:p"), SEQ, &[advert(&t, &s, &x)]).len() < 2048);
}
