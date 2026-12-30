//! Representative values of the Imaging, PTZ and Events messages (F18 OVA5),
//! shared by the round-trip tests and the kept fixtures.
#![allow(dead_code)]

use std::time::Duration;

use oxrtc_onvif::config::{PtzConfig, PtzDefaultSpaces};
use oxrtc_onvif::events::{EventProperties, ItemDescription, Topic};
use oxrtc_onvif::imaging_settings::{
    FocusSettings, ImagingOptions, ImagingSettings, ModeFields, ModeLevel, ModeOptions, MoveOptions,
};
use oxrtc_onvif::media_opt::Range;
use oxrtc_onvif::notification::{Notification, PropertyOperation};
use oxrtc_onvif::ptz::{MoveState, PtzStatus};
use oxrtc_onvif::ptz_nodes::{PtzConfiguration, PtzNode, SpaceKind};
use oxrtc_onvif::ptz_presets::{Preset, PresetList};
use oxrtc_onvif::ptz_types::{PtzVector, SpaceRange, Vector1, Vector2, spaces};

fn range(min: f64, max: f64) -> Range {
    Range { min, max }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// A vector naming its spaces.
pub fn vector(pan: f64, tilt: f64, zoom: f64) -> PtzVector {
    PtzVector {
        pan_tilt: Some(Vector2 { x: pan, y: tilt, space: Some(spaces::PAN_TILT_POSITION.into()) }),
        zoom: Some(Vector1 { x: zoom, space: Some(spaces::ZOOM_POSITION.into()) }),
    }
}

fn space(uri: &str, two: bool) -> SpaceRange {
    SpaceRange { uri: uri.into(), x: range(-1.0, 1.0), y: two.then(|| range(-1.0, 1.0)) }
}

pub fn node() -> PtzNode {
    PtzNode {
        token: "node".into(),
        name: "PTZ node".into(),
        spaces: vec![
            (SpaceKind::AbsolutePanTilt, space(spaces::PAN_TILT_POSITION, true)),
            (SpaceKind::AbsoluteZoom, space(spaces::ZOOM_POSITION, false)),
            (SpaceKind::RelativePanTilt, space(spaces::PAN_TILT_TRANSLATION, true)),
            (SpaceKind::RelativeZoom, space(spaces::ZOOM_TRANSLATION, false)),
            (SpaceKind::ContinuousPanTilt, space(spaces::PAN_TILT_VELOCITY, true)),
            (SpaceKind::ContinuousZoom, space(spaces::ZOOM_VELOCITY, false)),
            (SpaceKind::PanTiltSpeed, space(spaces::PAN_TILT_SPEED, false)),
            (SpaceKind::ZoomSpeed, space(spaces::ZOOM_SPEED, false)),
        ],
        max_presets: 32,
        home_supported: true,
        aux_commands: vec!["tt:Wiper|On".into(), "tt:Wiper|Off".into()],
    }
}

pub fn configuration() -> PtzConfiguration {
    PtzConfiguration {
        config: PtzConfig {
            token: "ptz".into(),
            name: "PTZ".into(),
            node_token: "node".into(),
            spaces: PtzDefaultSpaces {
                absolute_pan_tilt: Some(spaces::PAN_TILT_POSITION.into()),
                absolute_zoom: Some(spaces::ZOOM_POSITION.into()),
                relative_pan_tilt: Some(spaces::PAN_TILT_TRANSLATION.into()),
                relative_zoom: Some(spaces::ZOOM_TRANSLATION.into()),
                continuous_pan_tilt: Some(spaces::PAN_TILT_VELOCITY.into()),
                continuous_zoom: Some(spaces::ZOOM_VELOCITY.into()),
            },
            timeout: Some(Duration::from_secs(10)),
        },
        default_speed: Some(PtzVector::new(0.5, 0.5, 0.5)),
        pan_tilt_limits: Some(space(spaces::PAN_TILT_POSITION, true)),
        zoom_limits: Some(space(spaces::ZOOM_POSITION, false)),
    }
}

pub fn presets() -> PresetList {
    PresetList {
        presets: vec![
            Preset { token: "1".into(), name: Some("Door & gate".into()), position: Some(vector(0.25, -0.5, 0.0)) },
            Preset { token: "2".into(), name: None, position: None },
        ],
        truncated: false,
    }
}

pub fn status() -> PtzStatus {
    PtzStatus {
        position: Some(vector(0.1, 0.2, 0.3)),
        pan_tilt: Some(MoveState::Moving),
        zoom: Some(MoveState::Idle),
        error: Some("NO error".into()),
        utc: Some(1_800_000_000),
    }
}

pub fn settings() -> ImagingSettings {
    ImagingSettings {
        levels: vec![("Brightness", 50.0), ("ColorSaturation", 60.0), ("Contrast", 40.0), ("Sharpness", 5.5)],
        ir_cut_filter: Some("AUTO".into()),
        backlight: Some(ModeLevel { mode: "OFF".into(), level: Some(0.0) }),
        exposure: Some(ModeFields {
            mode: "MANUAL".into(),
            priority: Some("LowNoise".into()),
            values: vec![("ExposureTime", 40000.0), ("Gain", 2.0), ("Iris", 1.0)],
        }),
        focus: Some(FocusSettings { mode: "AUTO".into(), values: vec![("DefaultSpeed", 1.0), ("NearLimit", 0.1)] }),
        wide_dynamic_range: Some(ModeLevel { mode: "ON".into(), level: Some(20.0) }),
        white_balance: Some(ModeFields {
            mode: "AUTO".into(),
            priority: None,
            values: vec![("CrGain", 1.0), ("CbGain", 1.5)],
        }),
    }
}

fn mode_options(modes: &[&str], ranges: &[(&'static str, f64)]) -> ModeOptions {
    ModeOptions {
        modes: modes.iter().map(|m| m.to_string()).collect(),
        priorities: vec![],
        ranges: ranges.iter().map(|(n, max)| (*n, range(0.0, *max))).collect(),
    }
}

pub fn options() -> ImagingOptions {
    let mut exposure = mode_options(&["AUTO", "MANUAL"], &[("MinExposureTime", 1.0), ("Gain", 100.0)]);
    exposure.priorities = vec!["LowNoise".into(), "FrameRate".into()];
    ImagingOptions {
        levels: vec![
            ("Brightness", range(0.0, 100.0)),
            ("ColorSaturation", range(0.0, 100.0)),
            ("Contrast", range(0.0, 100.0)),
            ("Sharpness", range(0.0, 15.0)),
        ],
        ir_cut_filter_modes: vec!["ON".into(), "OFF".into(), "AUTO".into()],
        backlight: Some(mode_options(&["OFF", "ON"], &[("Level", 10.0)])),
        exposure: Some(exposure),
        focus: Some(mode_options(&["AUTO", "MANUAL"], &[("DefaultSpeed", 1.0), ("FarLimit", 10.0)])),
        wide_dynamic_range: Some(mode_options(&["OFF", "ON"], &[("Level", 100.0)])),
        white_balance: Some(mode_options(&["AUTO", "MANUAL"], &[("YrGain", 10.0), ("YbGain", 10.0)])),
    }
}

pub fn move_options() -> MoveOptions {
    MoveOptions {
        absolute: Some(vec![("Position", range(0.0, 1.0)), ("Speed", range(0.0, 1.0))]),
        relative: Some(vec![("Distance", range(-1.0, 1.0))]),
        continuous: Some(vec![("Speed", range(-1.0, 1.0))]),
    }
}

pub fn motion() -> Notification {
    Notification {
        topic: "tns1:RuleEngine/CellMotionDetector/Motion".into(),
        source: pairs(&[("VideoSourceConfigurationToken", "vsc"), ("Rule", "MyMotionDetectorRule")]),
        key: vec![],
        data: pairs(&[("IsMotion", "true")]),
        utc: Some(1_800_000_000),
        operation: Some(PropertyOperation::Changed),
    }
}

pub fn input() -> Notification {
    Notification {
        topic: "tns1:Device/Trigger/DigitalInput".into(),
        source: pairs(&[("InputToken", "in1")]),
        key: pairs(&[("Index", "0")]),
        data: pairs(&[("LogicalState", "false")]),
        utc: Some(1_800_000_001),
        operation: Some(PropertyOperation::Initialized),
    }
}

fn item(name: &str, kind: &str) -> ItemDescription {
    ItemDescription { name: name.into(), kind: kind.into() }
}

fn topic(path: &[&str], source: &str, data: &str) -> Topic {
    Topic {
        path: path.iter().map(|s| s.to_string()).collect(),
        namespace: None,
        is_property: true,
        source: vec![item(source, "tt:ReferenceToken")],
        data: vec![item(data, "xs:boolean")],
    }
}

pub fn properties() -> EventProperties {
    EventProperties::of(vec![
        topic(&["VideoSource", "MotionAlarm"], "Source", "State"),
        topic(&["RuleEngine", "CellMotionDetector", "Motion"], "VideoSourceConfigurationToken", "IsMotion"),
        topic(&["RuleEngine", "TamperDetector", "Tamper"], "VideoSourceConfigurationToken", "IsTamper"),
    ])
}
