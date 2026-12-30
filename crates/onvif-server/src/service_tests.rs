#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::atomic::{AtomicI64, Ordering};

use oxrtc_onvif::clock::{DeviceClock, SystemDateTime};
use oxrtc_onvif::device::{DeviceInfo, GetDeviceInformation, GetServices};
use oxrtc_onvif::device_sys::{GetDiscoveryMode, GetUsers, SetDiscoveryMode};
use oxrtc_onvif::device_time::GetSystemDateAndTime;
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::wsse::{PasswordForm, build_header};
use oxrtc_onvif::xml::Limits as XmlLimits;

use super::*;
use crate::auth::Credential;
use crate::digest;

/// 2026-12-01T10:15:30Z.
const T: i64 = 1_796_120_130;

#[derive(Debug)]
struct Moving(AtomicI64);

impl Clock for Moving {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn secured() -> Settings {
    Settings {
        auth: AuthConfig {
            credential: Some(Credential { username: "admin".to_string(), password: "pw".to_string() }),
            ..AuthConfig::default()
        },
        ..Settings::default()
    }
}

fn device(settings: Settings) -> (DeviceService, Arc<Moving>) {
    let clock = Arc::new(Moving(AtomicI64::new(T)));
    (DeviceService::new(settings, clock.clone()), clock)
}

fn from(last: u8) -> Option<IpAddr> {
    Some(IpAddr::from([192, 168, 1, last]))
}

fn local() -> Option<SocketAddr> {
    Some(SocketAddr::from(([192, 168, 1, 2], 1984)))
}

fn post<O: Operation>(version: Version, req: &O::Request, header: Option<String>, last: u8) -> Request {
    let mut builder = EnvelopeBuilder::new(version).body_fragment(O::build_request(req));
    if let Some(h) = header {
        builder = builder.header_fragment(h);
    }
    Request {
        method: "POST".to_string(),
        target: "/onvif/device_service".to_string(),
        prefix: String::new(),
        headers: vec![(
            "Content-Type".to_string(),
            match version {
                Version::V11 => "text/xml; charset=utf-8".to_string(),
                Version::V12 => "application/soap+xml; charset=utf-8".to_string(),
            },
        )],
        body: builder.build().into_bytes(),
        peer: from(last),
        local: local(),
        secure: false,
    }
}

fn token(user: &str, pass: &str, form: PasswordForm, nonce: u8, at: i64) -> String {
    build_header(user, pass, form, &[nonce; 16], at, DeviceClock::ZERO)
}

fn envelope(r: &Response) -> Envelope {
    Envelope::parse(&r.body, XmlLimits::DEFAULT).unwrap()
}

fn fault_code(r: &Response) -> Option<String> {
    oxrtc_onvif::fault::Fault::parse(&envelope(r)).and_then(|f| f.subcode)
}

#[test]
fn an_open_device_answers_the_device_information_it_is_given() {
    let mut settings = Settings::default();
    settings.identity.serial = "SN-1".to_string();
    let (d, _) = device(settings);
    let r = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), None, 5));
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "application/soap+xml; charset=utf-8");
    let info = GetDeviceInformation::parse_response(&envelope(&r).body).unwrap();
    assert_eq!(
        info,
        DeviceInfo {
            manufacturer: "oxrtc".into(),
            model: "oxrtc".into(),
            firmware_version: "0".into(),
            serial_number: "SN-1".into(),
            hardware_id: "oxrtc".into()
        }
    );
}

#[test]
fn a_soap_11_request_is_answered_in_a_soap_11_envelope() {
    let (d, _) = device(Settings::default());
    let r = d.handle(&post::<GetDeviceInformation>(Version::V11, &(), None, 5));
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "text/xml; charset=utf-8");
    assert_eq!(envelope(&r).version, Version::V11);
}

#[test]
fn any_path_answers_because_the_operation_is_chosen_by_the_body() {
    let (d, _) = device(Settings::default());
    for target in ["/onvif/", "/onvif/x/y/z", "/onvif/media_service", "/anything?x=1"] {
        let mut req = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
        req.target = target.to_string();
        assert_eq!(d.handle(&req).status, 200, "{target}");
    }
}

#[test]
fn the_clock_is_the_hosts_and_needs_no_credential() {
    let (d, clock) = device(secured());
    let r = d.handle(&post::<GetSystemDateAndTime>(Version::V12, &(), None, 5));
    assert_eq!(r.status, 200);
    let sdt = GetSystemDateAndTime::parse_response(&envelope(&r).body).unwrap();
    assert_eq!(sdt.device_utc(), Some(T));
    clock.0.store(T + 3600, Ordering::SeqCst);
    let r = d.handle(&post::<GetSystemDateAndTime>(Version::V12, &(), None, 5));
    let sdt: SystemDateTime = GetSystemDateAndTime::parse_response(&envelope(&r).body).unwrap();
    assert_eq!(sdt.device_utc(), Some(T + 3600));
}

#[test]
fn the_other_operations_need_the_credential_and_offer_how() {
    let (d, _) = device(secured());
    let r = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), None, 5));
    assert_eq!(r.status, 401);
    assert_eq!(fault_code(&r).as_deref(), Some("ter:NotAuthorized"));
    let challenges: Vec<_> = r.headers.iter().filter(|(k, _)| k == "WWW-Authenticate").collect();
    assert_eq!(challenges.len(), 3, "{:?}", r.headers);
    let text = String::from_utf8_lossy(&r.body).to_string();
    assert!(!text.contains("pw"), "{text}");
}

#[test]
fn ws_security_digest_is_accepted_and_a_replay_is_not() {
    let (d, _) = device(secured());
    let h = token("admin", "pw", PasswordForm::Digest, 1, T);
    let r = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h.clone()), 5));
    assert_eq!(r.status, 200);
    let again = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h), 5));
    assert_eq!(again.status, 400, "the same nonce twice");
    assert_eq!(fault_code(&again).as_deref(), Some("wsse:FailedAuthentication"));
    let fresh = token("admin", "pw", PasswordForm::Digest, 2, T);
    assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(fresh), 5)).status, 200);
}

#[test]
fn a_created_ten_minutes_old_or_a_wrong_password_is_refused_with_the_same_fault() {
    let (d, _) = device(secured());
    let old = token("admin", "pw", PasswordForm::Digest, 3, T - 600);
    let wrong = token("admin", "nope", PasswordForm::Digest, 4, T);
    let user = token("root", "pw", PasswordForm::Digest, 5, T);
    let mut seen = Vec::new();
    for h in [old, wrong, user] {
        let r = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h), 5));
        assert_eq!(r.status, 400);
        seen.push(String::from_utf8_lossy(&r.body).to_string());
    }
    assert_eq!(seen[0], seen[1], "the answer does not say which part failed");
    assert_eq!(seen[1], seen[2]);
}

#[test]
fn password_text_is_accepted_unless_the_key_says_no() {
    let (d, _) = device(secured());
    let h = token("admin", "pw", PasswordForm::Text, 0, T);
    assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h.clone()), 5)).status, 200);
    let mut settings = secured();
    settings.auth.allow_password_text = false;
    let (d, _) = device(settings);
    assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h), 5)).status, 400);
}

fn authorization(r: &Response, algorithm: &str) -> String {
    let challenge = r
        .headers
        .iter()
        .filter(|(k, _)| k == "WWW-Authenticate")
        .map(|(_, v)| v.as_str())
        .find(|v| v.contains(algorithm))
        .unwrap();
    let nonce = challenge.split("nonce=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let hash = |text: &str| {
        use md5::{Digest as _, Md5};
        use sha2::Sha256;
        let bytes: Vec<u8> = if algorithm == "MD5" {
            Md5::digest(text.as_bytes()).to_vec()
        } else {
            Sha256::digest(text.as_bytes()).to_vec()
        };
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let ha1 = hash("admin:oxrtc:pw");
    let ha2 = hash("POST:/onvif/device_service");
    let response = hash(&format!("{ha1}:{nonce}:00000001:0a1b2c:auth:{ha2}"));
    format!(
        "Digest username=\"admin\", realm=\"oxrtc\", nonce=\"{nonce}\", uri=\"/onvif/device_service\", \
         algorithm={algorithm}, qop=auth, nc=00000001, cnonce=\"0a1b2c\", response=\"{response}\""
    )
}

#[test]
fn http_digest_works_end_to_end_with_either_hash() {
    for algorithm in ["SHA-256", "MD5"] {
        let (d, _) = device(secured());
        let first = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), None, 5));
        assert_eq!(first.status, 401);
        let mut retry = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
        retry.headers.push(("Authorization".to_string(), authorization(&first, algorithm)));
        let second = d.handle(&retry);
        assert_eq!(second.status, 200, "{algorithm}");
        assert_eq!(d.handle(&retry).status, 401, "the same header again is a replay of nc");
    }
}

#[test]
fn a_digest_nonce_older_than_five_minutes_is_answered_with_a_stale_challenge() {
    let (d, clock) = device(secured());
    let first = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), None, 5));
    let header = authorization(&first, "MD5");
    clock.0.store(T + 301, Ordering::SeqCst);
    let mut retry = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    retry.headers.push(("Authorization".to_string(), header));
    let r = d.handle(&retry);
    assert_eq!(r.status, 401);
    assert!(r.headers.iter().any(|(_, v)| v.contains("stale=true")), "{:?}", r.headers);
}

#[test]
fn a_digest_header_taken_from_another_address_is_refused() {
    let (d, _) = device(secured());
    let first = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), None, 5));
    let mut copied = post::<GetDeviceInformation>(Version::V12, &(), None, 6);
    copied.headers.push(("Authorization".to_string(), authorization(&first, "MD5")));
    assert_eq!(d.handle(&copied).status, 401);
}

#[test]
fn basic_is_accepted_and_a_wrong_one_is_a_401() {
    let (d, _) = device(secured());
    let mut ok = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    ok.headers.push(("authorization".to_string(), "Basic YWRtaW46cHc=".to_string()));
    assert_eq!(d.handle(&ok).status, 200);
    let mut bad = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    bad.headers.push(("Authorization".to_string(), "Basic YWRtaW46eA==".to_string()));
    assert_eq!(d.handle(&bad).status, 401);
}

#[test]
fn ten_wrong_passwords_block_the_address_for_a_minute_even_for_the_right_one() {
    let (d, clock) = device(secured());
    for i in 0..10u8 {
        let h = token("admin", "nope", PasswordForm::Digest, i, T);
        assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h), 5)).status, 400, "attempt {i}");
    }
    let right = token("admin", "pw", PasswordForm::Digest, 100, T);
    let blocked = d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(right), 5));
    assert_eq!(blocked.status, 429);
    assert!(blocked.headers.iter().any(|(k, v)| k == "Retry-After" && v == "60"), "{:?}", blocked.headers);
    let other = token("admin", "pw", PasswordForm::Digest, 101, T);
    assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(other), 6)).status, 200);
    clock.0.store(T + 61, Ordering::SeqCst);
    let later = token("admin", "pw", PasswordForm::Digest, 102, T + 61);
    assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(later), 5)).status, 200);
}

#[test]
fn a_pre_auth_flood_is_not_counted_and_does_not_block() {
    let (d, _) = device(secured());
    for _ in 0..30 {
        assert_eq!(d.handle(&post::<GetSystemDateAndTime>(Version::V12, &(), None, 5)).status, 200);
    }
    let h = token("admin", "pw", PasswordForm::Digest, 9, T);
    assert_eq!(d.handle(&post::<GetDeviceInformation>(Version::V12, &(), Some(h), 5)).status, 200);
}

#[test]
fn the_body_is_bounded_to_64_kib() {
    let (d, _) = device(Settings::default());
    let mut req = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    req.body = vec![b' '; 64 * 1024 + 1];
    assert_eq!(d.handle(&req).status, 413);
    req.body = vec![b' '; 2 * 1024 * 1024];
    assert_eq!(d.handle(&req).status, 413, "go2rtc accepts two MiB");
    let mut padded = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    padded.body.extend(vec![b' '; 64 * 1024 - padded.body.len()]);
    assert_eq!(padded.body.len(), 64 * 1024);
    assert_eq!(d.handle(&padded).status, 200, "exactly the bound is allowed");
}

#[test]
fn a_request_that_is_not_soap_is_a_fault_not_a_crash() {
    let (d, _) = device(Settings::default());
    for body in [
        "",
        "not xml",
        "<a/>",
        "<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\"/>",
        "<!DOCTYPE x [<!ENTITY e \"x\">]><x/>",
    ] {
        let mut req = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
        req.body = body.as_bytes().to_vec();
        let r = d.handle(&req);
        assert_eq!(r.status, 400, "{body}");
        assert_eq!(fault_code(&r).as_deref(), Some("ter:InvalidArgVal"));
    }
}

#[test]
fn an_empty_post_without_a_credential_is_the_challenge_not_a_fault_about_the_body() {
    // curl --digest, and every client that probes before it signs, sends the
    // first request with no body: the 401 is what tells it how to sign.
    let (d, _) = device(secured());
    let mut probe = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    probe.body = Vec::new();
    let r = d.handle(&probe);
    assert_eq!(r.status, 401);
    assert!(r.headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("www-authenticate") && v.starts_with("Digest")));
    // A caller that has signed gets the fault about its body, and one that
    // signed wrongly the 401 again.
    probe.headers.push(("authorization".to_string(), "Basic YWRtaW46cHc=".to_string()));
    assert_eq!(d.handle(&probe).status, 400);
    probe.headers.pop();
    probe.headers.push(("authorization".to_string(), "Basic YWRtaW46eA==".to_string()));
    assert_eq!(d.handle(&probe).status, 401);
}

#[test]
fn an_unknown_operation_or_service_is_a_soap_fault_not_text_plain() {
    let (d, _) = device(Settings::default());
    let body = |ns: &str, op: &str| {
        EnvelopeBuilder::new(Version::V12).body_fragment(format!("<x:{op} xmlns:x=\"{ns}\"/>")).build().into_bytes()
    };
    for (namespace, op) in [
        ("http://www.onvif.org/ver10/device/wsdl", "FactoryReset"),
        ("http://www.onvif.org/ver10/media/wsdl", "GetProfiles"),
        ("http://www.onvif.org/ver20/imaging/wsdl", "GetImagingSettings"),
        ("urn:unknown", "Anything"),
    ] {
        let mut req = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
        req.body = body(namespace, op);
        let r = d.handle(&req);
        assert_eq!(r.status, 400, "{op}");
        assert_eq!(r.content_type, "application/soap+xml; charset=utf-8");
        assert_eq!(fault_code(&r).as_deref(), Some("ter:ActionNotSupported"), "{op}");
    }
}

#[test]
fn a_service_that_is_not_run_does_not_list_its_streams_to_an_anonymous_caller() {
    let (d, _) = device(secured());
    let mut req = post::<GetDeviceInformation>(Version::V12, &(), None, 5);
    req.body = EnvelopeBuilder::new(Version::V12)
        .body_fragment("<x:GetProfiles xmlns:x=\"http://www.onvif.org/ver10/media/wsdl\"/>")
        .build()
        .into_bytes();
    assert_eq!(d.handle(&req).status, 401);
}

#[test]
fn a_get_says_what_the_endpoint_is_and_other_methods_are_refused() {
    let (d, _) = device(secured());
    let mut get = Request { method: "GET".to_string(), target: "/onvif/".to_string(), ..Request::default() };
    let r = d.handle(&get);
    assert_eq!(r.status, 200);
    assert!(String::from_utf8_lossy(&r.body).contains("ONVIF"));
    get.method = "DELETE".to_string();
    let r = d.handle(&get);
    assert_eq!(r.status, 405);
    assert!(r.headers.iter().any(|(k, _)| k == "Allow"));
}

#[test]
fn services_are_advertised_under_the_host_the_caller_used() {
    let (d, _) = device(Settings::default());
    let mut req = post::<GetServices>(Version::V12, &false, None, 5);
    req.headers.push(("Host".to_string(), "cam.lan:8080".to_string()));
    let r = d.handle(&req);
    let list = GetServices::parse_response(&envelope(&r).body).unwrap();
    assert_eq!(list.xaddr("http://www.onvif.org/ver10/device/wsdl"), Some("http://cam.lan:8080/onvif/device_service"));
}

#[test]
fn services_are_advertised_under_the_base_path_the_server_is_mounted_on() {
    let (d, _) = device(Settings::default());
    let mut req = post::<GetServices>(Version::V12, &false, None, 5);
    req.headers.push(("Host".to_string(), "cam.lan:8080".to_string()));
    req.prefix = "/oxrtc".to_string();
    let list = GetServices::parse_response(&envelope(&d.handle(&req)).body).unwrap();
    let want = "http://cam.lan:8080/oxrtc/onvif/device_service";
    assert_eq!(list.xaddr("http://www.onvif.org/ver10/device/wsdl"), Some(want));
}

#[test]
fn a_hostile_host_header_is_never_written_into_an_answer() {
    let (d, _) = device(Settings::default());
    for host in
        ["<script>alert(1)</script>", "a b", "x\"y", "evil.example/../..", "[::1", "h:99999999", &"a".repeat(300)]
    {
        let mut req = post::<GetServices>(Version::V12, &false, None, 5);
        req.headers.push(("Host".to_string(), host.to_string()));
        let r = d.handle(&req);
        assert_eq!(r.status, 200);
        let text = String::from_utf8_lossy(&r.body);
        assert!(text.contains("http://192.168.1.2:1984/onvif/device_service"), "{host}: {text}");
        assert!(!text.contains("script") && !text.contains("evil"), "{host}");
    }
}

#[test]
fn onvif_host_overrides_the_callers_host_and_takes_the_listening_port() {
    let (d, _) = device(Settings { host: Some("nvr.example.org".to_string()), ..Settings::default() });
    let mut req = post::<GetServices>(Version::V12, &false, None, 5);
    req.headers.push(("Host".to_string(), "other:1".to_string()));
    let r = d.handle(&req);
    let list = GetServices::parse_response(&envelope(&r).body).unwrap();
    assert_eq!(
        list.xaddr("http://www.onvif.org/ver10/device/wsdl"),
        Some("http://nvr.example.org:1984/onvif/device_service")
    );
}

#[test]
fn discovery_mode_is_held_and_users_name_the_credential_without_its_secret() {
    let (d, _) = device(secured());
    let auth = || Some(token("admin", "pw", PasswordForm::Text, 0, T));
    let r = d.handle(&post::<GetDiscoveryMode>(Version::V12, &(), auth(), 5));
    assert_eq!(GetDiscoveryMode::parse_response(&envelope(&r).body).unwrap(), DiscoveryMode::Discoverable);
    let set = post::<SetDiscoveryMode>(Version::V12, &DiscoveryMode::NonDiscoverable, auth(), 5);
    assert_eq!(d.handle(&set).status, 200);
    assert!(!d.discoverable());
    let r = d.handle(&post::<GetUsers>(Version::V12, &(), auth(), 5));
    let users = GetUsers::parse_response(&envelope(&r).body).unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].username, "admin");
    assert!(!String::from_utf8_lossy(&r.body).contains("pw"));
}

#[test]
fn the_authenticator_can_be_asked_whether_the_device_is_open() {
    assert!(device(Settings::default()).0.authenticator().is_open());
    assert!(!device(secured()).0.authenticator().is_open());
    let _ = digest::MAX_AUTHORIZATION;
}
