#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::request::{MATCH_STRCMP0, MATCH_UUID, QName};

fn asking(scopes: &[&str], match_by: &str) -> ProbeRequest {
    ProbeRequest {
        message_id: None,
        types: Vec::new(),
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        match_by: match_by.to_owned(),
    }
}

fn device_scopes() -> Vec<String> {
    [
        "onvif://www.onvif.org/type/video_encoder",
        "onvif://www.onvif.org/type/Network_Video_Transmitter",
        "onvif://www.onvif.org/Profile/Streaming",
        "onvif://www.onvif.org/name/Front%20door",
        "onvif://www.onvif.org/hardware/oxrtc",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

fn qn(ns: &str, local: &str) -> QName {
    QName { namespace: Some(ns.to_owned()), local: local.to_owned() }
}

#[test]
fn an_empty_probe_matches_every_device() {
    let p = asking(&[], MATCH_RFC3986);
    assert!(probe_matches(&p, &[DeviceType::network("NetworkVideoTransmitter")], &device_scopes()));
    assert!(probe_matches(&p, &[], &[]));
}

#[test]
fn the_onvif_types_match_by_namespace() {
    let device = [DeviceType::network("NetworkVideoTransmitter"), DeviceType::device("Device")];
    assert!(types_match(&[qn("http://www.onvif.org/ver10/network/wsdl", "NetworkVideoTransmitter")], &device));
    assert!(types_match(&[qn("http://www.onvif.org/ver10/device/wsdl", "Device")], &device));
    assert!(!types_match(&[qn("http://www.onvif.org/ver10/network/wsdl", "Device")], &device));
    assert!(!types_match(&[qn("http://example.com/other", "NetworkVideoTransmitter")], &device));
    assert!(!types_match(&[QName { namespace: None, local: "NetworkVideoTransmitter".into() }], &device));
}

#[test]
fn every_asked_type_must_be_there() {
    let device = [DeviceType::network("NetworkVideoTransmitter")];
    let both = [
        qn("http://www.onvif.org/ver10/network/wsdl", "NetworkVideoTransmitter"),
        qn("http://www.onvif.org/ver10/device/wsdl", "Device"),
    ];
    assert!(!types_match(&both, &device));
}

#[test]
fn a_scope_matches_by_path_segment_prefix() {
    let scopes = device_scopes();
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/type"], MATCH_RFC3986), &scopes));
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/Profile/Streaming"], MATCH_RFC3986), &scopes));
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/type/video_encoder/"], MATCH_RFC3986), &scopes));
    assert!(
        !scopes_match(&asking(&["onvif://www.onvif.org/type/video"], MATCH_RFC3986), &scopes),
        "a prefix of a segment is no match"
    );
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/Profile/G"], MATCH_RFC3986), &scopes));
}

#[test]
fn scheme_and_authority_ignore_case_but_the_path_does_not() {
    let scopes = device_scopes();
    assert!(scopes_match(&asking(&["ONVIF://WWW.ONVIF.ORG/type"], MATCH_RFC3986), &scopes));
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/TYPE"], MATCH_RFC3986), &scopes));
}

#[test]
fn percent_escapes_and_dot_segments_are_normalised() {
    let scopes = device_scopes();
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/name/Front%20door"], MATCH_RFC3986), &scopes));
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/%6eame/Front%20door"], MATCH_RFC3986), &scopes));
    assert!(scopes_match(
        &asking(&["onvif://www.onvif.org/name/Front%20door"], MATCH_RFC3986),
        &["onvif://www.onvif.org/name/Front%20door".to_owned()]
    ));
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/foo/../type"], MATCH_RFC3986), &scopes));
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/name/Front%20Door"], MATCH_RFC3986), &scopes));
}

#[test]
fn every_asked_scope_must_match() {
    let scopes = device_scopes();
    assert!(scopes_match(
        &asking(&["onvif://www.onvif.org/type", "onvif://www.onvif.org/hardware"], MATCH_RFC3986),
        &scopes
    ));
    assert!(!scopes_match(
        &asking(&["onvif://www.onvif.org/type", "onvif://www.onvif.org/location"], MATCH_RFC3986),
        &scopes
    ));
}

#[test]
fn a_scope_that_is_not_a_uri_matches_nothing() {
    assert!(!scopes_match(&asking(&["no scheme"], MATCH_RFC3986), &device_scopes()));
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/type"], MATCH_RFC3986), &["garbage".to_owned()]));
}

#[test]
fn strcmp0_and_uuid_compare_whole_strings() {
    let scopes = device_scopes();
    assert!(scopes_match(&asking(&["onvif://www.onvif.org/Profile/Streaming"], MATCH_STRCMP0), &scopes));
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/profile/streaming"], MATCH_STRCMP0), &scopes));
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/Profile"], MATCH_STRCMP0), &scopes));
    let ids = ["urn:uuid:ABC".to_owned()];
    assert!(scopes_match(&asking(&["urn:uuid:abc"], MATCH_UUID), &ids));
}

#[test]
fn an_unknown_or_out_of_band_rule_matches_nothing() {
    let scopes = device_scopes();
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/type"], MATCH_NONE), &scopes));
    assert!(!scopes_match(&asking(&["onvif://www.onvif.org/type"], "urn:made:up"), &scopes));
}

#[test]
fn a_device_type_parses_only_the_two_prefixes_the_answers_declare() {
    assert_eq!(DeviceType::parse("dn:NetworkVideoTransmitter").unwrap().text(), "dn:NetworkVideoTransmitter");
    assert_eq!(DeviceType::parse("tds:Device").unwrap().text(), "tds:Device");
    assert!(DeviceType::parse("xx:Device").is_none());
    assert!(DeviceType::parse("dn:").is_none());
    assert!(DeviceType::parse("dn:a b").is_none());
    assert!(DeviceType::parse("Device").is_none());
}
