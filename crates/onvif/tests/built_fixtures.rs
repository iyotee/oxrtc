//! What this crate's builders write, kept as files (F18 OVA3). Every typed
//! message is built as a SOAP 1.2 request and answer from representative
//! values and compared with `tests/fixtures/oxrtc_built/<service>__<Op>.<req|resp>.xml`;
//! those files are what `tests/zeep/check_with_zeep.py` feeds to
//! onvif-zeep-async 4.3.0's own WSDL-driven deserializer (the reader Home
//! Assistant uses), so the proof is run once with Python and kept, and CI
//! needs no Python. `OXRTC_WRITE_FIXTURES=1 cargo test -p oxrtc-onvif --test
//! built_fixtures` rewrites the files after a deliberate change to a builder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::full_profile;
use oxrtc_onvif::clock::{DateTime, SystemDateTime};
use oxrtc_onvif::config::{AudioSourceConfig, Bounds, MetadataConfig, VideoSourceConfig};
use oxrtc_onvif::device::{Capabilities, DeviceInfo, Service, ServiceList};
use oxrtc_onvif::device_net::{Dns, Hostname, NetworkInterface, NetworkProtocol, Ntp};
use oxrtc_onvif::device_sys::{DiscoveryMode, Scope, ScopeList, User};
use oxrtc_onvif::encoder::{AudioEncoderConfig, AudioEncoding, VideoEncoderConfig, VideoEncoding};
use oxrtc_onvif::media::{MediaUri, ProfileList, StreamType, StreamUriRequest, TransportProtocol};
use oxrtc_onvif::media_cfg::{AudioSource, VideoSource};
use oxrtc_onvif::media_opt::{AudioOptions, OptionsQuery, Range, VideoCodecOptions, VideoSourceOptions};
use oxrtc_onvif::op::{Operation, request_envelope, response_envelope};
use oxrtc_onvif::soap::Version;
use oxrtc_onvif::svc_caps::ServiceCaps;
use oxrtc_onvif::{device, device_net, device_sys, device_time, media, media_cfg, media_opt, media2, media2_cfg};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxrtc_built");

fn check(service: &str, name: &str, kind: &str, text: &str) {
    let path = format!("{DIR}/{service}__{name}.{kind}.xml");
    if std::env::var_os("OXRTC_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(DIR).unwrap();
        std::fs::write(&path, text).unwrap();
    }
    let kept =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e} (run with OXRTC_WRITE_FIXTURES=1)"));
    assert_eq!(kept.replace("\r\n", "\n"), text, "{path} is not what the builder writes now");
}

fn case<O: Operation>(service: &str, req: &O::Request, resp: &O::Response) {
    check(service, O::NAME, "req", &request_envelope::<O>(Version::V12, req));
    check(service, O::NAME, "resp", &response_envelope::<O>(Version::V12, resp));
}

fn flags(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The flags of each service, in the group order its WSDL declares.
fn caps(service: &str) -> ServiceCaps {
    match service {
        "device" => ServiceCaps {
            attrs: vec![],
            groups: vec![
                ("Network".into(), flags(&[("IPFilter", "false"), ("ZeroConfiguration", "false"), ("NTP", "1")])),
                ("Security".into(), flags(&[("TLS1.2", "true"), ("HttpDigest", "true"), ("UsernameToken", "true")])),
                ("System".into(), flags(&[("DiscoveryResolve", "false"), ("SystemLogging", "false")])),
            ],
        },
        "media" => ServiceCaps {
            attrs: flags(&[("SnapshotUri", "true"), ("Rotation", "false")]),
            groups: vec![
                ("ProfileCapabilities".into(), flags(&[("MaximumNumberOfProfiles", "8")])),
                (
                    "StreamingCapabilities".into(),
                    flags(&[("RTPMulticast", "false"), ("RTP_TCP", "true"), ("RTP_RTSP_TCP", "true")]),
                ),
            ],
        },
        _ => ServiceCaps {
            attrs: flags(&[("SnapshotUri", "true"), ("Rotation", "false")]),
            groups: vec![
                ("ProfileCapabilities".into(), flags(&[("MaximumNumberOfProfiles", "8")])),
                ("StreamingCapabilities".into(), flags(&[("RTSPStreaming", "true"), ("RTPMulticast", "false")])),
            ],
        },
    }
}

fn when(h: u32) -> DateTime {
    DateTime { year: 2026, month: 12, day: 15, hour: h, minute: 30, second: 5 }
}

fn vsc() -> VideoSourceConfig {
    VideoSourceConfig {
        token: "vsc".into(),
        name: "VSC".into(),
        source_token: "vs0".into(),
        bounds: Some(Bounds { x: 0, y: 0, width: 1280, height: 720 }),
    }
}

fn asc() -> AudioSourceConfig {
    AudioSourceConfig { token: "asc".into(), name: "ASC".into(), source_token: "as0".into() }
}

fn vec_(encoding: VideoEncoding) -> VideoEncoderConfig {
    full_profile("p").video_encoder.map(|v| VideoEncoderConfig { encoding, ..v }).unwrap()
}

fn aec(encoding: AudioEncoding) -> AudioEncoderConfig {
    AudioEncoderConfig { token: "aec".into(), name: "AEC".into(), encoding, bitrate: Some(64), sample_rate: Some(16) }
}

fn md() -> MetadataConfig {
    MetadataConfig { token: "md".into(), name: "MD".into() }
}

fn codec(encoding: VideoEncoding) -> VideoCodecOptions {
    VideoCodecOptions {
        encoding,
        resolutions: vec![(1920, 1080), (1280, 720)],
        gov_length: Some(Range { min: 1.0, max: 150.0 }),
        fps: Some(Range { min: 1.0, max: 30.0 }),
        bitrate: Some(Range { min: 64.0, max: 16384.0 }),
        encoding_interval: Some(Range { min: 1.0, max: 1.0 }),
        quality: Some(Range { min: 1.0, max: 6.0 }),
        profiles: vec!["Main".into(), "High".into()],
    }
}

fn aopt(encoding: AudioEncoding) -> Vec<AudioOptions> {
    vec![AudioOptions { encoding, bitrates: vec![32, 64], sample_rates: vec![8, 16] }]
}

fn query() -> OptionsQuery {
    OptionsQuery { config_token: Some("c".into()), profile_token: Some("p".into()) }
}

fn s(x: &str) -> String {
    x.to_string()
}

#[test]
fn the_device_service_messages_are_what_was_kept() {
    let dev = "device";
    case::<device::GetDeviceInformation>(
        dev,
        &(),
        &DeviceInfo {
            manufacturer: s("Acme"),
            model: s("C1"),
            firmware_version: s("1.0"),
            serial_number: s("SN1"),
            hardware_id: s("hw"),
        },
    );
    let services = ServiceList {
        services: vec![
            Service {
                namespace: s("http://www.onvif.org/ver10/device/wsdl"),
                xaddr: s("http://h/onvif/device"),
                version: Some((2, 5)),
                capabilities: vec![],
            },
            Service {
                namespace: s("http://www.onvif.org/ver10/media/wsdl"),
                xaddr: s("http://h/onvif/media"),
                version: Some((2, 5)),
                capabilities: vec![(s("SnapshotUri"), s("true"))],
            },
        ],
        truncated: false,
    };
    case::<device::GetServices>(dev, &true, &services);
    let c = Capabilities {
        analytics: None,
        device: Some(s("http://h/onvif/device")),
        events: Some(s("http://h/onvif/events")),
        imaging: Some(s("http://h/onvif/imaging")),
        media: Some(s("http://h/onvif/media")),
        ptz: Some(s("http://h/onvif/ptz")),
        extensions: vec![],
        rtp_multicast: Some(false),
        rtp_tcp: Some(true),
        rtp_rtsp_tcp: Some(true),
        pull_point: Some(true),
    };
    case::<device::GetCapabilities>(dev, &vec![s("All")], &c);
    case::<device_sys::GetServiceCapabilities>(dev, &(), &caps(dev));
    let scopes = ScopeList {
        scopes: vec![
            Scope { fixed: true, item: s("onvif://www.onvif.org/type/video_encoder") },
            Scope { fixed: false, item: s("onvif://www.onvif.org/name/cam") },
        ],
        truncated: false,
    };
    case::<device_sys::GetScopes>(dev, &(), &scopes);
    let items = vec![s("onvif://www.onvif.org/location/lab")];
    case::<device_sys::AddScopes>(dev, &items, &());
    case::<device_sys::SetScopes>(dev, &items, &());
    case::<device_sys::RemoveScopes>(dev, &items, &items);
    case::<device_sys::GetDiscoveryMode>(dev, &(), &DiscoveryMode::Discoverable);
    case::<device_sys::SetDiscoveryMode>(dev, &DiscoveryMode::NonDiscoverable, &());
    case::<device_sys::GetEndpointReference>(dev, &(), &s("urn:uuid:5f8b1a54-7e64-4c19-8d1a-0f3c4d5e6f70"));
    case::<device_sys::GetWsdlUrl>(dev, &(), &s("http://www.onvif.org/Documents/"));
    case::<device_sys::GetUsers>(dev, &(), &vec![User { username: s("admin"), level: s("Administrator") }]);
    case::<device_sys::SystemReboot>(dev, &(), &s("Rebooting"));
    let t = SystemDateTime {
        date_time_type: Some(s("NTP")),
        daylight_savings: false,
        tz: Some(s("CET-1CEST,M3.5.0,M10.5.0/3")),
        utc: Some(when(10)),
        local: Some(when(11)),
    };
    case::<device_time::GetSystemDateAndTime>(dev, &(), &t);
    let set = SystemDateTime { local: None, date_time_type: Some(s("Manual")), tz: Some(s("UTC0")), ..t };
    case::<device_time::SetSystemDateAndTime>(dev, &set, &());
    case::<device_net::GetHostname>(dev, &(), &Hostname { from_dhcp: false, name: Some(s("cam-1")) });
    case::<device_net::GetDns>(
        dev,
        &(),
        &Dns { from_dhcp: false, search_domain: vec![s("lan")], servers: vec![s("192.168.1.1")] },
    );
    case::<device_net::GetNtp>(dev, &(), &Ntp { from_dhcp: false, servers: vec![s("10.0.0.1"), s("pool.ntp.org")] });
    let nif = NetworkInterface {
        token: s("eth0"),
        enabled: true,
        name: s("eth0"),
        hw_address: s("aa:bb:cc:dd:ee:ff"),
        mtu: Some(1500),
        ipv4: vec![(s("192.168.1.9"), 24)],
        dhcp: false,
    };
    case::<device_net::GetNetworkInterfaces>(dev, &(), &vec![nif]);
    case::<device_net::GetNetworkProtocols>(
        dev,
        &(),
        &vec![NetworkProtocol { name: s("RTSP"), enabled: true, ports: vec![554] }],
    );
    case::<device_net::GetNetworkDefaultGateway>(dev, &(), &vec![s("192.168.1.1")]);
}

#[test]
fn the_media_service_messages_are_what_was_kept() {
    let m = "media";
    case::<media::GetServiceCapabilities>(m, &(), &caps(m));
    let list = ProfileList { profiles: vec![full_profile("p1"), full_profile("p2")], truncated: false };
    case::<media::GetProfiles>(m, &(), &list);
    case::<media::GetProfile>(m, &s("p1"), &full_profile("p1"));
    let req =
        StreamUriRequest { profile_token: s("p1"), stream: StreamType::Unicast, protocol: TransportProtocol::Rtsp };
    case::<media::GetStreamUri>(m, &req, &MediaUri::new("rtsp://h:554/live"));
    case::<media::GetSnapshotUri>(m, &s("p1"), &MediaUri::new("http://h/snap.jpg"));
    case::<media_cfg::GetVideoSources>(
        m,
        &(),
        &vec![VideoSource { token: s("vs0"), framerate: 25.0, width: 1920, height: 1080 }],
    );
    case::<media_cfg::GetAudioSources>(m, &(), &vec![AudioSource { token: s("as0"), channels: 1 }]);
    case::<media_cfg::GetVideoSourceConfigurations>(m, &(), &vec![vsc()]);
    case::<media_cfg::GetAudioSourceConfigurations>(m, &(), &vec![asc()]);
    case::<media_cfg::GetVideoEncoderConfigurations>(m, &(), &vec![vec_(VideoEncoding::H264)]);
    case::<media_cfg::GetAudioEncoderConfigurations>(m, &(), &vec![aec(AudioEncoding::Aac)]);
    case::<media_cfg::GetMetadataConfigurations>(m, &(), &vec![md()]);
    case::<media_cfg::GetVideoSourceConfiguration>(m, &s("vsc"), &vsc());
    case::<media_cfg::GetAudioSourceConfiguration>(m, &s("asc"), &asc());
    case::<media_cfg::GetVideoEncoderConfiguration>(m, &s("vec"), &vec_(VideoEncoding::Jpeg));
    case::<media_cfg::GetAudioEncoderConfiguration>(m, &s("aec"), &aec(AudioEncoding::G711));
    case::<media_opt::GetVideoEncoderConfigurationOptions>(
        m,
        &query(),
        &vec![codec(VideoEncoding::H264), codec(VideoEncoding::Jpeg)],
    );
    case::<media_opt::GetAudioEncoderConfigurationOptions>(m, &query(), &aopt(AudioEncoding::Aac));
    let vso = VideoSourceOptions {
        width: Some(Range { min: 320.0, max: 1920.0 }),
        height: Some(Range { min: 240.0, max: 1080.0 }),
        source_tokens: vec![s("vs0")],
    };
    case::<media_opt::GetVideoSourceConfigurationOptions>(m, &query(), &vso);
    case::<media_opt::GetAudioSourceConfigurationOptions>(m, &query(), &vec![s("as0")]);
}

#[test]
fn the_media2_service_messages_are_what_was_kept() {
    let m = "media2";
    case::<media2::GetServiceCapabilities>(m, &(), &caps(m));
    let req = media2::ProfilesRequest { token: Some(s("p1")), types: vec![s("All")] };
    let mut p = full_profile("p1");
    p.video_encoder = Some(vec_(VideoEncoding::H265));
    p.audio_encoder = Some(aec(AudioEncoding::Pcma));
    case::<media2::GetProfiles>(m, &req, &ProfileList { profiles: vec![p], truncated: false });
    let sreq = media2::StreamUriRequest { profile_token: s("p1"), protocol: media2::Protocol::Rtsp };
    case::<media2::GetStreamUri>(m, &sreq, &s("rtsp://h:554/live"));
    case::<media2::GetSnapshotUri>(m, &s("p1"), &s("http://h/snap.jpg"));
    let q = query();
    case::<media2_cfg::GetVideoSourceConfigurations>(m, &q, &vec![vsc()]);
    case::<media2_cfg::GetAudioSourceConfigurations>(m, &q, &vec![asc()]);
    case::<media2_cfg::GetVideoEncoderConfigurations>(m, &q, &vec![vec_(VideoEncoding::H265)]);
    case::<media2_cfg::GetAudioEncoderConfigurations>(m, &q, &vec![aec(AudioEncoding::Opus)]);
    case::<media2_cfg::GetMetadataConfigurations>(m, &q, &vec![md()]);
    let mut c = codec(VideoEncoding::H265);
    c.encoding_interval = None;
    case::<media_opt::v20::GetVideoEncoderConfigurationOptions>(m, &q, &vec![c]);
    case::<media_opt::v20::GetAudioEncoderConfigurationOptions>(m, &q, &aopt(AudioEncoding::Pcmu));
    let vso = VideoSourceOptions {
        width: Some(Range { min: 320.0, max: 1920.0 }),
        height: Some(Range { min: 240.0, max: 1080.0 }),
        source_tokens: vec![s("vs0")],
    };
    case::<media_opt::v20::GetVideoSourceConfigurationOptions>(m, &q, &vso);
    case::<media_opt::v20::GetAudioSourceConfigurationOptions>(m, &q, &vec![s("as0")]);
}
