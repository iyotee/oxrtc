#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::sync::atomic::Ordering::Relaxed;

use super::*;
use crate::test_support::{build_probe, parse_envelope};

fn local(ip: &str, prefix: u8, name: &str) -> LocalAddr {
    LocalAddr { ip: ip.parse().unwrap(), prefix, interface: name.into(), index: Some(1) }
}

fn entry(endpoint: &str) -> DeviceEntry {
    DeviceEntry {
        endpoint: endpoint.into(),
        types: Vec::new(),
        scopes: vec![
            "onvif://www.onvif.org/type/video_encoder".into(),
            "onvif://www.onvif.org/Profile/Streaming".into(),
            "onvif://www.onvif.org/name/Front%20door".into(),
            "onvif://www.onvif.org/hardware/oxrtc".into(),
        ],
        listen: "0.0.0.0".parse().unwrap(),
        port: 8080,
        path: "/onvif/device_service".into(),
        tls: false,
    }
}

fn responder() -> Responder {
    let mut r = Responder::new(1_765_000_000, Vec::new(), Vec::new(), Limits::default());
    r.set_locals(vec![local("192.168.1.10", 24, "eth0")]);
    r.set_devices(vec![entry("urn:uuid:cam1")]);
    r
}

fn from(ip: &str) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), 5000)
}

fn now() -> Instant {
    Instant::now()
}

fn go2rtc_probe(id: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:a="http://schemas.xmlsoap.org/ws/2004/08/addressing"><s:Header><a:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action><a:MessageID>{id}</a:MessageID><a:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To></s:Header><s:Body><Probe xmlns="http://schemas.xmlsoap.org/ws/2005/04/discovery"/></s:Body></s:Envelope>"#
    )
    .into_bytes()
}

#[test]
fn an_empty_probe_is_answered_to_its_source_with_the_device() {
    let mut r = responder();
    let reply = r.handle(&go2rtc_probe("urn:uuid:p1"), from("192.168.1.77"), now()).unwrap();
    assert_eq!(reply.to, from("192.168.1.77"));
    assert!(reply.delay <= APP_MAX_DELAY);
    let parsed = parse_envelope(&reply.data);
    assert_eq!(parsed.relates_to.as_deref(), Some("urn:uuid:p1"));
    let m = &parsed.matches[0];
    assert_eq!(m.endpoint, "urn:uuid:cam1");
    assert_eq!(m.xaddrs, ["http://192.168.1.10:8080/onvif/device_service"]);
    assert!(m.types.contains(&QName::new(oxrtc_onvif::wsd::NS_DN, "NetworkVideoTransmitter")));
    assert!(m.scopes.contains(&"onvif://www.onvif.org/name/Front%20door".to_owned()));
    assert_eq!(r.counters().probes_answered.load(Relaxed), 1);
}

#[test]
fn the_probe_the_onvif_clients_send_is_answered() {
    let mut r = responder();
    let wire =
        build_probe("urn:uuid:p2", &["dn:NetworkVideoTransmitter"], &["onvif://www.onvif.org/type/video_encoder"]);
    assert!(r.handle(&wire, from("192.168.1.77"), now()).is_some());
}

#[test]
fn a_probe_for_another_type_or_scope_is_ignored() {
    let mut r = responder();
    let other_type = build_probe("urn:uuid:a", &["tds:Printer"], &[]);
    assert!(r.handle(&other_type, from("192.168.1.77"), now()).is_none());
    let other_scope = build_probe("urn:uuid:b", &[], &["onvif://www.onvif.org/location/roof"]);
    assert!(r.handle(&other_scope, from("192.168.1.77"), now()).is_none());
    assert_eq!(r.counters().ignored_no_match.load(Relaxed), 2);
    assert_eq!(r.counters().probes_answered.load(Relaxed), 0);
}

#[test]
fn an_ignored_probe_does_not_spend_the_rate_limit() {
    let mut r = responder();
    let t = now();
    for n in 0..20 {
        let wire = build_probe(&format!("urn:uuid:{n}"), &["tds:Printer"], &[]);
        assert!(r.handle(&wire, from("192.168.1.77"), t).is_none());
    }
    assert!(r.handle(&go2rtc_probe("urn:uuid:real"), from("192.168.1.77"), t).is_some());
    assert_eq!(r.counters().dropped_rate.load(Relaxed), 0);
}

#[test]
fn a_source_on_no_local_subnet_is_dropped_and_counted() {
    let mut r = responder();
    assert!(r.handle(&go2rtc_probe("urn:uuid:s"), from("8.8.8.8"), now()).is_none());
    assert_eq!(r.counters().dropped_spoofed.load(Relaxed), 1);
}

#[test]
fn a_probe_from_this_host_is_answered() {
    let mut r = responder();
    let reply = r.handle(&go2rtc_probe("urn:uuid:l"), from("127.0.0.1"), now()).unwrap();
    assert_eq!(reply.to, from("127.0.0.1"));
}

#[test]
fn a_repeated_probe_is_answered_once_and_does_not_spend_a_token() {
    let mut r = responder();
    let t = now();
    assert!(r.handle(&go2rtc_probe("urn:uuid:r"), from("192.168.1.77"), t).is_some());
    for _ in 0..5 {
        assert!(r.handle(&go2rtc_probe("urn:uuid:r"), from("192.168.1.77"), t).is_none());
    }
    assert_eq!(r.counters().dropped_repeat.load(Relaxed), 5);
    assert!(r.handle(&go2rtc_probe("urn:uuid:other"), from("192.168.1.77"), t).is_some());
}

#[test]
fn a_source_is_answered_twice_a_second_and_then_refused() {
    let mut r = responder();
    let t = now();
    assert!(r.handle(&go2rtc_probe("urn:uuid:1"), from("192.168.1.77"), t).is_some());
    assert!(r.handle(&go2rtc_probe("urn:uuid:2"), from("192.168.1.77"), t).is_some());
    assert!(r.handle(&go2rtc_probe("urn:uuid:3"), from("192.168.1.77"), t).is_none());
    assert_eq!(r.counters().dropped_rate.load(Relaxed), 1);
    assert!(r.handle(&go2rtc_probe("urn:uuid:4"), from("192.168.1.78"), t).is_some(), "another source is not affected");
}

#[test]
fn a_flood_from_many_sources_stops_at_fifty_answers_a_second() {
    let mut r = responder();
    r.set_locals(vec![local("10.0.0.1", 8, "eth0")]);
    let t = now();
    let answered = (0..200u32)
        .filter(|n| {
            let src = from(&format!("10.1.{}.{}", n / 250, n % 250 + 1));
            r.handle(&go2rtc_probe(&format!("urn:uuid:f{n}")), src, t).is_some()
        })
        .count();
    assert_eq!(answered, 50);
}

#[test]
fn a_non_discoverable_device_is_silent_and_says_bye() {
    let mut r = responder();
    let byes = r.set_discoverable(false);
    assert_eq!(byes.len(), 1);
    assert!(parse_envelope(&byes[0].data).bye);
    assert!(r.handle(&go2rtc_probe("urn:uuid:x"), from("192.168.1.77"), now()).is_none());
    let hellos = r.set_discoverable(true);
    assert_eq!(hellos.len(), 1);
    assert!(r.handle(&go2rtc_probe("urn:uuid:y"), from("192.168.1.77"), now()).is_some());
    assert!(r.set_discoverable(true).is_empty(), "no change, no message");
}

#[test]
fn the_greeting_is_a_hello_per_interface_listing_that_interfaces_addresses() {
    let mut r = Responder::new(1, Vec::new(), Vec::new(), Limits::default());
    r.set_locals(vec![local("192.168.1.10", 24, "eth0"), local("172.18.160.1", 20, "vEthernet")]);
    r.set_devices(vec![entry("urn:uuid:cam1")]);
    let hellos = r.greetings();
    assert_eq!(hellos.len(), 2);
    for h in &hellos {
        let parsed = parse_envelope(&h.data);
        assert_eq!(parsed.matches[0].xaddrs.len(), 1);
        assert!(parsed.matches[0].xaddrs[0].contains(&h.via.ip.to_string()));
    }
}

#[test]
fn message_numbers_count_up_within_the_instance() {
    let mut r = Responder::new(42, Vec::new(), Vec::new(), Limits::default());
    r.set_locals(vec![local("192.168.1.10", 24, "eth0"), local("172.18.160.1", 20, "v")]);
    r.set_devices(vec![entry("urn:uuid:cam1")]);
    let texts: Vec<String> = r.greetings().into_iter().map(|a| String::from_utf8(a.data).unwrap()).collect();
    let numbers: Vec<u32> = texts
        .iter()
        .map(|t| {
            let at = t.find("MessageNumber=\"").unwrap() + 15;
            t[at..].split('"').next().unwrap().parse().unwrap()
        })
        .collect();
    assert!(numbers.windows(2).all(|w| w[1] > w[0]), "{numbers:?}");
    assert!(texts[0].contains("InstanceId=\"42\""));
}

#[test]
fn a_new_device_is_greeted_a_changed_one_bumps_its_version_and_a_gone_one_says_bye() {
    let mut r = responder();
    assert_eq!(r.metadata_version("urn:uuid:cam1"), Some(1));
    assert!(r.set_devices(vec![entry("urn:uuid:cam1")]).is_empty(), "unchanged: silent");

    let mut renamed = entry("urn:uuid:cam1");
    renamed.scopes.push("onvif://www.onvif.org/location/porch".into());
    let out = r.set_devices(vec![renamed]);
    assert_eq!(out.len(), 1);
    assert_eq!(parse_envelope(&out[0].data).matches[0].metadata_version, 2);
    assert_eq!(r.metadata_version("urn:uuid:cam1"), Some(2));

    let reply = r.handle(&go2rtc_probe("urn:uuid:p"), from("192.168.1.77"), now()).unwrap();
    assert_eq!(parse_envelope(&reply.data).matches[0].metadata_version, 2);

    let out = r.set_devices(vec![entry("urn:uuid:cam2")]);
    assert_eq!(out.len(), 2, "a Bye for cam1 and a Hello for cam2");
    assert!(out.iter().any(|a| parse_envelope(&a.data).bye));
    assert_eq!(r.metadata_version("urn:uuid:cam2"), Some(1));
    assert_eq!(r.metadata_version("urn:uuid:cam1"), None);
}

#[test]
fn stopping_says_bye_for_every_device() {
    let mut r = responder();
    r.set_devices(vec![entry("urn:uuid:cam1"), entry("urn:uuid:cam2")]);
    let byes = r.goodbyes();
    assert_eq!(byes.len(), 2);
    assert!(byes.iter().all(|b| parse_envelope(&b.data).bye));
}

#[test]
fn an_address_change_bumps_every_version_and_greets_again() {
    let mut r = responder();
    assert!(r.set_locals(vec![local("192.168.1.10", 24, "eth0")]).is_empty(), "same table: nothing");
    let out = r.set_locals(vec![local("192.168.1.55", 24, "eth0")]);
    assert_eq!(out.len(), 1);
    assert_eq!(r.metadata_version("urn:uuid:cam1"), Some(2));
    assert!(String::from_utf8(out[0].data.clone()).unwrap().contains("192.168.1.55"));
}

#[test]
fn the_configured_extra_types_and_scopes_are_advertised() {
    let mut r = Responder::new(
        1,
        vec![QName::new(oxrtc_onvif::writer::ns::TDS, "Camera")],
        vec!["onvif://www.onvif.org/location/porch".into()],
        Limits::default(),
    );
    r.set_locals(vec![local("192.168.1.10", 24, "eth0")]);
    r.set_devices(vec![entry("urn:uuid:cam1")]);
    let reply = r
        .handle(
            &build_probe("urn:uuid:p", &["tds:Camera"], &["onvif://www.onvif.org/location"]),
            from("192.168.1.77"),
            now(),
        )
        .unwrap();
    let m = &parse_envelope(&reply.data).matches[0];
    assert!(m.types.contains(&QName::new(oxrtc_onvif::writer::ns::TDS, "Camera")));
    assert!(m.scopes.contains(&"onvif://www.onvif.org/location/porch".to_owned()));
}

#[test]
fn a_resolve_for_a_known_endpoint_is_answered_and_an_unknown_one_is_not() {
    let mut r = responder();
    let resolve = |ep: &str, id: &str| {
        format!(
            r#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery"><e:Header><w:MessageID>{id}</w:MessageID></e:Header><e:Body><d:Resolve><w:EndpointReference><w:Address>{ep}</w:Address></w:EndpointReference></d:Resolve></e:Body></e:Envelope>"#
        )
        .into_bytes()
    };
    let reply = r.handle(&resolve("urn:uuid:cam1", "urn:uuid:q1"), from("192.168.1.77"), now()).unwrap();
    let answer = parse_envelope(&reply.data);
    assert_eq!(answer.relates_to.as_deref(), Some("urn:uuid:q1"));
    assert_eq!(answer.matches[0].endpoint, "urn:uuid:cam1");
    assert!(r.handle(&resolve("urn:uuid:nobody", "urn:uuid:q2"), from("192.168.1.77"), now()).is_none());
    assert_eq!(r.counters().resolves_answered.load(Relaxed), 1);
}

#[test]
fn an_answer_never_exceeds_the_size_bound() {
    let mut big = entry("urn:uuid:big");
    big.scopes = (0..40).map(|n| format!("onvif://www.onvif.org/name/{n}{}", "x".repeat(300))).collect();
    let mut r = Responder::new(1, Vec::new(), Vec::new(), Limits::default());
    r.set_locals(vec![local("192.168.1.10", 24, "eth0")]);
    r.set_devices(vec![big]);
    assert!(r.handle(&go2rtc_probe("urn:uuid:p"), from("192.168.1.77"), now()).is_none());
    assert_eq!(r.counters().dropped_size.load(Relaxed), 1);
}

#[test]
fn matching_devices_are_trimmed_until_the_answer_fits() {
    let mut many: Vec<DeviceEntry> = (0..12).map(|n| entry(&format!("urn:uuid:cam{n}"))).collect();
    for e in &mut many {
        e.scopes.extend((0..4).map(|n| format!("onvif://www.onvif.org/location/{n}{}", "y".repeat(200))));
    }
    let mut r = Responder::new(1, Vec::new(), Vec::new(), Limits::default());
    r.set_locals(vec![local("192.168.1.10", 24, "eth0")]);
    r.set_devices(many);
    let reply = r.handle(&go2rtc_probe("urn:uuid:p"), from("192.168.1.77"), now()).unwrap();
    assert!(reply.data.len() <= 4096);
    let n = parse_envelope(&reply.data).matches.len();
    assert!((1..12).contains(&n), "{n} devices kept");
}

#[test]
fn a_device_with_no_address_on_the_probers_subnet_is_not_answered() {
    let mut r = Responder::new(1, Vec::new(), Vec::new(), Limits::default());
    r.set_locals(vec![local("192.168.1.10", 24, "eth0"), local("172.18.160.1", 20, "v")]);
    let mut e = entry("urn:uuid:cam1");
    e.listen = "172.18.160.1".parse().unwrap();
    r.set_devices(vec![e]);
    assert!(r.handle(&go2rtc_probe("urn:uuid:p"), from("192.168.1.77"), now()).is_none());
    assert_eq!(r.counters().dropped_unreachable.load(Relaxed), 1);
    assert!(r.handle(&go2rtc_probe("urn:uuid:q"), from("172.18.170.5"), now()).is_some());
}

#[test]
fn garbage_and_other_peers_messages_are_counted_not_answered() {
    let mut r = responder();
    assert!(r.handle(b"\x00\x01garbage", from("192.168.1.77"), now()).is_none());
    assert!(r.handle(b"<e:Envelope><e:Body><d:Hello/></e:Body></e:Envelope>", from("192.168.1.77"), now()).is_none());
    assert_eq!(r.counters().ignored_other.load(Relaxed), 2);
}

#[test]
fn a_probe_of_ws_discovery_1_1_is_answered_in_1_1() {
    use oxrtc_onvif::wsd::{Datagram, Dialect, Probe};
    let mut r = responder();
    let wire = Datagram::probe(Dialect::V11, "urn:uuid:v11".into(), Probe::default()).build().into_bytes();
    let reply = r.handle(&wire, from("192.168.1.50"), now()).expect("answered");
    let answer = Datagram::parse(&reply.data).unwrap();
    assert_eq!(answer.dialect, Dialect::V11);
    assert_eq!(answer.header.relates_to.as_deref(), Some("urn:uuid:v11"));
}

#[test]
fn a_probe_that_is_only_inside_a_comment_is_not_answered() {
    let mut r = responder();
    let wire = br#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope"><e:Body><!-- <Probe></Probe> --></e:Body></e:Envelope>"#;
    assert!(r.handle(wire, from("192.168.1.50"), now()).is_none());
}
