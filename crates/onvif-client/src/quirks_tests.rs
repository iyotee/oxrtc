// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use oxrtc_core::SourceSpec;

use super::*;
use crate::spec::OnvifTarget;
use crate::uri::finish;

fn target(text: &str) -> OnvifTarget {
    OnvifTarget::parse(&SourceSpec::parse(text).unwrap()).unwrap()
}

fn followed(source: &str, answered: &str) -> String {
    finish(&target(source), &Resolved::new(answered)).unwrap().spec.expose().to_owned()
}

#[test]
fn a_duration_is_read_the_way_xs_duration_writes_it() {
    let s = Duration::from_secs;
    assert_eq!(lifetime("PT60S"), Some(s(60)));
    assert_eq!(lifetime("PT1M30S"), Some(s(90)));
    assert_eq!(lifetime("PT1H"), Some(s(3600)));
    assert_eq!(lifetime("P1DT1H"), Some(s(90_000)));
    assert_eq!(lifetime("PT0.5S"), Some(Duration::from_millis(500)));
    assert_eq!(lifetime(" PT10S "), Some(s(10)));
}

#[test]
fn pt0s_and_what_is_not_a_duration_mean_the_address_lasts() {
    for text in ["PT0S", "P0D", "PT", "P", "", "10", "PT10", "PT-5S", "-PT5S", "PT1X", "PT1.2.3S", "garbage", "PT0S0S"]
    {
        assert_eq!(lifetime(text), None, "{text:?}");
    }
}

#[test]
fn a_huge_duration_is_bounded() {
    assert_eq!(lifetime("P99999999999999999999999D"), Some(oxrtc_onvif::duration::MAX));
    assert_eq!(lifetime("PT1e9S"), None);
}

#[test]
fn an_address_good_for_one_connection_is_never_played_again() {
    let mut answer = Resolved::new("rtsp://h/x");
    assert!(reusable(&answer, Duration::from_secs(10_000)));
    answer.invalid_after_connect = true;
    assert!(!reusable(&answer, Duration::ZERO));
}

#[test]
fn an_address_with_a_timeout_is_played_again_only_inside_it() {
    let answer = Resolved { valid_for: Some(Duration::from_secs(60)), ..Resolved::new("rtsp://h/x") };
    assert!(reusable(&answer, Duration::from_secs(59)));
    assert!(!reusable(&answer, Duration::from_secs(60)));
}

#[test]
fn the_media_uri_of_a_camera_becomes_the_answer() {
    let uri = MediaUri {
        uri: "rtsp://h/x".into(),
        invalid_after_connect: true,
        invalid_after_reboot: false,
        timeout: "PT30S".into(),
    };
    let answer = resolved_from(&uri, vec!["10.0.0.9".parse().unwrap()], true);
    assert_eq!(answer.uri, "rtsp://h/x");
    assert!(answer.invalid_after_connect && answer.backchannel);
    assert_eq!(answer.valid_for, Some(Duration::from_secs(30)));
    assert_eq!(answer.device_addrs.len(), 1);
    assert_eq!(resolved_from(&MediaUri::new("rtsp://h/x"), vec![], false).valid_for, None);
}

// The cameras the plan names, one answer each, as the camera writes it.

#[test]
fn dahua_keeps_every_parameter_of_its_query() {
    let answered = "rtsp://192.168.1.108:554/cam/realmonitor?channel=1&subtype=1&unicast=true&proto=Onvif";
    assert_eq!(
        followed("onvif://admin:pw@192.168.1.108", answered),
        "rtsp://admin:pw@192.168.1.108:554/cam/realmonitor?channel=1&subtype=1&unicast=true&proto=Onvif"
    );
}

#[test]
fn reolink_answers_its_rtsp_port_not_the_onvif_one() {
    assert_eq!(
        followed("onvif://admin:pw@192.168.1.20:8000", "rtsp://192.168.1.20:554/h264Preview_01_main"),
        "rtsp://admin:pw@192.168.1.20:554/h264Preview_01_main"
    );
}

#[test]
fn tapo_and_tp_link_serve_rtsp_beside_their_onvif_port() {
    assert_eq!(
        followed("onvif://u:p@192.168.1.30:2020", "rtsp://192.168.1.30:554/stream1"),
        "rtsp://u:p@192.168.1.30:554/stream1"
    );
    assert_eq!(
        followed(
            "onvif://u:p@192.168.1.30:2020/onvif/device_service?subtype=profile_1",
            "rtsp://192.168.1.30:554/stream2"
        ),
        "rtsp://u:p@192.168.1.30:554/stream2"
    );
}

#[test]
fn openipc_profile_tokens_are_read_as_written() {
    let t = target("onvif://root:pw@192.168.1.40:80?subtype=PROFILE_000");
    assert_eq!(t.selector, crate::spec::Selector::Token("PROFILE_000".into()));
}

#[test]
fn a_camera_answering_a_private_address_behind_nat_is_played_at_the_one_the_user_wrote() {
    let done = finish(
        &target("onvif://u:p@cam.example.org:8000"),
        &Resolved::new("rtsp://192.168.0.64:554/Streaming/Channels/101"),
    )
    .unwrap();
    assert_eq!(done.spec.expose(), "rtsp://u:p@cam.example.org:554/Streaming/Channels/101");
    assert!(done.host_replaced);
}

#[test]
fn a_camera_answering_the_address_its_name_resolves_to_is_the_same_camera() {
    let answer = Resolved {
        device_addrs: vec!["192.168.0.64".parse().unwrap()],
        ..Resolved::new("rtsp://192.168.0.64:554/live")
    };
    let done = finish(&target("onvif://u:p@cam.lan"), &answer).unwrap();
    assert_eq!(done.spec.expose(), "rtsp://u:p@192.168.0.64:554/live");
    assert!(!done.host_replaced);
    let other = Resolved {
        device_addrs: vec!["192.168.0.64".parse().unwrap()],
        ..Resolved::new("rtsp://192.168.0.99:554/live")
    };
    assert!(finish(&target("onvif://u:p@cam.lan"), &other).unwrap().host_replaced);
}

#[test]
fn an_ipv4_mapped_address_is_the_ipv4_one() {
    let answer = Resolved {
        device_addrs: vec!["::ffff:192.168.0.64".parse().unwrap()],
        ..Resolved::new("rtsp://192.168.0.64/live")
    };
    assert!(!finish(&target("onvif://cam.lan"), &answer).unwrap().host_replaced);
    let mapped = Resolved {
        device_addrs: vec!["192.168.0.64".parse().unwrap()],
        ..Resolved::new("rtsp://[::ffff:192.168.0.64]/live")
    };
    assert!(!finish(&target("onvif://cam.lan"), &mapped).unwrap().host_replaced);
}

#[test]
fn the_audio_output_of_a_profile_t_camera_turns_the_back_channel_on_unless_the_user_said() {
    let hint = |source: &str, answered: &str| {
        let answer = Resolved { backchannel: true, ..Resolved::new(answered) };
        finish(&target(source), &answer).unwrap().spec.expose().to_owned()
    };
    assert_eq!(hint("onvif://u:p@h", "rtsp://h/x"), "rtsp://u:p@h/x#backchannel");
    assert_eq!(hint("onvif://u:p@h#backchannel=0", "rtsp://h/x"), "rtsp://u:p@h/x#backchannel=0");
    assert_eq!(hint("onvif://u:p@h#backchannel", "rtsp://h/x"), "rtsp://u:p@h/x#backchannel");
    assert_eq!(hint("onvif://u:p@h", "http://h/snap.jpg"), "http://u:p@h/snap.jpg", "a still has no back channel");
}
