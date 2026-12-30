//! Round-trip helpers shared by the typed-message tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_onvif::config::{AudioSourceConfig, Bounds, MetadataConfig, PtzConfig, VideoSourceConfig};
use oxrtc_onvif::encoder::{AudioEncoderConfig, AudioEncoding, VideoEncoderConfig, VideoEncoding};
use oxrtc_onvif::op::{Operation, request_envelope, response_envelope};
use oxrtc_onvif::profile::Profile;
use oxrtc_onvif::soap::{Envelope, Version};
use oxrtc_onvif::xml::Limits;

/// Builds `req` as a whole request in each SOAP version, reads it back with
/// the operation's own request parser, and checks the two versions agree.
pub fn request_back<O: Operation>(req: &O::Request) -> O::Request
where
    O::Request: PartialEq + std::fmt::Debug,
{
    let mut last = None;
    for v in [Version::V11, Version::V12] {
        let text = request_envelope::<O>(v, req);
        let env = Envelope::parse(text.as_bytes(), Limits::DEFAULT).unwrap_or_else(|e| panic!("{e}: {text}"));
        let got = O::parse_request(&env.body).unwrap_or_else(|e| panic!("{e}: {text}"));
        if let Some(prev) = &last {
            assert_eq!(prev, &got);
        }
        last = Some(got);
    }
    last.unwrap()
}

/// The same for the answer.
pub fn response_back<O: Operation>(resp: &O::Response) -> O::Response
where
    O::Response: PartialEq + std::fmt::Debug,
{
    let mut last = None;
    for v in [Version::V11, Version::V12] {
        let text = response_envelope::<O>(v, resp);
        let env = Envelope::parse(text.as_bytes(), Limits::DEFAULT).unwrap_or_else(|e| panic!("{e}: {text}"));
        let got = O::parse_response(&env.body).unwrap_or_else(|e| panic!("{e}: {text}"));
        if let Some(prev) = &last {
            assert_eq!(prev, &got);
        }
        last = Some(got);
    }
    last.unwrap()
}

/// Reads `xml` (a whole envelope) and returns its body element.
pub fn body_of(xml: &str) -> oxrtc_onvif::tree::Node {
    Envelope::parse(xml.as_bytes(), Limits::DEFAULT).unwrap_or_else(|e| panic!("{e}")).body
}

/// A profile with every configuration, for the tests that need one.
pub fn full_profile(token: &str) -> Profile {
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
        ptz: Some(PtzConfig {
            token: "ptz".into(),
            name: "PTZ".into(),
            node_token: "node".into(),
            ..PtzConfig::default()
        }),
        metadata: Some(MetadataConfig { token: "md".into(), name: "MD".into() }),
    }
}

/// Where the built messages are kept.
const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxrtc_built");

fn check_fixture(service: &str, name: &str, kind: &str, text: &str) {
    let path = format!("{DIR}/{service}__{name}.{kind}.xml");
    if std::env::var_os("OXRTC_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(DIR).unwrap();
        std::fs::write(&path, text).unwrap();
    }
    let kept =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e} (run with OXRTC_WRITE_FIXTURES=1)"));
    assert_eq!(kept.replace("\r\n", "\n"), text, "{path} is not what the builder writes now");
}

/// Builds `req` and `resp` and compares each with its kept file.
pub fn case<O: Operation>(service: &str, req: &O::Request, resp: &O::Response) {
    check_fixture(service, O::NAME, "req", &request_envelope::<O>(Version::V12, req));
    check_fixture(service, O::NAME, "resp", &response_envelope::<O>(Version::V12, resp));
}

/// Representative Imaging, PTZ and Events values (F18 OVA5).
pub mod control;
