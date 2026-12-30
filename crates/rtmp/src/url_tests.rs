use super::*;

fn parse(raw: &str) -> RtmpUrl {
    RtmpUrl::parse(raw).unwrap_or_else(|e| panic!("{raw:?}: {e}"))
}

#[test]
fn the_scheme_picks_the_transport_and_default_port() {
    assert_eq!(RtmpScheme::parse("rtmp"), Some(RtmpScheme::Plain));
    assert_eq!(RtmpScheme::parse("rtmps"), Some(RtmpScheme::Tls));
    assert_eq!(RtmpScheme::parse("rtmpx"), Some(RtmpScheme::TlsInsecure));
    assert_eq!(RtmpScheme::parse("rtmpe"), None);
    assert_eq!(RtmpScheme::Plain.default_port(), 1935);
    assert_eq!(RtmpScheme::Tls.default_port(), 443);
    assert_eq!(RtmpScheme::TlsInsecure.default_port(), 443);
}

#[test]
fn a_url_with_no_scheme_or_the_wrong_one_is_refused() {
    assert!(RtmpUrl::parse("not a url").is_err());
    assert!(RtmpUrl::parse("rtsp://host/live").is_err());
    assert!(RtmpUrl::parse("rtmp:host/live").is_err()); // no //
}

#[test]
fn the_host_and_port_are_read() {
    let u = parse("rtmp://camera.example/live/cam1");
    assert_eq!(u.host(), "camera.example");
    assert_eq!(u.port(), 1935);
    assert!(!u.host_is_ip());

    let u = parse("rtmps://camera.example:8936/live/cam1");
    assert_eq!(u.port(), 8936);

    let u = parse("rtmp://192.0.2.10/live/cam1");
    assert_eq!(u.host(), "192.0.2.10");
    assert!(u.host_is_ip());

    let u = parse("rtmps://[2001:db8::1]:1936/live/cam1");
    assert_eq!(u.host(), "2001:db8::1");
    assert_eq!(u.port(), 1936);
    assert!(u.host_is_ip());
}

#[test]
fn user_information_is_read_when_present() {
    let u = parse("rtmp://bob:secretpw@camera.example/live/cam1");
    assert_eq!(u.user(), Some("bob"));
    assert_eq!(u.password(), Some("secretpw"));
    let shown = format!("{u}");
    assert!(!shown.contains("secretpw"), "{shown}");
}

/// The real services' addresses from the plan, each split as go2rtc's own
/// README transcript and FFmpeg's `rtmp_app`/`rtmp_playpath` give it (CLI2's
/// corpus; a subset is re-checked against FFmpeg's own debug output by
/// `real.rs`).
#[test]
fn the_app_key_split_matches_the_real_services() {
    let cases: &[(&str, &str, &str)] = &[
        // Reolink: app is the first segment, the key carries every query key.
        (
            "rtmp://192.0.2.1/bcs/channel0_main.bcs?channel=0&stream=0&user=admin&password=x",
            "bcs",
            "channel0_main.bcs?channel=0&stream=0&user=admin&password=x",
        ),
        // Telegram: a key with a colon inside it.
        ("rtmps://dc.rtmp.t.me/s/1234567:AbCdEfGhIjKlMnOp", "s", "1234567:AbCdEfGhIjKlMnOp"),
        // YouTube.
        ("rtmps://a.rtmp.youtube.com/live2/xxxx-xxxx-xxxx-xxxx", "live2", "xxxx-xxxx-xxxx-xxxx"),
        // Twitch.
        ("rtmps://live.twitch.tv/app/live_123456789_abcDEF", "app", "live_123456789_abcDEF"),
        // Facebook: a query on the key.
        ("rtmps://live-api-s.facebook.com/rtmp/FB-key-123?s_bl=1&s_psm=1", "rtmp", "FB-key-123?s_bl=1&s_psm=1"),
    ];
    for (raw, app, key) in cases {
        let u = parse(raw);
        assert_eq!(u.app(), *app, "{raw}");
        assert_eq!(u.key(), *key, "{raw}");
    }
}

#[test]
fn go2rtc_keeps_one_segment_only_oxrtc_keeps_the_rest() {
    let u = parse("rtmp://host/bcs/channel0_main.bcs?channel=0&stream=0");
    // go2rtc's own split (pkg/rtmp/client.go NewClient) would stop at
    // "channel0_main.bcs": oxrtc's key carries the query too.
    assert_eq!(u.key(), "channel0_main.bcs?channel=0&stream=0");
}

#[test]
fn a_lone_segment_is_the_application_with_no_key() {
    let u = parse("rtmp://host/live");
    assert_eq!(u.app(), "live");
    assert_eq!(u.key(), "");
    assert_eq!(u.play_path(), "");
}

#[test]
fn app_and_key_fragments_override_the_split() {
    let u = parse("rtmp://host/one/two#app=real-app#key=real-key");
    assert_eq!(u.app(), "real-app");
    assert_eq!(u.key(), "real-key");
}

#[test]
fn tc_url_carries_no_key_and_no_credential() {
    let u = parse("rtmp://bob:pw@host/app/the-secret-key");
    assert_eq!(u.tc_url(), "rtmp://host/app");
    assert!(!u.tc_url().contains("the-secret-key"));
    assert!(!u.tc_url().contains("pw"));

    let u = parse("rtmps://host:8936/app/key");
    assert_eq!(u.tc_url(), "rtmps://host:8936/app");

    let u = parse("rtmps://host/app/key");
    assert_eq!(u.tc_url(), "rtmps://host/app");
}

#[test]
fn play_path_is_the_key_alone_as_ffmpeg_sends_it() {
    let u = parse("rtmp://host/app/the-key");
    assert_eq!(u.play_path(), "the-key");
}

#[test]
fn flash_ver_defaults_as_go2rtc_does_and_is_overridable() {
    let u = parse("rtmp://host/app/key");
    assert_eq!(u.flash_ver(), DEFAULT_FLASH_VER);
    let u = parse("rtmp://host/app/key#flashver=LNX%209,0,124,0");
    assert_eq!(u.flash_ver(), "LNX%209,0,124,0");
}

#[test]
fn swf_and_page_url_are_read_when_present() {
    let u = parse("rtmp://host/app/key");
    assert_eq!(u.swf_url(), None);
    assert_eq!(u.page_url(), None);
    let u = parse("rtmp://host/app/key#swfurl=http://a/b.swf#pageurl=http://a/");
    assert_eq!(u.swf_url(), Some("http://a/b.swf"));
    assert_eq!(u.page_url(), Some("http://a/"));
}

#[test]
fn an_empty_or_missing_host_is_refused() {
    assert!(RtmpUrl::parse("rtmp:///app/key").is_err());
    assert!(RtmpUrl::parse("rtmp://@/app/key").is_err());
}

#[test]
fn a_bad_ipv6_literal_is_refused_not_panicking() {
    assert!(RtmpUrl::parse("rtmp://[::1/app/key").is_err());
}

#[test]
fn the_key_never_shows_in_display_or_debug() {
    let u = parse("rtmp://host/app/a-fairly-long-stream-key-value");
    let shown = format!("{u} {u:?}");
    assert!(!shown.contains("a-fairly-long-stream-key-value"), "{shown}");
}

#[test]
fn parsing_never_panics_on_adversarial_input() {
    for raw in [
        "rtmp://",
        "rtmp://@",
        "rtmp://:@host",
        "rtmp://[",
        "rtmp://[]",
        "rtmp://host:",
        "rtmp://host:abc/app",
        "rtmps://host/app#fingerprint=",
        "",
        "#",
        "rtmp:////",
    ] {
        let _ = RtmpUrl::parse(raw);
    }
}

#[test]
fn the_fuzz_invariant_holds_on_the_corpus() {
    for raw in [
        "rtmp://host/app/key",
        "rtmps://bob:pw@host:443/app/the-secret?x=1",
        "rtmpx://1.2.3.4/app/key#insecure",
        "not a url",
        "",
    ] {
        fuzzing::url_invariants(raw).unwrap();
    }
}
