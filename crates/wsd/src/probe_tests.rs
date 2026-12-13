#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use oxrtc_net::host_interfaces;

use super::*;

/// Every live test here multicasts on the same group and port 3702 of the same
/// interface, so a fixture started by one test answers the probe of another
/// (a spoofed-answer test would then see the other test's device). The live
/// tests take this lock in turn instead of running side by side.
static LIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// This programme's LAN courtesy (`PLAN-F18-ONVIF.md` section 0): every live
/// test is pinned to one of this machine's Hyper-V interfaces, never to the
/// owner's LAN.
fn hyperv_interface() -> Option<Ipv4Addr> {
    let known = [Ipv4Addr::new(172, 18, 160, 1), Ipv4Addr::new(172, 26, 112, 1)];
    let table = host_interfaces().ok()?;
    known.into_iter().find(|ip| table.iter().any(|e| e.ip == IpAddr::V4(*ip) && e.up))
}

/// A `ProbeMatches` envelope, built the same way `message_tests.rs` does
/// (this crate has no XML writer of its own beyond [`message::build_probe`]:
/// a fixture answering a probe is test-only code standing in for `OVD2`'s
/// not-yet-written responder).
fn probe_matches_response(relates_to: &str, endpoint: &str, xaddr: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery">
        <e:Header><w:RelatesTo>{relates_to}</w:RelatesTo></e:Header>
        <e:Body><d:ProbeMatches><d:ProbeMatch>
            <w:EndpointReference><w:Address>{endpoint}</w:Address></w:EndpointReference>
            <d:Types>dn:NetworkVideoTransmitter tds:Device</d:Types>
            <d:Scopes>onvif://www.onvif.org/name/FixtureCam</d:Scopes>
            <d:XAddrs>{xaddr}</d:XAddrs>
            <d:MetadataVersion>1</d:MetadataVersion>
        </d:ProbeMatch></d:ProbeMatches></e:Body></e:Envelope>"#
    )
    .into_bytes()
}

fn extract_message_id(datagram: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(datagram).ok()?;
    let start = text.find("<w:MessageID>")? + "<w:MessageID>".len();
    let end = start + text.get(start..)?.find("</w:MessageID>")?;
    text.get(start..end).map(str::to_string)
}

/// Answers every `Probe` it hears with a fixed device, standing in for a
/// camera on the Hyper-V interface (never the owner's real cameras or LAN).
async fn run_fixture_responder(interface: Ipv4Addr, endpoint: &'static str, xaddr: &'static str) {
    let Ok(mut listener) = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await else { return };
    while let Ok(received) = listener.recv().await {
        let Some(message_id) = extract_message_id(&received.data) else { continue };
        if let Ok(sender) = MulticastSender::bind_v4(interface, 1) {
            let answer = probe_matches_response(&message_id, endpoint, xaddr);
            let _ = sender.send_to(&answer, received.from).await;
        }
    }
}

/// Answers every `Probe` with a `ProbeMatches` whose `RelatesTo` never
/// matches: the stand-in for a stale repeat from an earlier probe, or a
/// spoofed datagram.
async fn run_rogue_responder(interface: Ipv4Addr) {
    let Ok(mut listener) = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await else { return };
    while let Ok(received) = listener.recv().await {
        if let Ok(sender) = MulticastSender::bind_v4(interface, 1) {
            let answer = probe_matches_response("urn:uuid:not-our-probe", "urn:uuid:rogue", "http://203.0.113.5/onvif");
            let _ = sender.send_to(&answer, received.from).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_finds_a_fixture_device_on_the_hyperv_interface() {
    let _live = LIVE.lock().await;
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface (172.18.160.1 or 172.26.112.1) is up on this host");
        return;
    };
    let responder = tokio::spawn(run_fixture_responder(
        interface,
        "urn:uuid:fixture-cam",
        "http://198.51.100.9/onvif/device_service",
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let spec = ProbeSpec {
        interface: Interface::Addr(IpAddr::V4(interface)),
        window: Duration::from_secs(2),
        quiet_after: Duration::from_millis(400),
        ..ProbeSpec::default()
    };
    let devices = Probe::run(&spec).await.unwrap();
    responder.abort();

    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].endpoint, Some("urn:uuid:fixture-cam".to_string()));
    assert_eq!(devices[0].xaddrs, vec!["http://198.51.100.9/onvif/device_service".to_string()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_with_the_wrong_relates_to_is_ignored() {
    let _live = LIVE.lock().await;
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface is up on this host");
        return;
    };
    let rogue = tokio::spawn(run_rogue_responder(interface));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let spec = ProbeSpec {
        interface: Interface::Addr(IpAddr::V4(interface)),
        window: Duration::from_millis(900),
        quiet_after: Duration::from_millis(300),
        ..ProbeSpec::default()
    };
    let devices = Probe::run(&spec).await.unwrap();
    rogue.abort();

    assert!(devices.is_empty(), "a spoofed or stale RelatesTo must never be merged in: got {devices:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn probing_from_an_address_not_on_this_host_fails_with_no_interface() {
    let spec = ProbeSpec {
        interface: Interface::Addr(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 77))),
        window: Duration::from_millis(100),
        ..ProbeSpec::default()
    };
    let result = Probe::run(&spec).await;
    assert!(result.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_fixture_devices_are_both_found() {
    let _live = LIVE.lock().await;
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface is up on this host");
        return;
    };
    let a = tokio::spawn(run_fixture_responder(interface, "urn:uuid:cam-a", "http://198.51.100.1/onvif"));
    let b = tokio::spawn(run_fixture_responder(interface, "urn:uuid:cam-b", "http://198.51.100.2/onvif"));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let spec = ProbeSpec {
        interface: Interface::Addr(IpAddr::V4(interface)),
        window: Duration::from_secs(2),
        quiet_after: Duration::from_millis(500),
        ..ProbeSpec::default()
    };
    let devices = Probe::run(&spec).await.unwrap();
    a.abort();
    b.abort();

    assert_eq!(devices.len(), 2);
}

fn answer_from(spec: &ProbeSpec, types: &str, scopes: &str) -> Vec<DiscoveredDevice> {
    let body = format!(
        r#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery">
        <e:Header><w:RelatesTo>urn:uuid:mine</w:RelatesTo></e:Header>
        <e:Body><d:ProbeMatches><d:ProbeMatch>
            <w:EndpointReference><w:Address>urn:uuid:x</w:Address></w:EndpointReference>
            <d:Types>{types}</d:Types><d:Scopes>{scopes}</d:Scopes>
            <d:XAddrs>http://192.0.2.7/x</d:XAddrs>
        </d:ProbeMatch></d:ProbeMatches></e:Body></e:Envelope>"#
    );
    let received = crate::socket::Received { data: body.into_bytes(), from: "192.0.2.7:3702".parse().unwrap() };
    let mut collector = Collector::new();
    fold_in(&mut collector, &received, "urn:uuid:mine", spec);
    collector.into_devices()
}

#[test]
fn the_default_probe_asks_for_no_type_because_types_are_a_conjunction() {
    assert!(ProbeSpec::default().types.is_empty());
    let wire = message::build_probe("urn:uuid:m", &[], &[]);
    assert!(!String::from_utf8(wire).unwrap().contains("<d:Types>"));
}

#[test]
fn a_device_that_advertises_the_type_under_any_prefix_is_kept() {
    // What Home Assistant's WSDiscovery 2.1.2 sends: an invented prefix.
    let found = answer_from(&ProbeSpec::default(), "lKRQfAxOOG:NetworkVideoTransmitter", "");
    assert_eq!(found.len(), 1);
}

#[test]
fn a_device_with_an_onvif_scope_is_kept_whatever_its_types() {
    let found = answer_from(&ProbeSpec::default(), "tds:Device", "onvif://www.onvif.org/name/Cam");
    assert_eq!(found.len(), 1);
}

#[test]
fn a_printer_answering_an_empty_probe_is_not_an_onvif_device() {
    let spec = ProbeSpec::default();
    assert!(answer_from(&spec, "wsdp:Device pri:PrinterServiceType", "").is_empty());
    let any = ProbeSpec { onvif_only: false, ..ProbeSpec::default() };
    assert_eq!(answer_from(&any, "wsdp:Device", "").len(), 1);
}
