#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use crate::writer::ns;
use crate::wsd::NS_DN;

const NAME: &str = "onvif://www.onvif.org/name/Front%20Door";

#[test]
fn the_default_rule_is_a_segment_wise_prefix() {
    let r = MatchRule::Rfc3986;
    assert!(scope_matches(&r, "onvif://www.onvif.org", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/name", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/name/", NAME));
    assert!(scope_matches(&r, NAME, NAME));
    // A segment is whole: /Profile does not match /Profiles/S, /a/b not /a/bc.
    assert!(!scope_matches(&r, "onvif://www.onvif.org/Prof", "onvif://www.onvif.org/Profile/S"));
    assert!(!scope_matches(&r, "onvif://www.onvif.org/Profile/S/x", "onvif://www.onvif.org/Profile/S"));
    assert!(!scope_matches(&r, "onvif://www.onvif.org/name/Front", NAME));
}

#[test]
fn scheme_and_host_are_compared_without_regard_to_case_the_path_with() {
    let r = MatchRule::Rfc3986;
    assert!(scope_matches(&r, "ONVIF://WWW.ONVIF.ORG/name", NAME));
    assert!(!scope_matches(&r, "ONVIF://WWW.ONVIF.ORG/NAME", NAME));
    assert!(!scope_matches(&r, "onvif://www.onvif.org/Profile/streaming", "onvif://www.onvif.org/Profile/Streaming"));
    assert!(!scope_matches(&r, "onvif://other.org/name", NAME));
    assert!(!scope_matches(&r, "http://www.onvif.org/name", NAME));
}

#[test]
fn escapes_and_dot_segments_are_normalised() {
    let r = MatchRule::Rfc3986;
    assert!(scope_matches(&r, "onvif://www.onvif.org/%6Eame/Front%20Door", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/x/../name", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/./name", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/name/Front%2fDoor", "onvif://www.onvif.org/name/Front%2FDoor"));
    assert!(!scope_matches(&r, "onvif://www.onvif.org/name/Front%2FDoor", NAME));
    assert!(!scope_matches(&r, "onvif://www.onvif.org/name/Front%20door", NAME));
    assert!(scope_matches(&r, "onvif://www.onvif.org/name#frag", NAME));
}

#[test]
fn a_query_in_the_probe_must_equal_the_targets() {
    let r = MatchRule::Rfc3986;
    assert!(scope_matches(&r, "http://h/a?x=1", "http://h/a?x=1"));
    assert!(!scope_matches(&r, "http://h/a?x=1", "http://h/a?x=2"));
    assert!(!scope_matches(&r, "http://h/a?x=1", "http://h/a/b?x=1"));
    assert!(scope_matches(&r, "http://h/a", "http://h/a/b?x=1"));
}

#[test]
fn things_that_are_not_absolute_uris_compare_as_strings() {
    let r = MatchRule::Rfc3986;
    assert!(scope_matches(&r, "plain", "plain"));
    assert!(!scope_matches(&r, "plain", "plain/more"));
    assert!(!scope_matches(&r, "", NAME));
}

/// `urn:` is an absolute URI: its scheme folds case and its path does not (the
/// `uuid` rule is the one that ignores the case of a UUID).
#[test]
fn a_urn_is_a_uri_whose_path_keeps_its_case() {
    let r = MatchRule::Rfc3986;
    assert!(scope_matches(&r, "URN:uuid:abc", "urn:uuid:abc"));
    assert!(!scope_matches(&r, "urn:uuid:ABC", "urn:uuid:abc"));
}

#[test]
fn strcmp0_is_exact() {
    let r = MatchRule::Strcmp0;
    assert!(scope_matches(&r, NAME, NAME));
    assert!(!scope_matches(&r, "onvif://www.onvif.org/name", NAME));
    assert!(!scope_matches(&r, &NAME.to_uppercase(), NAME));
}

#[test]
fn uuid_ignores_case_and_the_urn_prefix() {
    let r = MatchRule::Uuid;
    let a = "urn:uuid:9F0C1D2E-3A4B-4C5D-8E6F-7A8B9C0D1E2F";
    assert!(scope_matches(&r, a, "urn:uuid:9f0c1d2e-3a4b-4c5d-8e6f-7a8b9c0d1e2f"));
    assert!(scope_matches(&r, a, "9f0c1d2e-3a4b-4c5d-8e6f-7a8b9c0d1e2f"));
    assert!(!scope_matches(&r, a, "urn:uuid:00000000-0000-4000-8000-000000000000"));
    assert!(!scope_matches(&r, a, "urn:uuid:00000000-0000-4000-8000-000000000001"));
    // Not UUIDs: the whole text without regard to case.
    assert!(scope_matches(&r, "Not-A-Uuid", "not-a-uuid"));
    assert!(!scope_matches(&r, "not-a-uuid", "other"));
}

#[test]
fn ldap_matches_the_name_or_an_ancestor() {
    let r = MatchRule::Ldap;
    let target = "ldap:///cn=cam1,ou=Engineering,o=Acme";
    assert!(scope_matches(&r, target, target));
    assert!(scope_matches(&r, "ldap:///ou=engineering, o=acme", target));
    assert!(scope_matches(&r, "LDAP:///o=ACME", target));
    assert!(scope_matches(&r, "ldap:///ou%3DEngineering%2Co%3DAcme", target));
    assert!(!scope_matches(&r, "ldap:///ou=Sales,o=Acme", target));
    assert!(!scope_matches(&r, "ldap://other/o=Acme", target));
    assert!(!scope_matches(&r, "http://x/o=Acme", target));
    assert!(scope_matches(&r, "plain", "PLAIN"));
    // A comma escaped in a value is not a separator.
    assert!(scope_matches(&r, "ldap:///cn=a\\,b,o=Acme", "ldap:///cn=a\\,b,o=Acme"));
}

#[test]
fn none_and_an_unknown_rule_match_nothing() {
    assert!(!scopes_match(&MatchRule::None, &["onvif://x/y"], &[NAME]));
    assert!(!scope_matches(&MatchRule::None, NAME, NAME));
    // A probe that names no scope has nothing to match, whatever the rule.
    assert!(scopes_match::<&str, _>(&MatchRule::None, &[], &[NAME]));
    let unknown = MatchRule::from_uri("urn:vendor:rule");
    assert_eq!(unknown, MatchRule::Other("urn:vendor:rule".into()));
    assert!(!unknown.is_supported());
    assert!(!scopes_match(&unknown, &[NAME], &[NAME]));
}

#[test]
fn every_probe_scope_must_match_some_target_scope() {
    let target = [NAME, "onvif://www.onvif.org/Profile/S", "onvif://www.onvif.org/type/video_encoder"];
    let r = MatchRule::Rfc3986;
    assert!(scopes_match::<&str, _>(&r, &[], &target));
    assert!(scopes_match(&r, &["onvif://www.onvif.org/Profile", "onvif://www.onvif.org/type"], &target));
    assert!(!scopes_match(&r, &["onvif://www.onvif.org/Profile", "onvif://www.onvif.org/hardware"], &target));
    assert!(!scopes_match(&r, &["onvif://www.onvif.org/name"], &[] as &[&str]));
}

#[test]
fn types_match_by_resolved_name() {
    let tx = QName::new(NS_DN, "NetworkVideoTransmitter");
    let dev = QName::new(ns::TDS, "Device");
    let target = [tx.clone(), dev.clone()];
    assert!(types_match(&[], &target));
    assert!(types_match(std::slice::from_ref(&tx), &target));
    assert!(types_match(&[dev.clone(), tx.clone()], &target));
    assert!(!types_match(&[QName::new("urn:other", "NetworkVideoTransmitter")], &target));
    assert!(!types_match(&[QName::new(NS_DN, "NetworkVideoStorage")], &target));
    assert!(!types_match(std::slice::from_ref(&tx), &[]));
    // A name that no namespace was found for is compared by its local name.
    assert!(types_match(&[QName::local("NetworkVideoTransmitter")], &target));
    assert!(types_match(&[tx], &[QName::local("NetworkVideoTransmitter")]));
}

#[test]
fn a_whole_probe_needs_both_types_and_scopes() {
    let tx = QName::new(NS_DN, "NetworkVideoTransmitter");
    let r = MatchRule::Rfc3986;
    let scopes = [NAME];
    assert!(probe_matches(
        &r,
        std::slice::from_ref(&tx),
        &["onvif://www.onvif.org/name"],
        std::slice::from_ref(&tx),
        &scopes
    ));
    assert!(!probe_matches(
        &r,
        std::slice::from_ref(&tx),
        &["onvif://www.onvif.org/hardware"],
        std::slice::from_ref(&tx),
        &scopes
    ));
    assert!(!probe_matches(&r, &[tx], &["onvif://www.onvif.org/name"], &[], &scopes));
}

#[test]
fn match_by_uris_read_and_write_in_both_dialects() {
    for (rule, name) in [
        (MatchRule::Strcmp0, "strcmp0"),
        (MatchRule::Uuid, "uuid"),
        (MatchRule::Ldap, "ldap"),
        (MatchRule::None, "none"),
    ] {
        for d in [Dialect::V10, Dialect::V11] {
            let uri = rule.uri(d).unwrap();
            assert!(uri.ends_with(&format!("/{name}")));
            assert_eq!(MatchRule::from_uri(&uri), rule);
        }
    }
    assert_eq!(MatchRule::Rfc3986.uri(Dialect::V10), None);
    assert_eq!(MatchRule::from_uri(""), MatchRule::Rfc3986);
    assert_eq!(MatchRule::from_uri("http://schemas.xmlsoap.org/ws/2005/04/discovery/rfc3986"), MatchRule::Rfc3986);
    assert_eq!(MatchRule::Other("urn:x".into()).uri(Dialect::V11).as_deref(), Some("urn:x"));
}
