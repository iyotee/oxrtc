//! go2rtc 1.9.15's real `/onvif/` answers (F18 OVA1, OVA2), read with this
//! crate's parsers. The fixtures under `tests/fixtures/go2rtc_1.9.15/` were
//! recorded from the reference binary itself, run on a probed loopback port
//! with two streams (`cam1`, `cam2`) and SOAP 1.2 requests: each is the exact
//! body it answered, tabs and all.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_onvif::clock::SystemDateTime;
use oxrtc_onvif::soap::{Envelope, Version};
use oxrtc_onvif::xml::Limits;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/go2rtc_1.9.15");
const TDS: &str = "http://www.onvif.org/ver10/device/wsdl";
const TRT: &str = "http://www.onvif.org/ver10/media/wsdl";
const TT: &str = "http://www.onvif.org/ver10/schema";

fn read(name: &str) -> Envelope {
    let data = std::fs::read(format!("{DIR}/{name}.xml")).expect("fixture");
    Envelope::parse(&data, Limits::DEFAULT).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn every_answer_is_a_soap12_envelope_with_the_operation_it_answers() {
    for (name, ns, op) in [
        ("GetSystemDateAndTime", TDS, "GetSystemDateAndTimeResponse"),
        ("GetDeviceInformation", TDS, "GetDeviceInformationResponse"),
        ("GetCapabilities", TDS, "GetCapabilitiesResponse"),
        ("GetServices", TDS, "GetServicesResponse"),
        ("GetProfiles", TRT, "GetProfilesResponse"),
        ("GetStreamUri", TRT, "GetStreamUriResponse"),
        ("GetSnapshotUri", TRT, "GetSnapshotUriResponse"),
    ] {
        let env = read(name);
        assert_eq!(env.version, Version::V12, "{name}");
        assert!(env.operation.is(ns, op), "{name}: {:?}", env.operation);
    }
}

#[test]
fn the_profiles_are_both_read_with_their_tokens_and_the_tab_indented_text() {
    let env = read("GetProfiles");
    let tokens: Vec<&str> = env.body.children_named(TRT, "Profiles").filter_map(|p| p.attr(None, "token")).collect();
    assert_eq!(tokens, ["cam1", "cam2"]);
    let first = env.body.first_child(TRT, "Profiles").expect("profile");
    let name = first.first_child(TT, "Name").expect("name").text_of();
    assert_eq!(name, "cam1");
    let encoding = first.find_path(&[(TT, "VideoEncoderConfiguration"), (TT, "Encoding")]).expect("encoding");
    assert_eq!(encoding.text_of(), "H264", "the surrounding tabs are trimmed");
}

#[test]
fn the_stream_uri_and_the_device_information_are_read() {
    let uri =
        read("GetStreamUri").body.find_path(&[(TRT, "MediaUri"), (TT, "Uri")]).expect("uri").text_of().to_string();
    assert!(uri.starts_with("rtsp://127.0.0.1:") && uri.ends_with("/cam1"), "{uri}");
    let info = read("GetDeviceInformation");
    assert_eq!(info.body.first_child(TDS, "Model").expect("model").text_of(), "go2rtc");
    assert_eq!(info.body.first_child(TDS, "FirmwareVersion").expect("fw").text_of(), "1.9.15");
    assert_eq!(
        info.body.first_child(TDS, "Manufacturer").expect("manufacturer").text_of(),
        "",
        "an empty element is an empty text"
    );
}

#[test]
fn the_real_clock_answer_gives_utc_and_agrees_with_its_local_time_and_posix_zone() {
    let sdt = SystemDateTime::from_body(&read("GetSystemDateAndTime").body);
    assert_eq!(sdt.date_time_type.as_deref(), Some("NTP"));
    assert_eq!(sdt.tz.as_deref(), Some("GMT-01:00"), "POSIX: one hour EAST of UTC");
    let utc = sdt.device_utc().expect("utc");
    // The same answer with its UTCDateTime removed: LocalDateTime minus the zone gives the same UTC.
    let data = std::fs::read_to_string(format!("{DIR}/GetSystemDateAndTime.xml")).expect("fixture");
    let local_only = data.replace("UTCDateTime", "Ignored");
    let env = Envelope::parse(local_only.as_bytes(), Limits::DEFAULT).expect("parses");
    let from_local = SystemDateTime::from_body(&env.body);
    assert!(from_local.utc.is_none());
    assert_eq!(from_local.device_utc(), Some(utc));
    // A client at that second sees no skew at all.
    let clock = sdt.clock(utc * 1000, utc * 1000 + 40).expect("clock");
    assert_eq!(clock.offset_secs(), 0);
}
