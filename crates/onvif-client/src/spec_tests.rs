// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn parse(text: &str) -> Result<OnvifTarget, SpecError> {
    OnvifTarget::parse(&SourceSpec::parse(text).unwrap())
}

fn ok(text: &str) -> OnvifTarget {
    parse(text).unwrap()
}

fn message(text: &str) -> String {
    parse(text).unwrap_err().to_string()
}

/// Every example go2rtc's own `internal/streams/README.md` and README give for the scheme.
#[test]
fn go2rtcs_own_examples_are_read() {
    let cases = [
        ("onvif://admin:password@192.168.10.90?subtype=MediaProfile00000", "192.168.10.90", None, "MediaProfile00000"),
        ("onvif://admin:password@192.168.10.91:2020?subtype=profile_1", "192.168.10.91", Some(2020), "profile_1"),
        ("onvif://admin:password@192.168.10.92:8000?subtype=000", "192.168.10.92", Some(8000), ""),
        ("onvif://admin:password@192.168.10.95:80?subtype=PROFILE_000", "192.168.10.95", None, "PROFILE_000"),
    ];
    for (text, host, port, token) in cases {
        let target = ok(text);
        assert_eq!(target.device_url().host_str(), Some(host), "{text}");
        assert_eq!(target.device_url().port(), port, "{text}");
        assert_eq!(target.device_url().path(), DEFAULT_PATH, "{text}");
        assert_eq!(target.credentials().unwrap().user(), "admin");
        assert_eq!(target.credentials().unwrap().password(), "password");
        match (&target.selector, token) {
            (Selector::Token(t), expected) => assert_eq!(t, expected),
            (Selector::Index(0), "") => {}
            (other, _) => panic!("{text}: {other:?}"),
        }
    }
    let plain = ok("onvif://admin:password@192.168.1.123");
    assert_eq!(plain.selector, Selector::First);
    assert!(!plain.snapshot);
    assert_eq!(plain.device_url().as_str(), "http://192.168.1.123/onvif/device_service");
}

#[test]
fn snapshot_is_a_bare_word_or_a_value_that_is_not_off() {
    assert!(ok("onvif://u:p@h?subtype=MediaProfile00000&snapshot").snapshot);
    assert!(ok("onvif://u:p@h?snapshot").snapshot);
    assert!(ok("onvif://u:p@h?snapshot=1").snapshot);
    assert!(!ok("onvif://u:p@h?snapshot=0").snapshot);
    assert!(!ok("onvif://u:p@h?snapshot=false").snapshot);
    assert!(!ok("onvif://u:p@h?subtype=1").snapshot);
}

#[test]
fn a_number_is_an_index_and_anything_else_a_token() {
    assert_eq!(ok("onvif://h?subtype=0").selector, Selector::Index(0));
    assert_eq!(ok("onvif://h?subtype=2").selector, Selector::Index(2));
    assert_eq!(ok("onvif://h?subtype=001").selector, Selector::Index(1));
    assert_eq!(ok("onvif://h?subtype=").selector, Selector::Index(0));
    assert_eq!(ok("onvif://h?subtype=1234567").selector, Selector::Token("1234567".into()));
    assert_eq!(ok("onvif://h?subtype=profile%201").selector, Selector::Token("profile 1".into()));
    assert_eq!(ok("onvif://h?subtype=-1").selector, Selector::Token("-1".into()));
}

#[test]
fn the_device_service_path_is_the_one_written() {
    assert_eq!(ok("onvif://h:8080/onvif/device").device_url().path(), "/onvif/device");
    assert_eq!(ok("onvif://h/").device_url().path(), DEFAULT_PATH);
    assert_eq!(
        ok("onvif://h:2020/onvif/device_service?subtype=profile_2").device_url().path(),
        "/onvif/device_service"
    );
}

#[test]
fn onvifs_is_the_device_service_over_tls() {
    let target = ok("onvifs://admin:pw@cam.example:8443#verify");
    assert_eq!(target.device_url().as_str(), "https://cam.example:8443/onvif/device_service");
    assert!(target.verify && !target.insecure);
    assert!(ok("onvifs://h#insecure").insecure);
    assert!(message("onvif://h#verify").contains("onvifs://"));
    assert!(message("onvifs://h#verify#insecure").contains("contradict"));
}

#[test]
fn credentials_are_percent_decoded_and_stay_off_the_device_url() {
    let target = ok("onvif://ad%40min:p%3Aw%2Fd%40@10.0.0.9:80");
    let credentials = target.credentials().unwrap();
    assert_eq!((credentials.user(), credentials.password()), ("ad@min", "p:w/d@"));
    assert!(!target.device_url().as_str().contains('@'));
    assert!(ok("onvif://10.0.0.9").credentials().is_none());
    assert!(message("onvif://a:%FF@10.0.0.9").contains("UTF-8"));
}

#[test]
fn the_profile_option_names_a_kind_an_index_or_a_token() {
    assert_eq!(ok("onvif://h#profile=main").selector, Selector::Kind(ProfileKind::Main));
    assert_eq!(ok("onvif://h#profile=sub").selector, Selector::Kind(ProfileKind::Sub));
    assert_eq!(ok("onvif://h#profile=best").selector, Selector::Kind(ProfileKind::Best));
    assert_eq!(ok("onvif://h#profile=lowest").selector, Selector::Kind(ProfileKind::Lowest));
    assert_eq!(ok("onvif://h#profile=1").selector, Selector::Index(1));
    assert_eq!(ok("onvif://h#profile=Profile_1").selector, Selector::Token("Profile_1".into()));
    assert!(message("onvif://h#profile=").contains("needs a value"));
    assert!(message("onvif://h?subtype=1#profile=sub").contains("both"));
}

#[test]
fn resolve_and_timeout_are_read_and_the_rest_is_passed_on() {
    assert_eq!(ok("onvif://h").resolve, ResolveMode::Connect);
    assert_eq!(ok("onvif://h#resolve=connect").resolve, ResolveMode::Connect);
    assert_eq!(ok("onvif://h#resolve=once").resolve, ResolveMode::Once);
    assert!(message("onvif://h#resolve=sometimes").contains("connect or once"));

    let target = ok("onvif://h#timeout=30#backchannel=1#profile=sub#resolve=once#media=video#insecure");
    assert_eq!(target.timeout, Some(Duration::from_secs(30)));
    let keys: Vec<&str> = target.forwarded().iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["timeout", "backchannel", "media", "insecure"]);
    assert!(ok("onvif://h").timeout.is_none());
    assert!(message("onvif://h#timeout=0").contains("#timeout"));
    assert!(message("onvif://h#timeout=nine").contains("#timeout"));
}

#[test]
fn what_is_not_an_address_is_refused_without_quoting_it() {
    for text in ["onvif://", "onvif://:80", "onvif://u:secretpw@", "onvif://h:99999", "onvif://u:secretpw@h:port"] {
        let error = message(text);
        assert!(!error.contains("secretpw"), "{text}: {error}");
        assert!(parse(text).is_err(), "{text}");
    }
    assert!(message(&format!("onvif://h?subtype={}", "t".repeat(MAX_TOKEN_LEN + 1))).contains("token longer"));
    assert!(OnvifTarget::parse(&SourceSpec::parse("rtsp://h").unwrap()).is_err());
}

#[test]
fn an_ipv6_literal_is_a_host() {
    let target = ok("onvif://u:p@[fe80::1]:8000?subtype=0");
    assert_eq!(target.device_url().host_str(), Some("[fe80::1]"));
    assert_eq!(target.device_url().port(), Some(8000));
}

#[test]
fn the_debug_text_never_shows_the_password() {
    let target = ok("onvif://admin:hunter2zz@10.0.0.9:80?subtype=Profile#timeout=9#backchannel=hunter2zz");
    let debug = format!("{target:?}");
    assert!(!debug.contains("hunter2zz"), "{debug}");
    assert!(debug.contains("10.0.0.9"));
}

#[test]
fn a_profile_can_be_chosen_by_codec() {
    assert_eq!(ok("onvif://h#profile=h264").selector, Selector::Kind(ProfileKind::H264));
    assert_eq!(ok("onvif://h#profile=h265").selector, Selector::Kind(ProfileKind::H265));
    assert_eq!(ok("onvif://h#profile=mjpeg").selector, Selector::Kind(ProfileKind::Mjpeg));
}

#[test]
fn a_token_fragment_is_a_token_even_when_it_is_digits() {
    assert_eq!(ok("onvif://h#token=1").selector, Selector::Token("1".into()));
    assert_eq!(ok("onvif://h#token=a%20b%23c").selector, Selector::Token("a b#c".into()));
    assert!(parse("onvif://h#token=").is_err());
    assert!(parse("onvif://h?subtype=a#token=b").is_err());
    assert!(parse("onvif://h#profile=main#token=b").is_err());
    // It is read here, not passed to the stream it resolves to.
    assert!(ok("onvif://h#token=a").forwarded().is_empty());
}

#[test]
fn all_profiles_takes_every_profile_and_so_chooses_none() {
    assert!(ok("onvif://h#profiles=all").all_profiles);
    assert!(!ok("onvif://h").all_profiles);
    assert!(parse("onvif://h#profiles=some").is_err());
    assert!(parse("onvif://h#profiles=all#profile=sub").is_err());
    assert!(parse("onvif://h?subtype=2#profiles=all").is_err());
    assert!(ok("onvif://h#profiles=all").forwarded().is_empty());
}

#[test]
fn the_host_policy_is_the_devices_unless_the_user_says_otherwise() {
    assert_eq!(ok("onvif://h").host, HostPolicy::Device);
    assert_eq!(ok("onvif://h#host=keep").host, HostPolicy::Keep);
    assert_eq!(ok("onvif://h#host=Encoder.Lan").host, HostPolicy::Named("encoder.lan".into()));
    assert_eq!(ok("onvif://h#host=10.1.2.3").host, HostPolicy::Named("10.1.2.3".into()));
    for bad in ["onvif://h#host=", "onvif://h#host=a%20b", "onvif://h#host=a/b", "onvif://h#host=u@x"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert!(ok("onvif://h#host=keep").forwarded().is_empty());
}
