use super::*;

#[test]
fn api_username_and_password_is_a_user_with_every_action_on_the_api_protocols() {
    let user = api_password("admin", "s3cret").unwrap();
    assert_eq!((user.name(), user.origin(), user.is_any()), ("admin", Origin::Legacy, false));
    for action in Action::ALL {
        for protocol in API_PROTOCOLS {
            assert!(user.rules().find(action, "cam1", protocol).is_some(), "{action:?} {protocol:?}");
        }
        for protocol in [Protocol::Rtsp, Protocol::Rtmp, Protocol::Srt, Protocol::Moq] {
            assert!(user.rules().find(action, "cam1", protocol).is_none(), "{action:?} {protocol:?}");
        }
    }
}

#[test]
fn the_token_is_a_user_named_token_whose_credential_is_the_string() {
    let user = api_token("abc123").unwrap();
    assert_eq!(user.name(), "token");
    assert!(matches!(user.credential(), Credential::Token(_)));
    assert!(user.secret().unwrap().matches("", b"abc123") && !user.secret().unwrap().matches("", b"abc124"));
}

#[test]
fn a_legacy_password_is_a_literal_even_when_it_looks_like_a_hash() {
    let user = api_password("admin", "sha256:not-a-hash").unwrap();
    let secret = user.secret().unwrap();
    assert_eq!(secret.kind(), crate::credential::SecretKind::Plain);
    assert!(secret.matches("admin", b"sha256:not-a-hash"));
    let colon = api_password("admin", "a:b c-é").unwrap();
    assert!(colon.secret().unwrap().matches("admin", "a:b c-é".as_bytes()), "no charset limit, as in 0.3.0");
}

#[test]
fn rtsp_credentials_read_and_play_back_over_rtsp_only() {
    let user = rtsp_password("viewer", "pw").unwrap();
    assert!(user.rules().find(Action::Read, "cam1", Protocol::Rtsp).is_some());
    assert!(user.rules().find(Action::Playback, "cam1", Protocol::Rtsp).is_some());
    assert!(user.rules().find(Action::Publish, "cam1", Protocol::Rtsp).is_none());
    assert!(user.rules().find(Action::Read, "cam1", Protocol::Hls).is_none());
}

#[test]
fn rtsp_local_auth_false_is_anyone_on_loopback_reading_over_rtsp() {
    let user = rtsp_local().unwrap();
    assert!(user.is_any() && matches!(user.credential(), Credential::None));
    for ip in ["127.0.0.1", "127.9.9.9", "::1", "::ffff:127.0.0.1"] {
        assert!(user.networks().allows(ip.parse().unwrap()) && user.networks().contains(ip.parse().unwrap()), "{ip}");
    }
    assert!(!user.networks().contains("192.168.1.5".parse().unwrap()));
    assert!(user.rules().find(Action::Read, "cam1", Protocol::Rtsp).is_some());
    assert!(user.rules().find(Action::Publish, "cam1", Protocol::Rtsp).is_none());
}

#[test]
fn the_open_api_is_everyone_with_everything_through_the_api() {
    let user = api_open().unwrap();
    assert!(user.is_any() && user.networks().is_empty());
    assert!(user.rules().find(Action::Config, "", Protocol::Http).is_some());
}

#[test]
fn a_changed_password_is_a_changed_user() {
    assert_ne!(api_password("admin", "a").unwrap().fingerprint(), api_password("admin", "b").unwrap().fingerprint());
    assert_eq!(api_password("admin", "a").unwrap().fingerprint(), api_password("admin", "a").unwrap().fingerprint());
}
