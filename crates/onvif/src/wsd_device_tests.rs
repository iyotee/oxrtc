#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use crate::xml::QName;

fn target(types: &[(&str, &str)], scopes: &[&str], xaddrs: &[&str]) -> Target {
    Target {
        endpoint: "urn:uuid:1".into(),
        types: types.iter().map(|(n, l)| if n.is_empty() { QName::local(*l) } else { QName::new(*n, *l) }).collect(),
        scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        xaddrs: xaddrs.iter().map(|s| (*s).to_string()).collect(),
        metadata_version: 1,
    }
}

fn device(types: &[(&str, &str)], scopes: &[&str], xaddrs: &[&str]) -> DiscoveredDevice {
    DiscoveredDevice::from_target(&target(types, scopes, xaddrs))
}

#[test]
fn a_camera_is_read_for_its_name_hardware_and_profiles() {
    let d = device(
        &[(NS_DN, "NetworkVideoTransmitter"), (ns::TDS, "Device")],
        &[
            "onvif://www.onvif.org/name/AXIS%20M1065-LW",
            "onvif://www.onvif.org/hardware/M1065-LW",
            "onvif://www.onvif.org/location/country/sweden",
            "onvif://www.onvif.org/Profile/S",
            "onvif://www.onvif.org/Profile/T",
        ],
        &["http://10.0.0.5/onvif/device_service"],
    );
    assert_eq!(d.kind, DeviceKind::Camera);
    assert_eq!(d.name.as_deref(), Some("AXIS M1065-LW"));
    assert_eq!(d.hardware.as_deref(), Some("M1065-LW"));
    assert_eq!(d.location.as_deref(), Some("country/sweden"));
    assert_eq!(d.profiles, [Profile::S, Profile::T]);
    assert!(d.is_onvif());
}

#[test]
fn a_printer_that_mentions_onvif_is_not_a_camera() {
    // go2rtc 1.9.15 lets this through: the answer contains the word "onvif".
    let d = device(
        &[("http://schemas.microsoft.com/windows/2006/08/wsdp/print", "PrintDeviceType")],
        &["http://printers.example/onvif-friendly/lobby"],
        &["http://10.0.0.9:5357/"],
    );
    assert_eq!(d.kind, DeviceKind::Unknown);
    assert!(!d.is_onvif());
}

#[test]
fn kinds_come_from_types_or_scopes() {
    assert_eq!(device(&[(NS_DN, "NetworkVideoStorage")], &[], &[]).kind, DeviceKind::Recorder);
    // An NVR that is also a transmitter is a recorder.
    let nvr = device(&[(NS_DN, "NetworkVideoTransmitter"), (NS_DN, "NetworkVideoStorage")], &[], &[]);
    assert_eq!(nvr.kind, DeviceKind::Recorder);
    assert_eq!(device(&[(NS_DN, "NetworkVideoDisplay")], &[], &[]).kind, DeviceKind::Display);
    assert_eq!(device(&[(NS_DN, "NetworkVideoAnalytics")], &[], &[]).kind, DeviceKind::Analytics);
    assert_eq!(device(&[(ns::TDS, "Device")], &[], &[]).kind, DeviceKind::Device);
    // Only scopes (a camera that lists no type).
    assert_eq!(device(&[], &["onvif://www.onvif.org/type/Network_Video_Transmitter"], &[]).kind, DeviceKind::Camera);
    assert_eq!(device(&[], &["onvif://www.onvif.org/type/video_encoder"], &[]).kind, DeviceKind::Camera);
    assert_eq!(device(&[], &["onvif://www.onvif.org/type/NetworkVideoStorage"], &[]).kind, DeviceKind::Recorder);
    assert_eq!(device(&[], &["onvif://www.onvif.org/name/x"], &[]).kind, DeviceKind::Device);
    // A name with no namespace (the camera that never declared dn) counts.
    assert_eq!(device(&[("", "NetworkVideoTransmitter")], &[], &[]).kind, DeviceKind::Camera);
    // A foreign namespace does not.
    assert_eq!(device(&[("urn:x", "NetworkVideoTransmitter")], &[], &[]).kind, DeviceKind::Unknown);
}

#[test]
fn an_unreachable_host_takes_the_senders_address() {
    let d = device(&[(ns::TDS, "Device")], &[], &["http://0.0.0.0:8080/onvif/device_service"]);
    let src: IpAddr = "192.168.1.77".parse().unwrap();
    assert_eq!(d.xaddrs_from(Some(src)), ["http://192.168.1.77:8080/onvif/device_service"]);
    assert!(d.xaddrs_from(None).is_empty());
    let v6: IpAddr = "2001:db8::7".parse().unwrap();
    assert_eq!(d.xaddrs_from(Some(v6)), ["http://[2001:db8::7]:8080/onvif/device_service"]);
}

#[test]
fn addresses_are_ranked_ipv4_first_and_unusable_ones_dropped() {
    let d = device(
        &[(ns::TDS, "Device")],
        &[],
        &[
            "http://[fe80::1]/onvif/device_service",
            "http://[fe80::1%25eth0]/onvif/device_service",
            "https://10.0.0.5/onvif/device_service",
            "http://[2001:db8::5]/onvif/device_service",
            "http://10.0.0.5/onvif/device_service",
            "http://cam.local/onvif/device_service",
            "http://10.0.0.5/onvif/device_service",
            "ftp://10.0.0.5/x",
            "http://127.0.0.1/onvif/device_service",
        ],
    );
    assert_eq!(
        d.xaddrs_from(None),
        [
            "http://10.0.0.5/onvif/device_service",
            "https://10.0.0.5/onvif/device_service",
            "http://cam.local/onvif/device_service",
            "http://[2001:db8::5]/onvif/device_service",
            "http://[fe80::1%25eth0]/onvif/device_service",
        ]
    );
}

#[test]
fn a_device_type_under_a_prefix_that_says_nothing_is_not_onvifs() {
    // `wsdp:Device` with `wsdp` never declared reads as a name in no
    // namespace: a printer's as much as a camera's.
    let mut t = target(&[], &[], &["http://10.0.0.9:5357/"]);
    t.types = vec![crate::xml::QName::local("Device")];
    assert!(!DiscoveredDevice::from_target(&t).is_onvif());
}
