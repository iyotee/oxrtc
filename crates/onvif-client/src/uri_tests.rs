// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use url::Url;

use super::*;

fn target(text: &str) -> OnvifTarget {
    OnvifTarget::parse(&SourceSpec::parse(text).unwrap()).unwrap()
}

fn finished(source: &str, answered: &str) -> Finished {
    finish(&target(source), &Resolved::new(answered)).unwrap()
}

fn refusal(source: &str, answered: &str) -> String {
    finish(&target(source), &Resolved::new(answered)).unwrap_err().to_string()
}

#[test]
fn the_users_credential_is_added_where_the_address_has_none() {
    let done = finished("onvif://admin:pw@10.0.0.9", "rtsp://10.0.0.9:554/Streaming/Channels/101");
    assert_eq!(done.spec.expose(), "rtsp://admin:pw@10.0.0.9:554/Streaming/Channels/101");
    assert!(!done.host_replaced);
}

#[test]
fn a_credential_with_reserved_characters_is_written_percent_encoded() {
    let done = finished("onvif://ad%40min:p%3Aw%2Fd%40@10.0.0.9", "rtsp://10.0.0.9/live");
    assert!(done.spec.expose().starts_with("rtsp://ad%40min:p%3Aw%2Fd%40@10.0.0.9/live"), "{}", done.spec.expose());
}

/// The text of a credential as the stream's own driver reads it back.
fn read_back(text: &str) -> (String, String) {
    let url = Url::parse(text).unwrap();
    let decode = |part: &str| percent_encoding::percent_decode_str(part).decode_utf8().unwrap().into_owned();
    (decode(url.username()), decode(url.password().unwrap_or_default()))
}

#[test]
fn a_credential_with_a_percent_sign_reaches_the_stream_as_it_was_written() {
    // `%2541` is the password `%41`: the URL crate leaves a bare `%` as it is,
    // so unless it is escaped the stream's driver reads `A` and the camera
    // refuses a password that is right.
    for (user, password) in [("admin", "pa%41ss"), ("ad%40min", "100%"), ("u", "%25"), ("u", "a%zzb%")] {
        let encoded =
            |text: &str| percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string();
        let source = format!("onvif://{}:{}@10.0.0.9", encoded(user), encoded(password));
        let done = finished(&source, "rtsp://10.0.0.9/live");
        let (got_user, got_password) = read_back(done.spec.expose());
        assert_eq!((got_user.as_str(), got_password.as_str()), (user, password), "{}", done.spec.redacted());
    }
}

#[test]
fn the_cameras_own_user_information_is_dropped() {
    let done = finished("onvif://admin:pw@10.0.0.9", "rtsp://other:theirs@10.0.0.9/live");
    assert_eq!(done.spec.expose(), "rtsp://admin:pw@10.0.0.9/live");
    let anonymous = finished("onvif://10.0.0.9", "rtsp://other:theirs@10.0.0.9/live");
    assert_eq!(anonymous.spec.expose(), "rtsp://10.0.0.9/live");
}

#[test]
fn another_host_is_replaced_by_the_devices_with_the_port_and_path_kept() {
    for hostile in ["127.0.0.1", "169.254.169.254", "internal.example", "[::1]", "10.9.9.9"] {
        let done = finished("onvif://u:p@10.0.0.9:80", &format!("rtsp://{hostile}:8554/path/x?channel=1"));
        assert_eq!(done.spec.expose(), "rtsp://u:p@10.0.0.9:8554/path/x?channel=1", "{hostile}");
        assert!(done.host_replaced, "{hostile}");
    }
    // The device's own spelling of its name is not another host.
    let same = finished("onvif://u:p@Cam.Example", "rtsp://CAM.example:554/x");
    assert!(!same.host_replaced);
    assert_eq!(same.spec.base().rsplit('@').next(), Some("CAM.example:554/x"));
}

#[test]
fn a_camera_that_streams_from_another_port_keeps_that_port() {
    let done = finished("onvif://u:p@cam.example:8000", "rtsp://cam.example:1935/bcs/channel0_main.bcs?token=abc");
    assert_eq!(done.spec.expose(), "rtsp://u:p@cam.example:1935/bcs/channel0_main.bcs?token=abc");
}

#[test]
fn only_rtsp_rtsps_http_and_https_are_followed() {
    for scheme in ["file", "ftp", "gopher", "ws", "exec", "javascript", "onvif"] {
        let message = refusal("onvif://10.0.0.9", &format!("{scheme}://10.0.0.9/x"));
        assert!(message.contains("is not rtsp"), "{scheme}: {message}");
    }
    for scheme in ["rtsp", "rtsps", "http", "https"] {
        finished("onvif://10.0.0.9", &format!("{scheme}://10.0.0.9/x"));
    }
    assert!(refusal("onvif://10.0.0.9", "ffmpeg:rtsp://10.0.0.9/x").contains("not"));
}

#[test]
fn an_address_that_is_empty_long_or_unprintable_is_refused_without_being_quoted() {
    assert!(refusal("onvif://h", "  ").contains("empty"));
    assert!(refusal("onvif://h", &format!("rtsp://h/{}", "a".repeat(MAX_URI_LEN))).contains("too long"));
    assert!(refusal("onvif://h", "rtsp://h/x\r\nSET_PARAMETER").contains("control"));
    assert!(refusal("onvif://h", "rtsp://h/x\0").contains("control"));
    assert!(refusal("onvif://h", "not a url").contains("not a URL"));
    assert!(refusal("onvif://h", "rtsp:///x").contains("host") || refusal("onvif://h", "rtsp:///x").contains("URL"));
    let message = refusal("onvif://h", "file://secret-camera-text/etc/passwd");
    assert!(!message.contains("passwd"), "{message}");
}

#[test]
fn the_fragments_are_passed_on_as_go2rtc_passes_them() {
    let done = finished(
        "onvif://u:p@h#timeout=30#backchannel=1#profile=sub#resolve=once#media=video",
        "rtsp://h/live#from-the-camera",
    );
    assert_eq!(done.spec.expose(), "rtsp://u:p@h/live#timeout=30#backchannel=1#media=video");
    assert_eq!(done.spec.timeout(std::time::Duration::ZERO).unwrap().as_secs(), 30);
}

#[test]
fn verify_and_insecure_go_only_to_a_scheme_with_a_certificate() {
    let tls = finished("onvifs://u:p@h#verify", "rtsps://h:322/live");
    assert!(tls.spec.expose().ends_with("#verify"), "{}", tls.spec.expose());
    let plain = finished("onvifs://u:p@h#verify", "rtsp://h/live");
    assert!(!plain.spec.expose().contains("verify"));
    let insecure = finished("onvif://u:p@h#insecure", "https://h/snap.jpg");
    assert!(insecure.spec.expose().ends_with("#insecure"));
    let none = finished("onvif://u:p@h#insecure", "http://h/snap.jpg");
    assert!(!none.spec.expose().contains("insecure"));
}

#[test]
fn a_snapshot_address_over_http_is_followed_like_a_stream() {
    let done = finished("onvif://u:p@h?snapshot", "http://h/onvif/snapshot?channel=1&amp=2");
    assert_eq!(done.spec.scheme(), "http");
    assert!(done.spec.expose().starts_with("http://u:p@h/onvif/snapshot?channel=1"));
}

#[test]
fn the_redacted_form_of_the_result_hides_the_credential() {
    let done = finished("onvif://admin:hunter2zz@h", "rtsp://h/live");
    assert!(!done.spec.redacted().contains("hunter2zz"), "{}", done.spec.redacted());
}

#[test]
fn host_keep_trusts_the_cameras_host_for_a_separate_encoder_box() {
    let done = finished("onvif://u:p@10.0.0.9#host=keep", "rtsp://10.0.0.77:8554/main");
    assert_eq!(done.spec.expose(), "rtsp://u:p@10.0.0.77:8554/main");
    assert!(!done.host_replaced);
    // The scheme rule and the credential rule hold all the same.
    assert!(refusal("onvif://u:p@10.0.0.9#host=keep", "file:///etc/passwd").contains("not rtsp"));
    let theirs = finished("onvif://u:p@10.0.0.9#host=keep", "rtsp://other:theirs@10.0.0.77/main");
    assert_eq!(theirs.spec.expose(), "rtsp://u:p@10.0.0.77/main");
}

#[test]
fn a_named_host_is_the_one_played_whatever_the_camera_answered() {
    for answered in ["rtsp://10.0.0.9:554/main", "rtsp://169.254.169.254:554/main", "rtsp://encoder.lan:554/main"] {
        let done = finished("onvif://u:p@10.0.0.9#host=Encoder.LAN", answered);
        assert_eq!(done.spec.expose(), "rtsp://u:p@encoder.lan:554/main", "{answered}");
    }
    assert!(!finished("onvif://u:p@10.0.0.9#host=encoder.lan", "rtsp://encoder.lan/x").host_replaced);
    assert!(finished("onvif://u:p@10.0.0.9#host=encoder.lan", "rtsp://10.0.0.9/x").host_replaced);
}

#[test]
fn the_host_options_are_not_passed_on_to_the_stream() {
    let done = finished("onvif://u:p@h#host=keep#profile=sub#timeout=9", "rtsp://h/x");
    assert_eq!(done.spec.expose(), "rtsp://u:p@h/x#timeout=9");
}

#[test]
fn the_ssrf_targets_of_a_hostile_camera_are_never_followed_by_default() {
    for hostile in [
        "rtsp://127.0.0.1:22/",
        "http://169.254.169.254/latest/meta-data/",
        "rtsp://[::1]:8554/x",
        "http://localhost:1984/api/streams",
        "rtsp://0.0.0.0/x",
        "rtsp://10.0.0.9.evil.example/x",
        "rtsp://u:p@evil.example:554@10.0.0.9/x",
    ] {
        let done = finish(&target("onvif://u:p@10.0.0.9:80"), &Resolved::new(hostile)).unwrap();
        let followed = Url::parse(done.spec.base()).unwrap();
        assert_eq!(followed.host_str(), Some("10.0.0.9"), "{hostile}: {}", done.spec.redacted());
    }
}
