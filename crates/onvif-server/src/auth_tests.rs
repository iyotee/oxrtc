#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_onvif::xml::QName;

use super::*;

fn op(namespace: &str, local: &str) -> QName {
    QName { ns: Some(namespace.to_string()), local: local.to_string() }
}

fn auth(config: AuthConfig) -> Authenticator {
    Authenticator::new(config, &Limits::DEFAULT)
}

fn secured() -> AuthConfig {
    AuthConfig {
        credential: Some(Credential { username: "admin".to_string(), password: "pw".to_string() }),
        ..AuthConfig::default()
    }
}

fn attempt<'a>(operation: &'a QName, authorization: Option<&'a str>) -> Attempt<'a> {
    Attempt {
        operation,
        header: &[],
        authorization,
        method: "POST",
        target: "/onvif/device_service",
        peer: Some(IpAddr::from([192, 168, 1, 9])),
        now: 1000,
    }
}

#[test]
fn only_the_pre_auth_operations_of_the_core_specification_need_no_credential() {
    for local in ["GetSystemDateAndTime", "GetServices", "GetCapabilities", "GetWsdlUrl", "GetServiceCapabilities"] {
        assert!(is_pre_auth(&op(ns::TDS, local)), "{local}");
    }
    for namespace in [ns::TRT, ns::TR2, ns::TIMG, ns::TEV, ns::TPTZ] {
        assert!(is_pre_auth(&op(namespace, "GetServiceCapabilities")), "{namespace}");
    }
    for (namespace, local) in [
        (ns::TDS, "GetDeviceInformation"),
        (ns::TDS, "GetUsers"),
        (ns::TDS, "GetScopes"),
        (ns::TDS, "GetHostname"),
        (ns::TDS, "SystemReboot"),
        (ns::TRT, "GetProfiles"),
        (ns::TRT, "GetStreamUri"),
        (ns::TR2, "GetProfiles"),
        // A pre-authentication name in the wrong service.
        (ns::TRT, "GetSystemDateAndTime"),
        (ns::TEV, "GetServices"),
        ("urn:other", "GetServiceCapabilities"),
    ] {
        assert!(!is_pre_auth(&op(namespace, local)), "{namespace} {local}");
    }
    assert!(!is_pre_auth(&QName { ns: None, local: "GetSystemDateAndTime".to_string() }));
}

#[test]
fn a_device_with_no_credential_is_open() {
    let a = auth(AuthConfig::default());
    assert!(a.is_open());
    assert_eq!(a.check(&attempt(&op(ns::TDS, "GetUsers"), None)), Verdict::Open);
}

#[test]
fn a_pre_auth_operation_is_answered_whatever_the_header_says() {
    let a = auth(secured());
    let o = op(ns::TDS, "GetSystemDateAndTime");
    assert_eq!(a.check(&attempt(&o, None)), Verdict::PreAuth);
    assert_eq!(a.check(&attempt(&o, Some("Basic bm9wZTpub3Bl"))), Verdict::PreAuth);
}

#[test]
fn basic_is_checked_in_full_and_can_be_turned_off() {
    let a = auth(secured());
    let o = op(ns::TDS, "GetUsers");
    // admin:pw
    assert_eq!(a.check(&attempt(&o, Some("Basic YWRtaW46cHc="))), Verdict::Granted(Scheme::Basic));
    assert_eq!(a.check(&attempt(&o, Some("basic YWRtaW46cHc="))), Verdict::Granted(Scheme::Basic));
    for wrong in
        ["Basic YWRtaW46cHc", "Basic YWRtaW46cHd4", "Basic cm9vdDpwdw==", "Basic !!!", "Basic", "Basic YWRtaW4="]
    {
        let Verdict::Denied(d) = a.check(&attempt(&o, Some(wrong))) else { panic!("{wrong} was not denied") };
        assert_eq!(d.status, 401, "{wrong}");
        assert!(d.challenges.iter().any(|c| c.starts_with("Basic ")), "{wrong}");
    }
    let off = auth(AuthConfig { allow_basic: false, ..secured() });
    let Verdict::Denied(d) = off.check(&attempt(&o, Some("Basic YWRtaW46cHc="))) else { panic!("granted") };
    assert!(d.challenges.iter().all(|c| c.starts_with("Digest ")), "no Basic offered: {:?}", d.challenges);
}

#[test]
fn no_credential_at_all_is_a_401_that_offers_digest_first_then_basic() {
    let a = auth(secured());
    let Verdict::Denied(d) = a.check(&attempt(&op(ns::TRT, "GetProfiles"), None)) else { panic!("granted") };
    assert_eq!(d.status, 401);
    assert_eq!(d.challenges.len(), 3);
    assert!(
        d.challenges[0].contains("MD5") && d.challenges[1].contains("SHA-256") && d.challenges[2].starts_with("Basic")
    );
    assert_eq!(d.fault.subcode.as_deref(), Some("ter:NotAuthorized"));
    assert_eq!(d.retry_after, None);
}

#[test]
fn asking_for_a_challenge_is_not_a_failed_attempt() {
    let a = auth(secured());
    let o = op(ns::TDS, "GetUsers");
    for _ in 0..50 {
        let Verdict::Denied(d) = a.check(&attempt(&o, None)) else { panic!("granted") };
        assert_eq!(d.status, 401, "never 429 for a client that has not tried a credential");
    }
}

#[test]
fn the_credential_never_reaches_a_debug_print() {
    let text = format!("{:?}", secured());
    assert!(text.contains("admin") && !text.contains("pw\""), "{text}");
}
