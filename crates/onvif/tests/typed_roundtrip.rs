//! Every typed message of OVA3, in the four directions, through a whole SOAP
//! envelope (F18 OVA3): what a builder writes, the parser of the other side
//! reads back unchanged. Shared by the later groups of messages through
//! `tests/common/mod.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::{request_back, response_back};
use oxrtc_onvif::config::{AudioSourceConfig, Bounds, MetadataConfig, PtzConfig, VideoSourceConfig};
use oxrtc_onvif::device::{
    Capabilities, DeviceInfo, GetCapabilities, GetDeviceInformation, GetServices, Service, ServiceList,
};
use oxrtc_onvif::encoder::{AudioEncoderConfig, AudioEncoding, VideoEncoderConfig, VideoEncoding};
use oxrtc_onvif::media::{self, MediaUri, ProfileList, StreamType, StreamUriRequest, TransportProtocol};
use oxrtc_onvif::media2::{self, ProfilesRequest, Protocol};
use oxrtc_onvif::profile::Profile;

fn full_profile(token: &str) -> Profile {
    Profile {
        token: token.into(),
        name: format!("name of {token}"),
        fixed: true,
        video_source: Some(VideoSourceConfig {
            token: "vsc".into(),
            name: "VSC".into(),
            source_token: "vs0".into(),
            bounds: Some(Bounds { x: 0, y: 0, width: 1920, height: 1080 }),
        }),
        audio_source: Some(AudioSourceConfig { token: "asc".into(), name: "ASC".into(), source_token: "as0".into() }),
        video_encoder: Some(VideoEncoderConfig {
            token: "vec".into(),
            name: "VEC".into(),
            encoding: VideoEncoding::H264,
            width: 1920,
            height: 1080,
            fps: Some(25.0),
            bitrate: Some(4096),
            gov_length: Some(50),
            profile: Some("High".into()),
            quality: Some(5.0),
            encoding_interval: None,
            constant_bitrate: None,
        }),
        audio_encoder: Some(AudioEncoderConfig {
            token: "aec".into(),
            name: "AEC".into(),
            encoding: AudioEncoding::G711,
            bitrate: Some(64),
            sample_rate: Some(8),
        }),
        ptz: Some(PtzConfig { token: "ptz".into(), name: "PTZ".into(), node_token: "node".into() }),
        metadata: Some(MetadataConfig { token: "md".into(), name: "MD".into() }),
    }
}

#[test]
fn device_information_round_trips() {
    request_back::<GetDeviceInformation>(&());
    let info = DeviceInfo {
        manufacturer: "Acme & Sons".into(),
        model: "<Cam>".into(),
        firmware_version: "1.2.3".into(),
        serial_number: "SN-0001".into(),
        hardware_id: "hw".into(),
    };
    assert_eq!(response_back::<GetDeviceInformation>(&info), info);
}

#[test]
fn services_round_trip_with_their_capabilities_and_versions() {
    assert!(request_back::<GetServices>(&true));
    assert!(!request_back::<GetServices>(&false));
    let list = ServiceList {
        services: vec![
            Service {
                namespace: "http://www.onvif.org/ver10/device/wsdl".into(),
                xaddr: "http://10.0.0.7/onvif/device".into(),
                version: Some((2, 5)),
                capabilities: vec![],
            },
            Service {
                namespace: "http://www.onvif.org/ver20/media/wsdl".into(),
                xaddr: "http://10.0.0.7/onvif/media2".into(),
                version: Some((2, 6)),
                capabilities: vec![("SnapshotUri".into(), "true".into()), ("Rotation".into(), "false".into())],
            },
            Service {
                namespace: "urn:vendor:thing".into(),
                xaddr: "http://10.0.0.7/x".into(),
                version: None,
                capabilities: vec![("A".into(), "b".into())],
            },
        ],
        truncated: false,
    };
    let back = response_back::<GetServices>(&list);
    assert_eq!(back, list);
    assert_eq!(back.xaddr("http://www.onvif.org/ver20/media/wsdl"), Some("http://10.0.0.7/onvif/media2"));
}

#[test]
fn capabilities_round_trip_with_the_streaming_flags_and_the_extension_services() {
    assert_eq!(request_back::<GetCapabilities>(&vec!["All".into()]), vec!["All".to_string()]);
    let caps = Capabilities {
        analytics: Some("http://h/analytics".into()),
        device: Some("http://h/device".into()),
        events: Some("http://h/events".into()),
        imaging: Some("http://h/imaging".into()),
        media: Some("http://h/media".into()),
        ptz: Some("http://h/ptz".into()),
        extensions: vec![("DeviceIO".into(), "http://h/io".into()), ("Recording".into(), "http://h/rec".into())],
        rtp_multicast: Some(true),
        rtp_tcp: Some(false),
        rtp_rtsp_tcp: Some(true),
        pull_point: Some(true),
    };
    assert_eq!(response_back::<GetCapabilities>(&caps), caps);
}

#[test]
fn media1_profiles_round_trip_with_every_configuration() {
    request_back::<media::GetProfiles>(&());
    let list = ProfileList {
        profiles: vec![
            full_profile("p1"),
            Profile { token: "audio only".into(), name: "A".into(), ..Profile::default() },
        ],
        truncated: false,
    };
    let back = response_back::<media::GetProfiles>(&list);
    // ver10 carries no ConstantBitRate and keeps the encoding interval.
    let mut want = list.clone();
    if let Some(v) = want.profiles[0].video_encoder.as_mut() {
        v.encoding_interval = Some(1);
    }
    assert_eq!(back, want);
    let one = response_back::<media::GetProfile>(&full_profile("p9"));
    assert_eq!(one.token, "p9");
    assert_eq!(request_back::<media::GetProfile>(&"p 9".to_string()), "p 9");
}

#[test]
fn media1_stream_uri_round_trips_the_setup_and_the_validity() {
    let req = StreamUriRequest {
        profile_token: "p1".into(),
        stream: StreamType::Multicast,
        protocol: TransportProtocol::Tcp,
    };
    assert_eq!(request_back::<media::GetStreamUri>(&req), req);
    let uri = MediaUri {
        uri: "rtsp://h/a?x=1&y=2".into(),
        invalid_after_connect: true,
        invalid_after_reboot: false,
        timeout: "PT30S".into(),
    };
    assert_eq!(response_back::<media::GetStreamUri>(&uri), uri);
    assert_eq!(request_back::<media::GetSnapshotUri>(&"tok".to_string()), "tok");
    assert_eq!(
        response_back::<media::GetSnapshotUri>(&MediaUri::new("http://h/snap.jpg")),
        MediaUri::new("http://h/snap.jpg")
    );
}

#[test]
fn media2_profiles_round_trip_with_the_version_20_shapes() {
    let req = ProfilesRequest { token: Some("p1".into()), types: vec!["VideoSource".into(), "VideoEncoder".into()] };
    assert_eq!(request_back::<media2::GetProfiles>(&req), req);
    let mut p = full_profile("p1");
    p.audio_encoder.as_mut().unwrap().encoding = AudioEncoding::Pcma;
    p.video_encoder.as_mut().unwrap().constant_bitrate = Some(true);
    p.video_encoder.as_mut().unwrap().encoding = VideoEncoding::H265;
    let list = ProfileList { profiles: vec![p], truncated: false };
    assert_eq!(response_back::<media2::GetProfiles>(&list), list);
}

#[test]
fn media2_stream_and_snapshot_uri_round_trip() {
    let req = media2::StreamUriRequest { profile_token: "p1".into(), protocol: Protocol::RtspOverHttp };
    assert_eq!(request_back::<media2::GetStreamUri>(&req), req);
    let ws = media2::StreamUriRequest { profile_token: "p1".into(), protocol: Protocol::Other("RtspWs".into()) };
    assert_eq!(request_back::<media2::GetStreamUri>(&ws), ws);
    assert_eq!(response_back::<media2::GetStreamUri>(&"rtsp://h/s".to_string()), "rtsp://h/s");
    assert_eq!(request_back::<media2::GetSnapshotUri>(&"p1".to_string()), "p1");
    assert_eq!(response_back::<media2::GetSnapshotUri>(&"http://h/s.jpg".to_string()), "http://h/s.jpg");
}
