//! What a notification means (F18 OVA5). The `tns1:` topics are the ones of
//! the ONVIF specifications (Core, Imaging, Analytics, Device IO); the vendor
//! topics are the shapes real cameras send that Home Assistant's parsers
//! (`onvif_parsers` 2.5.0) handle. A topic in neither list is
//! [`EventKind::Other`] with its raw path, never dropped.

use crate::notification::{Items, Notification, PropertyOperation, item};
use crate::value::parse_bool;

/// The kind of an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EventKind {
    /// Motion.
    Motion,
    /// The camera was covered, moved or defocused.
    Tamper,
    /// A digital input changed.
    DigitalInput,
    /// A relay changed.
    Relay,
    /// The whole scene changed.
    SceneChange,
    /// The image is too blurry.
    ImageTooBlurry,
    /// The image is too dark.
    ImageTooDark,
    /// The image is too bright.
    ImageTooBright,
    /// The video signal is lost.
    SignalLoss,
    /// Storage, fan, power supply or temperature failure.
    HardwareFailure,
    /// A sound was detected.
    Sound,
    /// Objects are inside a field.
    ObjectsInside,
    /// A line was crossed.
    LineCrossed,
    /// An intrusion.
    Intrusion,
    /// A person.
    Person,
    /// A vehicle.
    Vehicle,
    /// A face.
    Face,
    /// An animal.
    Animal,
    /// A package.
    Package,
    /// A visitor at the door.
    Visitor,
    /// An object, of a class the data names.
    Object,
    /// Any other topic.
    #[default]
    Other,
}

impl EventKind {
    /// A stable word for the API and the logs.
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Motion => "motion",
            EventKind::Tamper => "tamper",
            EventKind::DigitalInput => "digital_input",
            EventKind::Relay => "relay",
            EventKind::SceneChange => "scene_change",
            EventKind::ImageTooBlurry => "image_too_blurry",
            EventKind::ImageTooDark => "image_too_dark",
            EventKind::ImageTooBright => "image_too_bright",
            EventKind::SignalLoss => "signal_loss",
            EventKind::HardwareFailure => "hardware_failure",
            EventKind::Sound => "sound",
            EventKind::ObjectsInside => "objects_inside",
            EventKind::LineCrossed => "line_crossed",
            EventKind::Intrusion => "intrusion",
            EventKind::Person => "person",
            EventKind::Vehicle => "vehicle",
            EventKind::Face => "face",
            EventKind::Animal => "animal",
            EventKind::Package => "package",
            EventKind::Visitor => "visitor",
            EventKind::Object => "object",
            EventKind::Other => "other",
        }
    }
}

/// The topics, without `tns1:`. A path ending in `/` covers everything below it.
const TABLE: &[(&str, EventKind)] = &[
    ("VideoSource/MotionAlarm", EventKind::Motion),
    ("RuleEngine/CellMotionDetector/Motion", EventKind::Motion),
    ("RuleEngine/MotionRegionDetector/Motion", EventKind::Motion),
    ("RuleEngine/TamperDetector/Tamper", EventKind::Tamper),
    ("Device/Trigger/DigitalInput", EventKind::DigitalInput),
    ("Device/Trigger/Relay", EventKind::Relay),
    ("VideoSource/GlobalSceneChange/", EventKind::SceneChange),
    ("VideoSource/ImageTooBlurry/", EventKind::ImageTooBlurry),
    ("VideoSource/ImageTooDark/", EventKind::ImageTooDark),
    ("VideoSource/ImageTooBright/", EventKind::ImageTooBright),
    ("VideoSource/SignalLoss", EventKind::SignalLoss),
    ("Device/HardwareFailure/", EventKind::HardwareFailure),
    ("AudioAnalytics/Audio/DetectedSound", EventKind::Sound),
    ("RuleEngine/FieldDetector/ObjectsInside", EventKind::ObjectsInside),
    ("RuleEngine/LineDetector/Crossed", EventKind::LineCrossed),
    ("RuleEngine/ObjectDetection/Object", EventKind::Object),
    // Vendor shapes (TP-Link, Reolink, Hikvision, Ajax and others).
    ("Device/Trigger/tnshik:AlarmIn", EventKind::DigitalInput),
    ("RuleEngine/CellMotionDetector/Tamper", EventKind::Tamper),
    ("RuleEngine/CellMotionDetector/Intrusion", EventKind::Intrusion),
    ("RuleEngine/CellMotionDetector/LineCross", EventKind::LineCrossed),
    ("RuleEngine/LineCrossDetector/LineCross", EventKind::LineCrossed),
    ("RuleEngine/tnsajax:LineDetector/Crossing", EventKind::LineCrossed),
    ("RuleEngine/tnsajax:MotionDetector/Detection", EventKind::Motion),
    ("RuleEngine/CellMotionDetector/People", EventKind::Person),
    ("RuleEngine/PeopleDetector/People", EventKind::Person),
    ("RuleEngine/MyRuleDetector/PeopleDetect", EventKind::Person),
    ("UserAlarm/IVA/HumanShapeDetect", EventKind::Person),
    ("RuleEngine/MyRuleDetector/VehicleDetect", EventKind::Vehicle),
    ("RuleEngine/MyRuleDetector/FaceDetect", EventKind::Face),
    ("RuleEngine/MyRuleDetector/DogCatDetect", EventKind::Animal),
    ("RuleEngine/MyRuleDetector/Package", EventKind::Package),
    ("RuleEngine/MyRuleDetector/Visitor", EventKind::Visitor),
];

/// The data items that hold the state, in the order they are looked for.
const STATE_ITEMS: [&str; 6] = ["IsMotion", "State", "LogicalState", "IsTamper", "IsInside", "Failed"];
/// The source items that name what the event is about.
const SOURCE_ITEMS: [&str; 5] =
    ["VideoSourceConfigurationToken", "VideoSourceToken", "Source", "InputToken", "RelayToken"];

/// The kind of the topic `topic`.
pub fn kind_of(topic: &str) -> EventKind {
    let Some(path) = topic.strip_prefix("tns1:") else { return EventKind::Other };
    TABLE
        .iter()
        .find(|(t, _)| if t.ends_with('/') { path.starts_with(t) } else { path == *t })
        .map_or(EventKind::Other, |(_, k)| *k)
}

/// `true`/`false`, `1`/`0`, and a relay's `active`/`inactive`.
pub fn parse_state(value: &str) -> Option<bool> {
    let v = value.trim();
    parse_bool(v).or_else(|| {
        [("active", true), ("inactive", false), ("on", true), ("off", false)]
            .into_iter()
            .find(|(w, _)| w.eq_ignore_ascii_case(v))
            .map(|(_, s)| s)
    })
}

/// One decoded event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Event {
    /// What happened.
    pub kind: EventKind,
    /// The raw topic.
    pub topic: String,
    /// What it is about (the video source or input token).
    pub source: Option<String>,
    /// The name of the data item `value` comes from.
    pub name: String,
    /// Its value as sent.
    pub value: String,
    /// The value as a boolean, when it is one.
    pub state: Option<bool>,
    /// When, in Unix seconds.
    pub utc: Option<i64>,
    /// Initialized, changed or deleted.
    pub operation: Option<PropertyOperation>,
}

fn pick<'a>(items: &'a Items, preferred: &[&str]) -> Option<&'a (String, String)> {
    preferred.iter().find_map(|n| item(items, n).and(items.iter().find(|(k, _)| k == n))).or_else(|| items.first())
}

/// Decodes `n`: the data item that holds the state (else the first), and the
/// source item that names the camera's input.
pub fn decode(n: &Notification) -> Event {
    let data = pick(&n.data, &STATE_ITEMS);
    let value = data.map(|(_, v)| v.clone()).unwrap_or_default();
    Event {
        kind: kind_of(&n.topic),
        topic: n.topic.clone(),
        source: pick(&n.source, &SOURCE_ITEMS).map(|(_, v)| v.clone()),
        name: data.map(|(k, _)| k.clone()).unwrap_or_default(),
        state: parse_state(&value),
        value,
        utc: n.utc,
        operation: n.operation,
    }
}
