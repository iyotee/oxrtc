#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::net::SocketAddr;

use super::*;
use oxrtc_onvif::writer::ns;
use oxrtc_onvif::wsd::{NS_DN, Target};
use oxrtc_onvif::xml::QName;

fn from(ip: &str) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), 3702)
}

fn raw(endpoint: &str, xaddr: &str) -> Target {
    Target {
        endpoint: endpoint.to_string(),
        types: vec![QName::new(NS_DN, "NetworkVideoTransmitter")],
        scopes: vec!["onvif://www.onvif.org/name/Cam".to_string()],
        xaddrs: vec![xaddr.to_string()],
        metadata_version: 1,
    }
}

#[test]
fn two_matches_with_the_same_endpoint_become_one_device() {
    let mut c = Collector::new();
    c.add(&raw("urn:uuid:a", "http://192.168.1.10/onvif"), from("192.168.1.10"), None);
    c.add(&raw("urn:uuid:a", "http://172.31.96.1/onvif"), from("172.31.96.1"), None);
    assert_eq!(c.len(), 1);
    let devices = c.into_devices();
    assert_eq!(devices[0].device.xaddrs.len(), 2);
}

#[test]
fn two_matches_with_no_endpoint_merge_by_a_shared_xaddr() {
    let a = Target { endpoint: String::new(), ..raw("ignored", "http://10.0.0.5/onvif") };
    let b = Target { endpoint: String::new(), ..raw("ignored", "http://10.0.0.5/onvif") };
    let mut c = Collector::new();
    c.add(&a, from("10.0.0.5"), None);
    c.add(&b, from("10.0.0.5"), None);
    assert_eq!(c.len(), 1);
}

#[test]
fn different_endpoints_are_different_devices() {
    let mut c = Collector::new();
    c.add(&raw("urn:uuid:a", "http://10.0.0.1/onvif"), from("10.0.0.1"), None);
    c.add(&raw("urn:uuid:b", "http://10.0.0.2/onvif"), from("10.0.0.2"), None);
    assert_eq!(c.len(), 2);
}

#[test]
fn a_zero_address_xaddr_is_fixed_to_the_sender() {
    let mut c = Collector::new();
    c.add(&raw("urn:uuid:a", "http://0.0.0.0:8000/onvif/device_service"), from("192.168.1.141"), None);
    let devices = c.into_devices();
    assert_eq!(devices[0].device.xaddrs, vec!["http://192.168.1.141:8000/onvif/device_service".to_string()]);
}

#[test]
fn a_scopeless_link_local_v6_xaddr_gets_the_receiving_scope() {
    let mut c = Collector::new();
    c.add(&raw("urn:uuid:a", "http://[fe80::1]/onvif/device_service"), from("192.168.1.141"), Some(7));
    let devices = c.into_devices();
    assert_eq!(devices[0].device.xaddrs, vec!["http://[fe80::1%7]/onvif/device_service"]);
}

#[test]
fn an_already_scoped_link_local_v6_xaddr_is_left_alone() {
    let mut c = Collector::new();
    c.add(&raw("urn:uuid:a", "http://[fe80::1%9]/onvif/device_service"), from("192.168.1.141"), Some(7));
    let devices = c.into_devices();
    assert_eq!(devices[0].device.xaddrs, vec!["http://[fe80::1%9]/onvif/device_service"]);
}

#[test]
fn the_device_bound_holds_under_a_flood_of_distinct_endpoints() {
    let mut c = Collector::new();
    for i in 0..(MAX_DEVICES + 50) {
        c.add(&raw(&format!("urn:uuid:{i}"), "http://10.0.0.1/onvif"), from("10.0.0.1"), None);
    }
    assert_eq!(c.len(), MAX_DEVICES);
}

#[test]
fn types_and_scopes_of_repeated_matches_are_unioned_not_duplicated() {
    let mut c = Collector::new();
    c.add(&raw("urn:uuid:a", "http://10.0.0.1/onvif"), from("10.0.0.1"), None);
    let mut second = raw("urn:uuid:a", "http://10.0.0.1/onvif");
    second.types.push(QName::new(ns::TDS, "Device"));
    c.add(&second, from("10.0.0.1"), None);
    let devices = c.into_devices();
    assert_eq!(
        devices[0].device.types,
        vec![QName::new(NS_DN, "NetworkVideoTransmitter"), QName::new(ns::TDS, "Device")]
    );
}

#[test]
fn an_empty_xaddr_is_dropped_not_kept_as_an_empty_url() {
    let mut c = Collector::new();
    let empty = Target { endpoint: "urn:uuid:a".to_string(), xaddrs: vec![String::new()], ..Default::default() };
    c.add(&empty, from("10.0.0.1"), None);
    assert!(c.into_devices()[0].device.xaddrs.is_empty());
}

#[test]
fn a_fresh_collector_is_empty() {
    assert!(Collector::new().is_empty());
}

#[test]
fn a_loopback_address_is_the_senders_and_the_best_address_comes_first() {
    let mut c = Collector::new();
    let mut target = raw("urn:uuid:a", "http://[2001:db8::7]/onvif/device_service");
    target.xaddrs.push("http://127.0.0.1:8000/onvif/device_service".to_string());
    c.add(&target, from("192.168.1.20"), None);
    let devices = c.into_devices();
    assert_eq!(
        devices[0].device.xaddrs,
        vec!["http://192.168.1.20:8000/onvif/device_service", "http://[2001:db8::7]/onvif/device_service"]
    );
}
