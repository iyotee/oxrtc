//! Every operation go2rtc 1.9.15 answers that this crate types, read with the
//! typed parser (F18 OVA3 review). `tests/fixtures/go2rtc_1.9.15_wide/` holds
//! the 29 answers of the reference binary, recorded on probed loopback ports
//! with one stream (`cam1`), to the requests this crate builds
//! (`fixtures/oxrtc_built/*.req.xml`): the same bytes a user's go2rtc sends
//! back, tabs and indentation included. Each answer is read, then written
//! again by the builder of the other side and read back equal.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::{body_of, response_back};
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::{device, device_net, device_sys, device_time, media, media_cfg, media_opt};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/go2rtc_1.9.15_wide");

fn answer<O: Operation>(file: &str) -> O::Response
where
    O::Response: PartialEq + std::fmt::Debug,
{
    let text = std::fs::read_to_string(format!("{DIR}/{file}.xml")).expect("fixture");
    let read = O::parse_response(&body_of(&text)).unwrap_or_else(|e| panic!("{file}: {e}"));
    let again = response_back::<O>(&read);
    assert_eq!(read, again, "{file}: written and read back");
    read
}

#[test]
fn go2rtcs_device_answers_are_read_and_written_back() {
    let info = answer::<device::GetDeviceInformation>("device__GetDeviceInformation");
    assert!(!info.manufacturer.is_empty() || !info.model.is_empty());
    answer::<device::GetCapabilities>("device__GetCapabilities");
    let services = answer::<device::GetServices>("device__GetServices");
    assert!(!services.services.is_empty());
    answer::<device_net::GetDns>("device__GetDNS");
    answer::<device_net::GetNtp>("device__GetNTP");
    answer::<device_net::GetHostname>("device__GetHostname");
    answer::<device_net::GetNetworkDefaultGateway>("device__GetNetworkDefaultGateway");
    answer::<device_net::GetNetworkInterfaces>("device__GetNetworkInterfaces");
    answer::<device_net::GetNetworkProtocols>("device__GetNetworkProtocols");
    answer::<device_sys::GetDiscoveryMode>("device__GetDiscoveryMode");
    answer::<device_sys::GetScopes>("device__GetScopes");
    answer::<device_sys::GetServiceCapabilities>("device__GetServiceCapabilities");
    answer::<device_sys::SystemReboot>("device__SystemReboot");
    answer::<device_time::GetSystemDateAndTime>("device__GetSystemDateAndTime");
    answer::<device_time::SetSystemDateAndTime>("device__SetSystemDateAndTime");
}

#[test]
fn go2rtcs_media_answers_are_read_and_written_back() {
    let profiles = answer::<media::GetProfiles>("media__GetProfiles");
    assert!(!profiles.profiles.is_empty());
    answer::<media::GetProfile>("media__GetProfile");
    assert!(answer::<media::GetStreamUri>("media__GetStreamUri").uri.starts_with("rtsp://"));
    assert!(!answer::<media::GetSnapshotUri>("media__GetSnapshotUri").uri.is_empty());
    answer::<media::GetServiceCapabilities>("media__GetServiceCapabilities");
    answer::<media_cfg::GetVideoSources>("media__GetVideoSources");
    answer::<media_cfg::GetAudioSources>("media__GetAudioSources");
    answer::<media_cfg::GetVideoSourceConfigurations>("media__GetVideoSourceConfigurations");
    answer::<media_cfg::GetVideoSourceConfiguration>("media__GetVideoSourceConfiguration");
    answer::<media_cfg::GetVideoEncoderConfigurations>("media__GetVideoEncoderConfigurations");
    // go2rtc names this answer's element `tt:VideoEncoderConfiguration`, where the
    // WSDL says `Configuration`: it was refused as "missing Configuration".
    let encoder = answer::<media_cfg::GetVideoEncoderConfiguration>("media__GetVideoEncoderConfiguration");
    assert_eq!((encoder.token.as_str(), encoder.width, encoder.height), ("vec", 1920, 1080));
    assert_eq!((encoder.fps, encoder.bitrate, encoder.gov_length), (Some(30.0), Some(8192), Some(10)));
    answer::<media_cfg::GetAudioSourceConfigurations>("media__GetAudioSourceConfigurations");
    answer::<media_cfg::GetAudioEncoderConfigurations>("media__GetAudioEncoderConfigurations");
    answer::<media_opt::GetVideoEncoderConfigurationOptions>("media__GetVideoEncoderConfigurationOptions");
}
