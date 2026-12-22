// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn target(text: &str) -> OnvifTarget {
    OnvifTarget::parse(&SourceSpec::parse(text).unwrap()).unwrap()
}

fn finished(source: &str, answered: &str) -> Finished {
    finish(&target(source), answered).unwrap()
}

fn refusal(source: &str, answered: &str) -> String {
    finish(&target(source), answered).unwrap_err().to_string()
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
