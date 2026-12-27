use crate::url::RtmpUrl;

fn parse(raw: &str) -> RtmpUrl {
    RtmpUrl::parse(raw).unwrap_or_else(|e| panic!("{raw:?}: {e}"))
}

#[test]
fn plain_rtmp_has_no_tls_policy() {
    let u = parse("rtmp://host/app/key");
    assert_eq!(u.tls_policy().unwrap(), None);
}

#[test]
fn plain_rtmp_refuses_tls_options() {
    assert!(parse("rtmp://host/app/key#verify").tls_policy().is_err());
    assert!(parse("rtmp://host/app/key#insecure").tls_policy().is_err());
    assert!(parse(&format!("rtmp://host/app/key#fingerprint=sha256:{}", "ab".repeat(32))).tls_policy().is_err());
}

#[test]
fn rtmps_verifies_a_name_by_default_and_not_an_ip() {
    let name = parse("rtmps://a.rtmp.youtube.com/live2/key");
    let policy = name.tls_policy().unwrap().unwrap();
    assert!(policy.verify());
    assert_eq!(policy.pin(), None);

    let ip = parse("rtmps://192.0.2.10/live/key");
    let policy = ip.tls_policy().unwrap().unwrap();
    assert!(!policy.verify());
    assert_eq!(policy.pin(), None);
}

#[test]
fn verify_forces_checking_an_ip_and_insecure_turns_it_off_for_a_name() {
    let ip_verify = parse("rtmps://192.0.2.10/live/key#verify");
    assert!(ip_verify.tls_policy().unwrap().unwrap().verify());

    let name_insecure = parse("rtmps://camera.example/live/key#insecure");
    assert!(!name_insecure.tls_policy().unwrap().unwrap().verify());
}

#[test]
fn verify_and_insecure_together_are_refused() {
    assert!(parse("rtmps://host/app/key#verify#insecure").tls_policy().is_err());
}

#[test]
fn fingerprint_pins_regardless_of_the_host_kind() {
    let digest = "ab".repeat(32);
    let name = parse(&format!("rtmps://camera.example/app/key#fingerprint=sha256:{digest}"));
    let policy = name.tls_policy().unwrap().unwrap();
    assert!(!policy.verify());
    assert!(policy.pin().is_some());

    let ip = parse(&format!("rtmps://192.0.2.10/app/key#fingerprint=sha256:{digest}"));
    let policy = ip.tls_policy().unwrap().unwrap();
    assert!(!policy.verify());
    assert!(policy.pin().is_some());
}

#[test]
fn fingerprint_with_verify_or_insecure_is_refused() {
    let digest = "ab".repeat(32);
    assert!(parse(&format!("rtmps://host/app/key#fingerprint=sha256:{digest}#verify")).tls_policy().is_err());
    assert!(parse(&format!("rtmps://host/app/key#fingerprint=sha256:{digest}#insecure")).tls_policy().is_err());
}

#[test]
fn rtmpx_never_verifies_and_refuses_verify_or_fingerprint() {
    let name = parse("rtmpx://camera.example/app/key");
    let policy = name.tls_policy().unwrap().unwrap();
    assert!(!policy.verify());
    assert_eq!(policy.pin(), None);

    let ip = parse("rtmpx://192.0.2.10/app/key");
    assert!(!ip.tls_policy().unwrap().unwrap().verify());

    assert!(parse("rtmpx://host/app/key#verify").tls_policy().is_err());
    let digest = "ab".repeat(32);
    assert!(parse(&format!("rtmpx://host/app/key#fingerprint=sha256:{digest}")).tls_policy().is_err());
}

#[test]
fn rtmpx_accepts_insecure_as_a_no_op() {
    let u = parse("rtmpx://host/app/key#insecure");
    let policy = u.tls_policy().unwrap().unwrap();
    assert!(!policy.verify());
}
