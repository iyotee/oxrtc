#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;

#[test]
fn percent_escapes_are_decoded_and_a_plus_is_kept() {
    assert_eq!(percent_decode("AXIS%20M1065-LW"), "AXIS M1065-LW");
    assert_eq!(percent_decode("Cam+1"), "Cam+1");
    assert_eq!(percent_decode("caf%C3%A9"), "caf\u{e9}");
    // Not two hex digits: kept as written, never an error and never a panic.
    assert_eq!(percent_decode("100%"), "100%");
    assert_eq!(percent_decode("a%zzb%4"), "a%zzb%4");
    // A lone continuation byte is not UTF-8: replaced.
    assert_eq!(percent_decode("x%80y"), "x\u{fffd}y");
    assert_eq!(percent_decode(""), "");
}

#[test]
fn encoding_and_decoding_agree() {
    for text in ["My Cam", "a/b", "caf\u{e9} 100%", "~._-", "", "+ &=?#"] {
        assert_eq!(percent_decode(&percent_encode(text)), text);
    }
    assert_eq!(percent_encode("My Cam"), "My%20Cam");
}

#[test]
fn a_hikvision_style_scope_list_is_read() {
    let scopes = [
        "onvif://www.onvif.org/type/video_encoder",
        "onvif://www.onvif.org/type/audio_encoder",
        "onvif://www.onvif.org/location/country/china",
        "onvif://www.onvif.org/name/DS-2CD2143G0-I",
        "onvif://www.onvif.org/hardware/DS-2CD2143G0-I",
        "onvif://www.onvif.org/Profile/Streaming",
        "onvif://www.onvif.org/MAC/c0:56:e3:aa:bb:cc",
        "onvif://www.onvif.org/Profile/S",
    ];
    let s = OnvifScopes::parse(&scopes);
    assert_eq!(s.name.as_deref(), Some("DS-2CD2143G0-I"));
    assert_eq!(s.hardware.as_deref(), Some("DS-2CD2143G0-I"));
    assert_eq!(s.locations, ["country/china"]);
    assert_eq!(s.types, ["video_encoder", "audio_encoder"]);
    assert_eq!(s.profiles, [Profile::Streaming, Profile::S]);
    assert_eq!(s.other, ["onvif://www.onvif.org/MAC/c0:56:e3:aa:bb:cc"]);
    assert!(s.streams());
    assert!(s.has_type("VIDEO_ENCODER"));
}

#[test]
fn scheme_host_and_category_are_read_without_regard_to_case() {
    let s = OnvifScopes::parse(&["ONVIF://WWW.ONVIF.ORG/NAME/Front%20Door", "onvif://www.onvif.org/profile/t"]);
    assert_eq!(s.name.as_deref(), Some("Front Door"));
    assert_eq!(s.profiles, [Profile::T]);
}

#[test]
fn the_first_name_wins_and_repeats_are_dropped() {
    let s = OnvifScopes::parse(&[
        "onvif://www.onvif.org/name/First",
        "onvif://www.onvif.org/name/Second",
        "onvif://www.onvif.org/Profile/S",
        "onvif://www.onvif.org/Profile/S",
        "onvif://www.onvif.org/type/PTZ",
        "onvif://www.onvif.org/type/PTZ",
    ]);
    assert_eq!(s.name.as_deref(), Some("First"));
    assert_eq!(s.profiles, [Profile::S]);
    assert_eq!(s.types, ["PTZ"]);
}

#[test]
fn a_name_that_is_the_last_scope_is_read() {
    // go2rtc 1.9.15's findScope cuts at the next space and reads "" here.
    let s = OnvifScopes::parse(&["onvif://www.onvif.org/name/Last"]);
    assert_eq!(s.name.as_deref(), Some("Last"));
}

#[test]
fn an_empty_value_and_foreign_scopes_are_kept_apart() {
    let s = OnvifScopes::parse(&[
        "onvif://www.onvif.org/name/",
        "onvif://www.onvif.org/name",
        "http://example.com/name/x",
        "urn:uuid:1",
    ]);
    assert_eq!(s.name, None);
    assert_eq!(s.other.len(), 4);
    assert!(!s.streams());
}

#[test]
fn unknown_profiles_are_kept_as_written() {
    let s = OnvifScopes::parse(&["onvif://www.onvif.org/Profile/Q"]);
    assert_eq!(s.profiles, [Profile::Other("Q".into())]);
    assert!(!s.streams());
}

#[test]
fn built_scopes_read_back() {
    let built = [
        name_scope("Cam 1/a"),
        hardware_scope("HW+2"),
        location_scope("country/Côte d'Ivoire"),
        type_scope("Network_Video_Transmitter"),
        profile_scope(&Profile::G),
    ];
    let s = OnvifScopes::parse(&built);
    assert_eq!(s.name.as_deref(), Some("Cam 1/a"));
    assert_eq!(s.hardware.as_deref(), Some("HW+2"));
    assert_eq!(s.locations, ["country/Côte d'Ivoire"]);
    assert_eq!(s.types, ["Network_Video_Transmitter"]);
    assert_eq!(s.profiles, [Profile::G]);
    assert!(s.other.is_empty());
    assert_eq!(built[0], "onvif://www.onvif.org/name/Cam%201%2Fa");
}

#[test]
fn a_short_or_multibyte_string_never_panics_the_base_test() {
    assert_eq!(strip_base("onvif"), None);
    assert_eq!(strip_base("onvif://www.onvif.or\u{e9}/x"), None);
    assert_eq!(strip_base("onvif://www.onvif.org/"), Some(""));
}
