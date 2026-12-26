//! The rest of the Device service (F18 OVA3): the network, the scopes, the
//! discovery mode, the users, the clock, the reboot and the capabilities
//! flags of the three services, each in the four directions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::{body_of, request_back, response_back};
use oxrtc_onvif::clock::{DateTime, SystemDateTime};
use oxrtc_onvif::device_net::*;
use oxrtc_onvif::device_sys::*;
use oxrtc_onvif::device_time::*;
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::svc_caps::ServiceCaps;
use oxrtc_onvif::value::{Error, MAX_SCOPES};
use oxrtc_onvif::{media, media2};

#[test]
fn hostname_dns_ntp_and_gateway_round_trip() {
    request_back::<GetHostname>(&());
    let h = Hostname { from_dhcp: false, name: Some("cam-1".into()) };
    assert_eq!(response_back::<GetHostname>(&h), h);
    let none = Hostname { from_dhcp: true, name: None };
    assert_eq!(response_back::<GetHostname>(&none), none);
    let dns = Dns {
        from_dhcp: false,
        search_domain: vec!["lan".into()],
        servers: vec!["192.168.1.1".into(), "2001:db8::1".into()],
    };
    assert_eq!(response_back::<GetDns>(&dns), dns);
    let ntp = Ntp { from_dhcp: false, servers: vec!["10.0.0.1".into(), "pool.ntp.org".into()] };
    assert_eq!(response_back::<GetNtp>(&ntp), ntp);
    let gw = vec!["192.168.1.1".to_string(), "fe80::1".to_string()];
    assert_eq!(response_back::<GetNetworkDefaultGateway>(&gw), gw);
}

#[test]
fn network_interfaces_carry_the_hardware_address_and_the_addresses() {
    let ifs = vec![NetworkInterface {
        token: "eth0".into(),
        enabled: true,
        name: "eth0".into(),
        hw_address: "aa:bb:cc:dd:ee:ff".into(),
        mtu: Some(1500),
        ipv4: vec![("192.168.1.9".into(), 24)],
        dhcp: false,
    }];
    assert_eq!(response_back::<GetNetworkInterfaces>(&ifs), ifs);
}

#[test]
fn network_protocols_round_trip_and_drop_a_name_that_is_not_a_name() {
    let ps = vec![
        NetworkProtocol { name: "HTTP".into(), enabled: true, ports: vec![80, 8080] },
        NetworkProtocol { name: "RTSP".into(), enabled: true, ports: vec![554] },
    ];
    assert_eq!(response_back::<GetNetworkProtocols>(&ps), ps);
    let evil = vec![NetworkProtocol { name: "A><B".into(), enabled: true, ports: vec![] }];
    assert!(response_back::<GetNetworkProtocols>(&evil).is_empty());
}

#[test]
fn scopes_round_trip_and_the_edits_carry_their_items() {
    request_back::<GetScopes>(&());
    let list = ScopeList {
        scopes: vec![
            Scope { fixed: true, item: "onvif://www.onvif.org/type/video_encoder".into() },
            Scope { fixed: false, item: "onvif://www.onvif.org/name/cam & co".into() },
        ],
        truncated: false,
    };
    assert_eq!(response_back::<GetScopes>(&list), list);
    let items = vec!["onvif://www.onvif.org/location/lab".to_string()];
    assert_eq!(request_back::<AddScopes>(&items), items);
    assert_eq!(request_back::<SetScopes>(&items), items);
    assert_eq!(request_back::<RemoveScopes>(&items), items);
    assert_eq!(response_back::<RemoveScopes>(&items), items);
    response_back::<AddScopes>(&());
    response_back::<SetScopes>(&());
}

#[test]
fn the_scope_count_is_capped_and_said() {
    let scope = |i: usize| format!("<tt:ScopeDef>Fixed</tt:ScopeDef><tt:ScopeItem>onvif://s/{i}</tt:ScopeItem>");
    let at = |n: usize| {
        let inner: String = (0..n).map(|i| format!("<tds:Scopes>{}</tds:Scopes>", scope(i))).collect();
        body_of(&wrap(&format!("<tds:GetScopesResponse>{inner}</tds:GetScopesResponse>")))
    };
    let full = GetScopes::parse_response(&at(MAX_SCOPES)).unwrap();
    assert_eq!((full.scopes.len(), full.truncated), (MAX_SCOPES, false));
    let over = GetScopes::parse_response(&at(MAX_SCOPES + 1)).unwrap();
    assert_eq!((over.scopes.len(), over.truncated), (MAX_SCOPES, true));
}

fn wrap(body: &str) -> String {
    format!(
        r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:tt="http://www.onvif.org/ver10/schema" xmlns:tds="http://www.onvif.org/ver10/device/wsdl"><s:Body>{body}</s:Body></s:Envelope>"#
    )
}

#[test]
fn discovery_endpoint_wsdl_users_and_reboot_round_trip() {
    for m in [DiscoveryMode::Discoverable, DiscoveryMode::NonDiscoverable] {
        assert_eq!(response_back::<GetDiscoveryMode>(&m), m);
        assert_eq!(request_back::<SetDiscoveryMode>(&m), m);
    }
    response_back::<SetDiscoveryMode>(&());
    assert_eq!(response_back::<GetEndpointReference>(&"urn:uuid:1234".to_string()), "urn:uuid:1234");
    assert_eq!(
        response_back::<GetWsdlUrl>(&"http://www.onvif.org/Documents/".to_string()),
        "http://www.onvif.org/Documents/"
    );
    let users = vec![
        User { username: "admin".into(), level: "Administrator".into() },
        User { username: "viewer".into(), level: "User".into() },
    ];
    assert_eq!(response_back::<GetUsers>(&users), users);
    assert_eq!(response_back::<SystemReboot>(&"Rebooting in 30 seconds".to_string()), "Rebooting in 30 seconds");
}

#[test]
fn an_unknown_discovery_mode_is_an_error_naming_the_field() {
    let b = body_of(&wrap(
        "<tds:GetDiscoveryModeResponse><tds:DiscoveryMode>Sometimes</tds:DiscoveryMode></tds:GetDiscoveryModeResponse>",
    ));
    assert_eq!(
        GetDiscoveryMode::parse_response(&b),
        Err(Error::Invalid { field: "DiscoveryMode", value: "Sometimes".into() })
    );
    let none = body_of(&wrap("<tds:GetDiscoveryModeResponse/>"));
    assert_eq!(GetDiscoveryMode::parse_response(&none), Err(Error::Missing("DiscoveryMode")));
}

fn when(h: u32) -> DateTime {
    DateTime { year: 2026, month: 12, day: 15, hour: h, minute: 30, second: 5 }
}

#[test]
fn the_clock_round_trips_in_both_directions() {
    request_back::<GetSystemDateAndTime>(&());
    let t = SystemDateTime {
        date_time_type: Some("NTP".into()),
        daylight_savings: true,
        tz: Some("CET-1CEST,M3.5.0,M10.5.0/3".into()),
        utc: Some(when(10)),
        local: Some(when(11)),
    };
    assert_eq!(response_back::<GetSystemDateAndTime>(&t), t);
    // A request carries the UTC time and no local one; the clock module's
    // reader finds it under the Device namespace's `UTCDateTime`.
    let set = SystemDateTime {
        date_time_type: Some("Manual".into()),
        daylight_savings: false,
        tz: Some("UTC0".into()),
        utc: Some(when(8)),
        local: None,
    };
    assert_eq!(request_back::<SetSystemDateAndTime>(&set), set);
    response_back::<SetSystemDateAndTime>(&());
    assert_eq!(set.device_utc(), when(8).unix_as_utc());
}

#[test]
fn service_capabilities_flags_round_trip_for_the_three_services() {
    let caps = ServiceCaps {
        attrs: vec![("SnapshotUri".into(), "true".into()), ("Rotation".into(), "false".into())],
        groups: vec![
            ("ProfileCapabilities".into(), vec![("MaximumNumberOfProfiles".into(), "8".into())]),
            (
                "StreamingCapabilities".into(),
                vec![("RTSPStreaming".into(), "true".into()), ("RTPMulticast".into(), "false".into())],
            ),
        ],
    };
    request_back::<media2::GetServiceCapabilities>(&());
    assert_eq!(response_back::<media2::GetServiceCapabilities>(&caps), caps);
    assert_eq!(response_back::<media::GetServiceCapabilities>(&caps), caps);
    assert_eq!(response_back::<GetServiceCapabilities>(&caps), caps);
    assert_eq!(caps.attr("SnapshotUri"), Some("true"));
    assert_eq!(caps.group_attr("StreamingCapabilities", "RTSPStreaming"), Some("true"));
    assert_eq!(caps.group_attr("Nope", "x"), None);
    let b = body_of(&wrap("<tds:GetServiceCapabilitiesResponse/>"));
    assert_eq!(GetServiceCapabilities::parse_response(&b), Err(Error::Missing("Capabilities")));
}
