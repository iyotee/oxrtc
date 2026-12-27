//! The real-world quirks of what cameras answer (F18 OVA3), one test each,
//! with fixtures written from the specification and from the behaviours
//! go2rtc's tests and README name; and go2rtc 1.9.15's own recorded answers
//! read by the typed parsers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::body_of;
use oxrtc_onvif::device::{GetCapabilities, GetDeviceInformation, GetServices};
use oxrtc_onvif::encoder::{AudioEncoding, VideoEncoding};
use oxrtc_onvif::media::{self, GetProfile};
use oxrtc_onvif::media2;
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::value::{Error, MAX_PROFILES, MAX_SERVICES};

const NS: &str = r#"xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:tt="http://www.onvif.org/ver10/schema" xmlns:tds="http://www.onvif.org/ver10/device/wsdl" xmlns:trt="http://www.onvif.org/ver10/media/wsdl" xmlns:tr2="http://www.onvif.org/ver20/media/wsdl""#;

fn env(body: &str) -> String {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><s:Envelope {NS}><s:Body>{body}</s:Body></s:Envelope>"#)
}

fn fixture(name: &str) -> oxrtc_onvif::tree::Node {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/go2rtc_1.9.15");
    body_of(&std::fs::read_to_string(format!("{dir}/{name}.xml")).unwrap())
}

#[test]
fn go2rtc_profiles_are_read_whole_with_their_tab_indented_text() {
    let list = media::GetProfiles::parse_response(&fixture("GetProfiles")).unwrap();
    assert_eq!(list.profiles.len(), 2);
    let p = &list.profiles[0];
    assert_eq!((p.token.as_str(), p.name.as_str(), p.fixed), ("cam1", "cam1", true));
    let v = p.video_encoder.as_ref().unwrap();
    assert_eq!(
        (v.encoding.clone(), v.width, v.height, v.fps, v.bitrate, v.gov_length),
        (VideoEncoding::H264, 1920, 1080, Some(30.0), Some(8192), Some(10))
    );
    assert_eq!(v.profile.as_deref(), Some("Main"));
    assert_eq!(p.video_source.as_ref().unwrap().bounds.unwrap().width, 1920);
    assert!(p.audio_encoder.is_none() && p.ptz.is_none());
}

#[test]
fn go2rtc_uris_services_capabilities_and_information_are_read() {
    let s = media::GetStreamUri::parse_response(&fixture("GetStreamUri")).unwrap();
    assert_eq!(s.uri, "rtsp://127.0.0.1:59351/cam1");
    assert_eq!(s.timeout, "PT0S");
    let snap = media::GetSnapshotUri::parse_response(&fixture("GetSnapshotUri")).unwrap();
    assert!(snap.uri.ends_with("/api/frame.jpeg?src=cam1"));
    let services = GetServices::parse_response(&fixture("GetServices")).unwrap();
    assert_eq!(services.services.len(), 2);
    assert_eq!(services.services[0].version, Some((2, 5)));
    assert!(services.xaddr("http://www.onvif.org/ver10/media/wsdl").unwrap().ends_with("/onvif/media_service"));
    assert!(services.xaddr("http://www.onvif.org/ver20/media/wsdl").is_none(), "media2 is absent");
    let caps = GetCapabilities::parse_response(&fixture("GetCapabilities")).unwrap();
    assert!(caps.device.is_some() && caps.media.is_some() && caps.ptz.is_none());
    assert_eq!((caps.rtp_multicast, caps.rtp_tcp, caps.rtp_rtsp_tcp), (Some(false), Some(false), Some(true)));
    let info = GetDeviceInformation::parse_response(&fixture("GetDeviceInformation")).unwrap();
    assert_eq!(
        (info.model.as_str(), info.firmware_version.as_str(), info.manufacturer.as_str()),
        ("go2rtc", "1.9.15", "")
    );
}

#[test]
fn quirk_dahua_escapes_ampersands_twice_and_indents_the_uri() {
    let body = body_of(&env(
        "<trt:GetStreamUriResponse><trt:MediaUri><tt:Uri>\n\t\trtsp://10.0.0.5:554/cam/realmonitor?channel=1&amp;amp;subtype=0&amp;amp;unicast=true\n\t</tt:Uri></trt:MediaUri></trt:GetStreamUriResponse>",
    ));
    let uri = media::GetStreamUri::parse_response(&body).unwrap();
    assert_eq!(uri.uri, "rtsp://10.0.0.5:554/cam/realmonitor?channel=1&subtype=0&unicast=true");
}

#[test]
fn quirk_a_uri_with_trailing_whitespace_and_a_missing_uri() {
    let body = body_of(&env(
        "<trt:GetSnapshotUriResponse><trt:MediaUri><tt:Uri>http://h/snap.jpg  \r\n</tt:Uri></trt:MediaUri></trt:GetSnapshotUriResponse>",
    ));
    assert_eq!(media::GetSnapshotUri::parse_response(&body).unwrap().uri, "http://h/snap.jpg");
    let empty = body_of(&env(
        "<trt:GetSnapshotUriResponse><trt:MediaUri><tt:Uri> </tt:Uri></trt:MediaUri></trt:GetSnapshotUriResponse>",
    ));
    assert_eq!(media::GetSnapshotUri::parse_response(&empty), Err(Error::Missing("Uri")));
}

#[test]
fn quirk_a_flat_media2_shaped_answer_to_a_media1_call_is_read() {
    let body = body_of(&env("<trt:GetStreamUriResponse><tr2:Uri>rtsp://h/flat</tr2:Uri></trt:GetStreamUriResponse>"));
    assert_eq!(media::GetStreamUri::parse_response(&body).unwrap().uri, "rtsp://h/flat");
}

#[test]
fn quirk_tokens_with_spaces_and_utf8_survive() {
    let body = body_of(&env(
        r#"<trt:GetProfilesResponse><trt:Profiles token="Profil 1 é" fixed="1"><tt:Name>Caméra</tt:Name></trt:Profiles></trt:GetProfilesResponse>"#,
    ));
    let list = media::GetProfiles::parse_response(&body).unwrap();
    assert_eq!(
        (list.profiles[0].token.as_str(), list.profiles[0].name.as_str(), list.profiles[0].fixed),
        ("Profil 1 é", "Caméra", true)
    );
}

#[test]
fn quirk_a_profile_with_only_audio_and_one_with_no_video_encoder() {
    let body = body_of(&env(
        r#"<trt:GetProfilesResponse><trt:Profiles token="a"><tt:Name>A</tt:Name><tt:AudioSourceConfiguration token="s"><tt:Name>S</tt:Name><tt:SourceToken>mic</tt:SourceToken></tt:AudioSourceConfiguration><tt:AudioEncoderConfiguration token="e"><tt:Name>E</tt:Name><tt:Encoding>AAC</tt:Encoding><tt:Bitrate>128</tt:Bitrate><tt:SampleRate>16</tt:SampleRate></tt:AudioEncoderConfiguration></trt:Profiles><trt:Profiles token="b"><tt:Name>B</tt:Name></trt:Profiles></trt:GetProfilesResponse>"#,
    ));
    let list = media::GetProfiles::parse_response(&body).unwrap();
    assert!(!list.profiles[0].has_video());
    let a = list.profiles[0].audio_encoder.as_ref().unwrap();
    assert_eq!((a.encoding.clone(), a.bitrate, a.sample_rate), (AudioEncoding::Aac, Some(128), Some(16)));
    assert!(list.profiles[1].video_source.is_none() && !list.profiles[1].has_video());
}

#[test]
fn quirk_resolution_as_attributes_or_as_elements_and_numbers_as_decimals() {
    let body = body_of(&env(
        r#"<trt:GetProfilesResponse><trt:Profiles token="a"><tt:Name>A</tt:Name><tt:VideoEncoderConfiguration token="v"><tt:Name>V</tt:Name><tt:Encoding>h264</tt:Encoding><tt:Resolution Width="1280" Height="720"/><tt:Quality>4.000000</tt:Quality><tt:RateControl><tt:FrameRateLimit>25.000000</tt:FrameRateLimit><tt:BitrateLimit>2048.0</tt:BitrateLimit></tt:RateControl></tt:VideoEncoderConfiguration></trt:Profiles><trt:Profiles token="b"><tt:Name>B</tt:Name><tt:VideoEncoderConfiguration token="v"><tt:Name>V</tt:Name><tt:Encoding>JPEG</tt:Encoding><tt:Resolution><tt:Width>640</tt:Width><tt:Height>480</tt:Height></tt:Resolution><tt:RateControl><tt:FrameRateLimit>15</tt:FrameRateLimit></tt:RateControl></tt:VideoEncoderConfiguration></trt:Profiles></trt:GetProfilesResponse>"#,
    ));
    let list = media::GetProfiles::parse_response(&body).unwrap();
    let a = list.profiles[0].video_encoder.as_ref().unwrap();
    assert_eq!(
        (a.width, a.height, a.fps, a.bitrate, a.quality, a.encoding.clone()),
        (1280, 720, Some(25.0), Some(2048), Some(4.0), VideoEncoding::H264)
    );
    let b = list.profiles[1].video_encoder.as_ref().unwrap();
    assert_eq!(
        (b.width, b.height, b.fps, b.bitrate, b.encoding.clone()),
        (640, 480, Some(15.0), None, VideoEncoding::Jpeg)
    );
}

#[test]
fn quirk_booleans_as_one_and_zero_and_other_prefixes() {
    let body = body_of(
        r#"<?xml version="1.0"?><SOAP-ENV:Envelope xmlns:SOAP-ENV="http://www.w3.org/2003/05/soap-envelope" xmlns:a="http://www.onvif.org/ver10/media/wsdl" xmlns:b="http://www.onvif.org/ver10/schema"><SOAP-ENV:Body><a:GetStreamUriResponse><a:MediaUri><b:Uri>rtsp://h/x</b:Uri><b:InvalidAfterConnect>1</b:InvalidAfterConnect><b:InvalidAfterReboot>0</b:InvalidAfterReboot><b:Timeout>PT5S</b:Timeout></a:MediaUri></a:GetStreamUriResponse></SOAP-ENV:Body></SOAP-ENV:Envelope>"#,
    );
    let uri = media::GetStreamUri::parse_response(&body).unwrap();
    assert!(uri.invalid_after_connect && !uri.invalid_after_reboot);
    assert_eq!(uri.timeout, "PT5S");
}

#[test]
fn quirk_a_refused_get_services_is_a_wrong_operation_not_a_panic() {
    let body = body_of(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><s:Fault><s:Code><s:Value>s:Sender</s:Value><s:Subcode><s:Value xmlns:ter="http://www.onvif.org/ver10/error">ter:ActionNotSupported</s:Value></s:Subcode></s:Code><s:Reason><s:Text xml:lang="en">no</s:Text></s:Reason></s:Fault></s:Body></s:Envelope>"#,
    );
    let err = GetServices::parse_response(&body).unwrap_err();
    assert!(matches!(err, Error::WrongOperation { .. }), "{err}");
    assert!(err.to_string().contains("Fault"));
}

#[test]
fn quirk_the_xaddr_is_kept_as_written_for_the_caller_to_rebase() {
    let body = body_of(&env(
        "<tds:GetCapabilitiesResponse><tds:Capabilities><tt:Device><tt:XAddr>http://0.0.0.0:8899/onvif/device_service</tt:XAddr></tt:Device><tt:Media><tt:XAddr>http://192.168.0.64/onvif/media</tt:XAddr></tt:Media></tds:Capabilities></tds:GetCapabilitiesResponse>",
    ));
    let caps = GetCapabilities::parse_response(&body).unwrap();
    let device = caps.device.unwrap();
    assert!(oxrtc_onvif::uri::is_unreachable_host(oxrtc_onvif::uri::host_of(&device).unwrap()));
    assert_eq!(oxrtc_onvif::uri::with_host(&device, "203.0.113.9"), "http://203.0.113.9:8899/onvif/device_service");
    assert!(oxrtc_onvif::uri::is_private_host(oxrtc_onvif::uri::host_of(&caps.media.unwrap()).unwrap()));
    assert_eq!(caps.pull_point, None);
}

#[test]
fn quirk_the_capabilities_extension_nests_more_than_once() {
    let body = body_of(&env(
        "<tds:GetCapabilitiesResponse><tds:Capabilities><tt:Extension><tt:DeviceIO><tt:XAddr>http://h/io</tt:XAddr></tt:DeviceIO><tt:Extension><tt:Recording><tt:XAddr>http://h/rec</tt:XAddr></tt:Recording><tt:Extension><tt:Replay><tt:XAddr>http://h/replay</tt:XAddr></tt:Replay></tt:Extension></tt:Extension></tt:Extension></tds:Capabilities></tds:GetCapabilitiesResponse>",
    ));
    let caps = GetCapabilities::parse_response(&body).unwrap();
    let names: Vec<&str> = caps.extensions.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["DeviceIO", "Recording", "Replay"]);
}

#[test]
fn quirk_media2_profiles_with_attributes_on_the_encoder_and_the_wrapper() {
    let body = body_of(&env(
        r#"<tr2:GetProfilesResponse><tr2:Profiles token="m2" fixed="true"><tr2:Name>main</tr2:Name><tr2:Configurations><tr2:VideoSource token="vs"><tt:Name>VS</tt:Name><tt:SourceToken>src</tt:SourceToken><tt:Bounds x="0" y="0" width="3840" height="2160"/></tr2:VideoSource><tr2:VideoEncoder token="ve" GovLength="60" Profile="Main10"><tt:Name>VE</tt:Name><tt:Encoding>H265</tt:Encoding><tt:Resolution><tt:Width>3840</tt:Width><tt:Height>2160</tt:Height></tt:Resolution><tt:RateControl ConstantBitRate="false"><tt:FrameRateLimit>30</tt:FrameRateLimit><tt:BitrateLimit>16384</tt:BitrateLimit></tt:RateControl><tt:Quality>5</tt:Quality></tr2:VideoEncoder><tr2:AudioEncoder token="ae"><tt:Name>AE</tt:Name><tt:Encoding>MP4A-LATM</tt:Encoding><tt:Bitrate>64</tt:Bitrate><tt:SampleRate>16</tt:SampleRate></tr2:AudioEncoder></tr2:Configurations></tr2:Profiles></tr2:GetProfilesResponse>"#,
    ));
    let list = media2::GetProfiles::parse_response(&body).unwrap();
    let p = &list.profiles[0];
    let v = p.video_encoder.as_ref().unwrap();
    assert_eq!(
        (v.encoding.clone(), v.gov_length, v.profile.as_deref(), v.constant_bitrate, v.width),
        (VideoEncoding::H265, Some(60), Some("Main10"), Some(false), 3840)
    );
    assert_eq!(p.audio_encoder.as_ref().unwrap().encoding, AudioEncoding::Aac);
    assert_eq!(p.video_source.as_ref().unwrap().source_token, "src");
}

#[test]
fn a_get_profile_answer_named_profiles_is_read_too() {
    let body = body_of(&env(
        r#"<trt:GetProfileResponse><trt:Profiles token="x"><tt:Name>X</tt:Name></trt:Profiles></trt:GetProfileResponse>"#,
    ));
    assert_eq!(GetProfile::parse_response(&body).unwrap().token, "x");
    assert_eq!(GetProfile::parse_response(&body_of(&env("<trt:GetProfileResponse/>"))), Err(Error::Missing("Profile")));
}

#[test]
fn the_profile_count_is_capped_and_said() {
    let one = |i: usize| format!(r#"<trt:Profiles token="p{i}"><tt:Name>n</tt:Name></trt:Profiles>"#);
    let at = |n: usize| {
        body_of(&env(&format!(
            "<trt:GetProfilesResponse>{}</trt:GetProfilesResponse>",
            (0..n).map(one).collect::<String>()
        )))
    };
    let full = media::GetProfiles::parse_response(&at(MAX_PROFILES)).unwrap();
    assert_eq!((full.profiles.len(), full.truncated), (MAX_PROFILES, false));
    let over = media::GetProfiles::parse_response(&at(MAX_PROFILES + 1)).unwrap();
    assert_eq!((over.profiles.len(), over.truncated), (MAX_PROFILES, true));
    let over2 = media2::GetProfiles::parse_response(&body_of(&env(&format!(
        "<tr2:GetProfilesResponse>{}</tr2:GetProfilesResponse>",
        (0..=MAX_PROFILES).map(one).collect::<String>().replace("trt:", "tr2:")
    ))))
    .unwrap();
    assert!(over2.truncated);
}

#[test]
fn the_service_count_is_capped_and_said() {
    let svc = |i: usize| {
        format!("<tds:Service><tds:Namespace>urn:s{i}</tds:Namespace><tds:XAddr>http://h/{i}</tds:XAddr></tds:Service>")
    };
    let at = |n: usize| {
        body_of(&env(&format!(
            "<tds:GetServicesResponse>{}</tds:GetServicesResponse>",
            (0..n).map(svc).collect::<String>()
        )))
    };
    let full = GetServices::parse_response(&at(MAX_SERVICES)).unwrap();
    assert_eq!((full.services.len(), full.truncated), (MAX_SERVICES, false));
    let over = GetServices::parse_response(&at(MAX_SERVICES + 1)).unwrap();
    assert_eq!((over.services.len(), over.truncated), (MAX_SERVICES, true));
}

#[test]
fn a_request_for_another_operation_is_refused_by_name() {
    let body = body_of(&env("<trt:GetProfiles/>"));
    assert!(matches!(GetServices::parse_request(&body), Err(Error::WrongOperation { expected: "GetServices", .. })));
    assert!(media::GetProfiles::parse_request(&body).is_ok());
    // The same local name in another namespace is another operation.
    assert!(media2::GetProfiles::parse_request(&body).is_err());
    let no_token = body_of(&env("<trt:GetStreamUri/>"));
    assert_eq!(media::GetStreamUri::parse_request(&no_token), Err(Error::Missing("ProfileToken")));
}
