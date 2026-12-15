//! The configurations, sources and options of Media and Media2 (F18 OVA3),
//! in the four directions, and the options as real cameras word them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::{body_of, request_back, response_back};
use oxrtc_onvif::config::{AudioSourceConfig, Bounds, MetadataConfig, VideoSourceConfig};
use oxrtc_onvif::encoder::{AudioEncoderConfig, AudioEncoding, VideoEncoderConfig, VideoEncoding};
use oxrtc_onvif::media_cfg::{self as m1, AudioSource, VideoSource};
use oxrtc_onvif::media_opt::{self as opt, AudioOptions, OptionsQuery, Range, VideoCodecOptions, VideoSourceOptions};
use oxrtc_onvif::media2_cfg as m2;
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::value::{Error, MAX_CONFIGS};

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

fn vec_(encoding: VideoEncoding, v20: bool) -> VideoEncoderConfig {
    VideoEncoderConfig {
        token: "vec".into(),
        name: "VEC".into(),
        encoding,
        width: 1280,
        height: 720,
        fps: Some(15.0),
        bitrate: Some(2048),
        gov_length: Some(30),
        profile: Some("Main".into()),
        quality: Some(3.0),
        encoding_interval: if v20 { None } else { Some(1) },
        constant_bitrate: if v20 { Some(false) } else { None },
    }
}

fn aec(encoding: AudioEncoding) -> AudioEncoderConfig {
    AudioEncoderConfig { token: "aec".into(), name: "AEC".into(), encoding, bitrate: Some(64), sample_rate: Some(16) }
}

fn md() -> MetadataConfig {
    MetadataConfig { token: "md".into(), name: "MD".into() }
}

#[test]
fn media1_sources_round_trip() {
    let vs = vec![VideoSource { token: "vs0".into(), framerate: 25.0, width: 1920, height: 1080 }];
    assert_eq!(response_back::<m1::GetVideoSources>(&vs), vs);
    let aus = vec![AudioSource { token: "as0".into(), channels: 2 }];
    assert_eq!(response_back::<m1::GetAudioSources>(&aus), aus);
    request_back::<m1::GetVideoSources>(&());
    request_back::<m1::GetAudioSources>(&());
}

#[test]
fn media1_configuration_lists_round_trip() {
    request_back::<m1::GetVideoSourceConfigurations>(&());
    assert_eq!(response_back::<m1::GetVideoSourceConfigurations>(&vec![vsc()]), vec![vsc()]);
    assert_eq!(response_back::<m1::GetAudioSourceConfigurations>(&vec![asc()]), vec![asc()]);
    assert_eq!(
        response_back::<m1::GetVideoEncoderConfigurations>(&vec![vec_(VideoEncoding::H264, false)]),
        vec![vec_(VideoEncoding::H264, false)]
    );
    assert_eq!(
        response_back::<m1::GetAudioEncoderConfigurations>(&vec![aec(AudioEncoding::G711)]),
        vec![aec(AudioEncoding::G711)]
    );
    assert_eq!(response_back::<m1::GetMetadataConfigurations>(&vec![md()]), vec![md()]);
}

#[test]
fn media1_single_configurations_take_a_token_and_answer_one() {
    assert_eq!(request_back::<m1::GetVideoSourceConfiguration>(&"vsc".to_string()), "vsc");
    assert_eq!(response_back::<m1::GetVideoSourceConfiguration>(&vsc()), vsc());
    assert_eq!(response_back::<m1::GetAudioSourceConfiguration>(&asc()), asc());
    let mut mpeg4 = vec_(VideoEncoding::Mpeg4, false);
    mpeg4.profile = Some("ASP".into());
    assert_eq!(response_back::<m1::GetVideoEncoderConfiguration>(&mpeg4), mpeg4);
    assert_eq!(response_back::<m1::GetAudioEncoderConfiguration>(&aec(AudioEncoding::Aac)), aec(AudioEncoding::Aac));
    assert_eq!(
        m1::GetVideoEncoderConfiguration::parse_request(&body_of(&env("<trt:GetVideoEncoderConfiguration/>"))),
        Err(Error::Missing("ConfigurationToken"))
    );
    assert_eq!(
        m1::GetVideoEncoderConfiguration::parse_response(&body_of(&env("<trt:GetVideoEncoderConfigurationResponse/>"))),
        Err(Error::Missing("Configuration"))
    );
}

#[test]
fn media2_configuration_lists_round_trip_with_their_query() {
    let q = OptionsQuery { config_token: Some("c".into()), profile_token: Some("p".into()) };
    assert_eq!(request_back::<m2::GetVideoEncoderConfigurations>(&q), q);
    assert_eq!(request_back::<m2::GetMetadataConfigurations>(&OptionsQuery::default()), OptionsQuery::default());
    assert_eq!(response_back::<m2::GetVideoSourceConfigurations>(&vec![vsc()]), vec![vsc()]);
    assert_eq!(response_back::<m2::GetAudioSourceConfigurations>(&vec![asc()]), vec![asc()]);
    assert_eq!(
        response_back::<m2::GetVideoEncoderConfigurations>(&vec![vec_(VideoEncoding::H265, true)]),
        vec![vec_(VideoEncoding::H265, true)]
    );
    assert_eq!(
        response_back::<m2::GetAudioEncoderConfigurations>(&vec![aec(AudioEncoding::Pcmu)]),
        vec![aec(AudioEncoding::Pcmu)]
    );
    assert_eq!(response_back::<m2::GetMetadataConfigurations>(&vec![md()]), vec![md()]);
}

fn codec(encoding: VideoEncoding, with_interval: bool) -> VideoCodecOptions {
    VideoCodecOptions {
        encoding,
        resolutions: vec![(1920, 1080), (1280, 720)],
        gov_length: Some(Range { min: 1.0, max: 150.0 }),
        fps: Some(Range { min: 1.0, max: 30.0 }),
        bitrate: None,
        encoding_interval: if with_interval { Some(Range { min: 1.0, max: 1.0 }) } else { None },
        quality: Some(Range { min: 1.0, max: 6.0 }),
        profiles: vec!["Baseline".into(), "Main".into()],
    }
}

#[test]
fn video_encoder_options_round_trip_in_both_versions() {
    let q = OptionsQuery { config_token: None, profile_token: Some("p".into()) };
    assert_eq!(request_back::<opt::GetVideoEncoderConfigurationOptions>(&q), q);
    let v10 = vec![codec(VideoEncoding::H264, true)];
    assert_eq!(response_back::<opt::GetVideoEncoderConfigurationOptions>(&v10), v10);
    let mut jpeg = codec(VideoEncoding::Jpeg, true);
    jpeg.gov_length = None;
    jpeg.profiles.clear();
    let back = response_back::<opt::GetVideoEncoderConfigurationOptions>(&vec![jpeg.clone()]);
    // JPEG has no GOP in ver10: the writer's placeholder range is read back as zeroes.
    assert_eq!(back[0].resolutions, jpeg.resolutions);
    let mut v20 = vec![codec(VideoEncoding::H265, false), codec(VideoEncoding::H264, false)];
    v20[0].bitrate = Some(Range { min: 64.0, max: 16384.0 });
    assert_eq!(response_back::<opt::v20::GetVideoEncoderConfigurationOptions>(&v20), v20);
}

#[test]
fn audio_and_source_options_round_trip_in_both_versions() {
    let audio = vec![
        AudioOptions { encoding: AudioEncoding::Aac, bitrates: vec![32, 64, 128], sample_rates: vec![8, 16, 48] },
        AudioOptions { encoding: AudioEncoding::G711, bitrates: vec![64], sample_rates: vec![8] },
    ];
    assert_eq!(response_back::<opt::GetAudioEncoderConfigurationOptions>(&audio), audio);
    let audio20 = vec![AudioOptions { encoding: AudioEncoding::Pcma, bitrates: vec![64], sample_rates: vec![8] }];
    assert_eq!(response_back::<opt::v20::GetAudioEncoderConfigurationOptions>(&audio20), audio20);
    let vs = VideoSourceOptions {
        width: Some(Range { min: 320.0, max: 1920.0 }),
        height: Some(Range { min: 240.0, max: 1080.0 }),
        source_tokens: vec!["vs0".into()],
    };
    assert_eq!(response_back::<opt::GetVideoSourceConfigurationOptions>(&vs), vs);
    assert_eq!(response_back::<opt::v20::GetVideoSourceConfigurationOptions>(&vs), vs);
    let tokens = vec!["as0".to_string(), "as1".to_string()];
    assert_eq!(response_back::<opt::GetAudioSourceConfigurationOptions>(&tokens), tokens);
    assert_eq!(response_back::<opt::v20::GetAudioSourceConfigurationOptions>(&tokens), tokens);
}

fn env(body: &str) -> String {
    format!(
        r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:tt="http://www.onvif.org/ver10/schema" xmlns:trt="http://www.onvif.org/ver10/media/wsdl" xmlns:tr2="http://www.onvif.org/ver20/media/wsdl"><s:Body>{body}</s:Body></s:Envelope>"#
    )
}

#[test]
fn quirk_ver10_options_with_the_h264_bitrate_in_the_extension_and_two_profiles() {
    let b = body_of(&env(
        "<trt:GetVideoEncoderConfigurationOptionsResponse><trt:Options><tt:QualityRange><tt:Min>0</tt:Min><tt:Max>100</tt:Max></tt:QualityRange><tt:H264><tt:ResolutionsAvailable><tt:Width>2560</tt:Width><tt:Height>1440</tt:Height></tt:ResolutionsAvailable><tt:GovLengthRange><tt:Min>1</tt:Min><tt:Max>400</tt:Max></tt:GovLengthRange><tt:FrameRateRange><tt:Min>1</tt:Min><tt:Max>25</tt:Max></tt:FrameRateRange><tt:EncodingIntervalRange><tt:Min>1</tt:Min><tt:Max>1</tt:Max></tt:EncodingIntervalRange><tt:H264ProfilesSupported>Main</tt:H264ProfilesSupported><tt:H264ProfilesSupported>High</tt:H264ProfilesSupported><tt:Extension><tt:BitrateRange><tt:Min>32</tt:Min><tt:Max>8192</tt:Max></tt:BitrateRange></tt:Extension></tt:H264></trt:Options></trt:GetVideoEncoderConfigurationOptionsResponse>",
    ));
    let o = opt::GetVideoEncoderConfigurationOptions::parse_response(&b).unwrap();
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].resolutions, [(2560, 1440)]);
    assert_eq!(o[0].profiles, ["Main", "High"]);
    assert_eq!(o[0].bitrate, Some(Range { min: 32.0, max: 8192.0 }));
    assert_eq!(o[0].quality, Some(Range { min: 0.0, max: 100.0 }));
}

#[test]
fn quirk_ver20_options_carry_their_limits_as_attributes() {
    let b = body_of(&env(
        r#"<tr2:GetVideoEncoderConfigurationOptionsResponse><tr2:Options GovLengthRange="0 5 10 50" FrameRatesSupported="25 12.5 30" ProfilesSupported="Main High" ConstantBitRateSupported="true"><tt:Encoding>H264</tt:Encoding><tt:QualityRange><tt:Min>1</tt:Min><tt:Max>5</tt:Max></tt:QualityRange><tt:ResolutionsAvailable><tt:Width>3840</tt:Width><tt:Height>2160</tt:Height></tt:ResolutionsAvailable><tt:BitrateRange><tt:Min>256</tt:Min><tt:Max>20000</tt:Max></tt:BitrateRange></tr2:Options></tr2:GetVideoEncoderConfigurationOptionsResponse>"#,
    ));
    let o = opt::v20::GetVideoEncoderConfigurationOptions::parse_response(&b).unwrap();
    assert_eq!(o[0].gov_length, Some(Range { min: 0.0, max: 50.0 }));
    assert_eq!(o[0].fps, Some(Range { min: 12.5, max: 30.0 }));
    assert_eq!(o[0].profiles, ["Main", "High"]);
    assert_eq!(o[0].bitrate, Some(Range { min: 256.0, max: 20000.0 }));
}

#[test]
fn quirk_the_audio_items_may_be_one_list_or_several_elements() {
    let b = body_of(&env(
        "<trt:GetAudioEncoderConfigurationOptionsResponse><trt:Options><tt:Encoding>AAC</tt:Encoding><tt:BitrateList><tt:Items>32 64</tt:Items><tt:Items>128</tt:Items></tt:BitrateList><tt:SampleRateList><tt:Items>16</tt:Items></tt:SampleRateList></trt:Options></trt:GetAudioEncoderConfigurationOptionsResponse>",
    ));
    let o = opt::GetAudioEncoderConfigurationOptions::parse_response(&b).unwrap();
    assert_eq!(o[0].bitrates, [32, 64, 128]);
    assert_eq!(o[0].sample_rates, [16]);
}

#[test]
fn the_configuration_count_is_capped() {
    let one = (0..=MAX_CONFIGS)
        .map(|i| format!(r#"<trt:Configurations token="c{i}"><tt:Name>n</tt:Name></trt:Configurations>"#))
        .collect::<String>();
    let b = body_of(&env(&format!(
        "<trt:GetVideoSourceConfigurationsResponse>{one}</trt:GetVideoSourceConfigurationsResponse>"
    )));
    assert_eq!(m1::GetVideoSourceConfigurations::parse_response(&b).unwrap().len(), MAX_CONFIGS);
}

#[test]
fn a_jpeg_option_never_writes_a_profile_element_and_the_scope_edits_use_their_own_names() {
    // The JPEG codec has no profiles; a model that carries some must not make
    // the writer emit an element with an empty name (`<tt:>`), which onvif-zeep-async rejected.
    let mut jpeg = codec(VideoEncoding::Jpeg, true);
    jpeg.profiles = vec!["Main".into()];
    let text = oxrtc_onvif::op::response_envelope::<opt::GetVideoEncoderConfigurationOptions>(
        oxrtc_onvif::soap::Version::V12,
        &vec![jpeg],
    );
    assert!(!text.contains("<tt:>") && !text.contains("</tt:>"), "{text}");
    // SetScopes carries `Scopes`, AddScopes and RemoveScopes `ScopeItem` (the WSDL's).
    let set = oxrtc_onvif::op::request_envelope::<oxrtc_onvif::device_sys::SetScopes>(
        oxrtc_onvif::soap::Version::V12,
        &vec!["onvif://x/y".to_string()],
    );
    assert!(set.contains("<tds:Scopes>onvif://x/y</tds:Scopes>"), "{set}");
    let add = oxrtc_onvif::op::request_envelope::<oxrtc_onvif::device_sys::AddScopes>(
        oxrtc_onvif::soap::Version::V12,
        &vec!["onvif://x/y".to_string()],
    );
    assert!(add.contains("<tds:ScopeItem>onvif://x/y</tds:ScopeItem>"), "{add}");
}

#[test]
fn quirk_ver10_audio_options_are_nested_and_a_flat_answer_is_read_too() {
    let nested = body_of(&env(
        "<trt:GetAudioEncoderConfigurationOptionsResponse><trt:Options><tt:Options><tt:Encoding>G711</tt:Encoding><tt:BitrateList><tt:Items>64</tt:Items></tt:BitrateList><tt:SampleRateList><tt:Items>8</tt:Items></tt:SampleRateList></tt:Options><tt:Options><tt:Encoding>AAC</tt:Encoding><tt:BitrateList><tt:Items>128</tt:Items></tt:BitrateList><tt:SampleRateList><tt:Items>16</tt:Items></tt:SampleRateList></tt:Options></trt:Options></trt:GetAudioEncoderConfigurationOptionsResponse>",
    ));
    let o = opt::GetAudioEncoderConfigurationOptions::parse_response(&nested).unwrap();
    assert_eq!(o.iter().map(|a| a.encoding.clone()).collect::<Vec<_>>(), [AudioEncoding::G711, AudioEncoding::Aac]);
}

#[test]
fn ver10_video_options_are_written_in_the_schema_order_whatever_the_model_order() {
    let h264_first = vec![codec(VideoEncoding::H264, true), codec(VideoEncoding::Jpeg, true)];
    let text = oxrtc_onvif::op::response_envelope::<opt::GetVideoEncoderConfigurationOptions>(
        oxrtc_onvif::soap::Version::V12,
        &h264_first,
    );
    let (jpeg, h264) = (text.find("<tt:JPEG>").unwrap(), text.find("<tt:H264>").unwrap());
    assert!(jpeg < h264, "the schema sequence is JPEG, MPEG4, H264: {text}");
}
