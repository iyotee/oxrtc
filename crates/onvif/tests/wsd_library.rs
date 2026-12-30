//! WS-Discovery against WSDiscovery 2.1.2, the library Home Assistant's ONVIF
//! config flow searches with (F18 OVA4). The fixtures under
//! `tests/fixtures/wsdiscovery_2.1.2/` were written by that library itself
//! (`tests/wsd/wsdiscovery_lib.py make`); the other direction - the library
//! reading what this crate writes - is `wsdiscovery_lib.py check`, which the
//! ROADMAP records the result of.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_onvif::match_rules::{MatchRule, scope_matches};
use oxrtc_onvif::scope::OnvifScopes;
use oxrtc_onvif::wsd::{Datagram, Dialect, Message, NS_DN};
use oxrtc_onvif::wsd_device::{DeviceKind, DiscoveredDevice};
use oxrtc_onvif::xml::QName;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/wsdiscovery_2.1.2");
const TDS: &str = "http://www.onvif.org/ver10/device/wsdl";
const EPR: &str = "urn:uuid:2419d68a-2dd2-21b2-a205-c056e3aabbcc";

fn read(name: &str) -> Datagram {
    let data = std::fs::read(format!("{DIR}/{name}.xml")).unwrap();
    Datagram::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn types() -> Vec<QName> {
    vec![QName::new(NS_DN, "NetworkVideoTransmitter"), QName::new(TDS, "Device")]
}

#[test]
fn the_librarys_probes_are_read() {
    let d = read("probe_types_scopes");
    assert_eq!(d.dialect, Dialect::V10);
    assert_eq!(d.header.to.as_deref(), Some("urn:schemas-xmlsoap-org:ws:2005:04:discovery"));
    let Message::Probe(p) = d.message else { panic!() };
    assert_eq!(p.types, [QName::new(NS_DN, "NetworkVideoTransmitter")]);
    assert_eq!(p.scopes, ["onvif://www.onvif.org/Profile"]);
    assert_eq!(p.match_by, MatchRule::Strcmp0);
    let Message::Probe(p) = read("probe_empty").message else { panic!() };
    assert!(p.types.is_empty() && p.scopes.is_empty());
    assert_eq!(p.match_by, MatchRule::Rfc3986);
}

#[test]
fn the_librarys_announcements_are_read() {
    let d = read("hello");
    assert!(d.header.app_sequence.is_some());
    let Message::Hello(t) = d.message else { panic!() };
    assert_eq!(t.endpoint, EPR);
    assert_eq!(t.types, types());
    assert_eq!(t.xaddrs.len(), 2);
    // The library writes 1 in a Hello whatever the service holds.
    assert_eq!(t.metadata_version, 1);
    let device = DiscoveredDevice::from_target(&t);
    assert_eq!(device.kind, DeviceKind::Camera);
    assert_eq!(device.name.as_deref(), Some("Front Door"));
    assert_eq!(device.hardware.as_deref(), Some("IPC-1"));
    assert_eq!(
        device.xaddrs_from(None),
        ["http://192.168.1.64/onvif/device_service", "http://[fe80::1%25eth0]:80/onvif/device_service"]
    );
    // Its Bye names the endpoint and nothing else, which is all the schema asks.
    let d = read("bye");
    assert_eq!(d.header.app_sequence.map(|s| s.message_number), Some(1));
    let Message::Bye(t) = d.message else { panic!() };
    assert_eq!(t.endpoint, EPR);
    assert!(t.types.is_empty() && t.xaddrs.is_empty());
}

#[test]
fn the_librarys_answers_are_read() {
    let d = read("probematches");
    assert!(d.header.relates_to.as_deref().is_some_and(|r| r.starts_with("urn:uuid:")));
    assert_eq!(d.header.to.as_deref(), Some("http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous"));
    let Message::ProbeMatches(all) = d.message else { panic!() };
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|t| t.endpoint == EPR && t.types == types() && t.scopes.len() == 4));
    let Message::ResolveMatches(Some(t)) = read("resolvematches").message else { panic!() };
    assert_eq!(t.endpoint, EPR);
    let Message::Resolve(epr) = read("resolve").message else { panic!() };
    assert_eq!(epr, EPR);
}

#[test]
fn the_librarys_answer_matches_its_own_probe() {
    let Message::Probe(probe) = read("probe_types_scopes").message else { panic!() };
    let Message::ProbeMatches(all) = read("probematches").message else { panic!() };
    // The probe asks `Profile` by strcmp0, which the answer's `Profile/S` does
    // not equal: under the default rule it would.
    let target = &all[0];
    assert!(!oxrtc_onvif::match_rules::probe_matches(
        &probe.match_by,
        &probe.types,
        &probe.scopes,
        &target.types,
        &target.scopes
    ));
    assert!(oxrtc_onvif::match_rules::probe_matches(
        &MatchRule::Rfc3986,
        &probe.types,
        &probe.scopes,
        &target.types,
        &target.scopes
    ));
    let s = OnvifScopes::parse(&target.scopes);
    assert!(s.streams());
}

#[test]
fn matching_is_never_narrower_than_the_librarys_and_differs_only_in_case_of_scheme_and_host() {
    let text = std::fs::read_to_string(format!("{DIR}/match_vectors.txt")).unwrap();
    let (mut total, mut wider) = (0, 0);
    for line in text.lines() {
        let f: Vec<&str> = line.split('|').collect();
        let (rule, probe, target) =
            (if f[0] == "strcmp0" { MatchRule::Strcmp0 } else { MatchRule::Rfc3986 }, f[1], f[2]);
        let (lib, folded) = (f[3] == "1", f[4] == "1");
        let mine = scope_matches(&rule, probe, target);
        total += 1;
        if rule == MatchRule::Strcmp0 {
            assert_eq!(mine, lib, "strcmp0 {probe} {target}");
        } else if lib {
            assert!(mine, "the library matches {probe} to {target}, this crate does not");
        } else if mine {
            wider += 1;
            assert!(folded, "{probe} against {target}: wider than the library for another reason than case");
        }
    }
    assert!(total >= 200);
    assert!(wider > 0, "the case-insensitive host is exercised");
}
