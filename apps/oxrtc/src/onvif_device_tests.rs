#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_api::config::parse;
use oxrtc_api::{OnvifContext, OnvifDevice, OnvifRequest};

use super::*;

fn config(yaml: &str) -> Config {
    parse(yaml).unwrap().0
}

const GET_INFO: &str = r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/></s:Body></s:Envelope>"#;

fn call(device: &Device, authorization: Option<&str>) -> OnvifResponse {
    let mut headers = vec![("Content-Type".to_owned(), "application/soap+xml".to_owned())];
    if let Some(a) = authorization {
        headers.push(("Authorization".to_owned(), a.to_owned()));
    }
    device.handle(OnvifRequest {
        method: "POST".into(),
        target: "/onvif/device_service".into(),
        prefix: String::new(),
        headers,
        body: GET_INFO.as_bytes().to_vec().into(),
        context: OnvifContext { peer: Some("192.168.1.9:5000".parse().unwrap()), local: None, secure: false },
    })
}

fn open() -> Auth {
    Auth::Unauthenticated
}

fn credentials() -> Auth {
    Auth::Credentials { basic: Some(("api".into(), "apipw".into())), bearer: None }
}

#[test]
fn the_apis_basic_pair_is_the_devices_unless_the_section_sets_its_own() {
    let c = config("api:\n  username: api\n  password: apipw\n");
    let device = build(&c, &credentials(), None).unwrap().unwrap();
    assert_eq!(call(&device, None).status, 401);
    // api:apipw
    assert_eq!(call(&device, Some("Basic YXBpOmFwaXB3")).status, 200);
    let c = config("api:\n  username: api\n  password: apipw\nonvif:\n  username: cam\n  password: camw\n");
    let device = build(&c, &credentials(), None).unwrap().unwrap();
    assert_eq!(call(&device, Some("Basic YXBpOmFwaXB3")).status, 401, "the API's pair no longer opens it");
    // cam:camw
    assert_eq!(call(&device, Some("Basic Y2FtOmNhbXc=")).status, 200);
}

#[test]
fn a_device_with_no_credential_is_never_open_behind_an_api_that_has_one() {
    let token_only = Auth::Credentials { basic: None, bearer: Some("t".into()) };
    let c = config("api:\n  token: t\n");
    assert!(build(&c, &token_only, None).unwrap().is_none(), "not served, and said so");
    let c = config("api:\n  token: t\nonvif:\n  enabled: true\n");
    let error = build(&c, &token_only, None).err().unwrap().to_string();
    assert!(error.contains("onvif.username"), "{error}");
}

#[test]
fn an_open_api_makes_an_open_device_and_enabled_false_serves_nothing() {
    let c = config("api:\n  allow_unauthenticated: true\n");
    let device = build(&c, &open(), None).unwrap().unwrap();
    assert_eq!(call(&device, None).status, 200);
    let c = config("api:\n  allow_unauthenticated: true\nonvif:\n  enabled: false\n");
    assert!(build(&c, &open(), None).unwrap().is_none());
}

#[test]
fn the_serial_follows_the_configuration_not_the_address() {
    let c = config("api:\n  allow_unauthenticated: true\n");
    let a = build(&c, &open(), Some(Path::new("/etc/a.yaml"))).unwrap().unwrap();
    let b = build(&c, &open(), Some(Path::new("/etc/b.yaml"))).unwrap().unwrap();
    let text = |d: &Device| String::from_utf8_lossy(&call(d, None).body).into_owned();
    let (ta, tb) = (text(&a), text(&b));
    assert_ne!(ta, tb);
    assert!(ta.contains(env!("CARGO_PKG_VERSION")), "the firmware is the release: {ta}");
    let set = config("api:\n  allow_unauthenticated: true\nonvif:\n  serial: FIXED-1\n  manufacturer: Acme\n");
    let d = build(&set, &open(), None).unwrap().unwrap();
    let t = text(&d);
    assert!(t.contains("FIXED-1") && t.contains("Acme"), "{t}");
}

#[test]
fn a_start_warns_of_basic_on_the_network_and_of_an_rtsp_pair_that_differs() {
    let pair = Credential { username: "api".into(), password: "apipw".into() };
    let said = |yaml: &str| warnings(&config(yaml), &pair);
    assert!(said("api:\n  listen: 127.0.0.1:1984\n").is_empty());
    let lan = said("api:\n  listen: \":1984\"\n");
    assert!(lan.len() == 1 && lan[0].contains("Basic"), "{lan:?}");
    assert_eq!(said("api:\n  listen: 127.0.0.1:1984\nonvif:\n  listen: 0.0.0.0:8899\n").len(), 1);
    let other = said("api:\n  listen: 127.0.0.1:1984\nrtsp:\n  username: viewer\n  password: v\n");
    assert!(other.len() == 1 && other[0].contains("rtsp."), "{other:?}");
    assert!(said("api:\n  listen: 127.0.0.1:1984\nrtsp:\n  username: api\n  password: apipw\n").is_empty());
}

#[test]
fn the_responses_carry_the_devices_content_type_and_challenges() {
    let c = config("api:\n  username: api\n  password: apipw\n");
    let device = build(&c, &credentials(), None).unwrap().unwrap();
    let r = call(&device, None);
    assert!(r.headers.iter().any(|(k, v)| k == "Content-Type" && v.starts_with("application/soap+xml")));
    assert_eq!(r.headers.iter().filter(|(k, _)| k == "WWW-Authenticate").count(), 3);
}
