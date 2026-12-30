//! The data of the Imaging service (F18 OVA5): `tt:ImagingSettings20`,
//! `tt:ImagingOptions20` and `tt:MoveOptions20`. Every field is optional: a
//! camera writes what it has, and a `SetImagingSettings` carries only what
//! changes.

use crate::media_opt::{Range, range_kid, write_range};
use crate::tree::Node;
use crate::value::{MAX_ENTRIES, NodeExt, f64_text, limited, parse_f64};
use crate::writer::Writer;

/// The settings that are one number, by element name, in no particular order.
pub const LEVELS: [&str; 4] = ["Brightness", "ColorSaturation", "Contrast", "Sharpness"];
/// The numbers of `tt:Exposure20`, in the schema's order.
pub const EXPOSURE_FIELDS: [&str; 9] =
    ["MinExposureTime", "MaxExposureTime", "MinGain", "MaxGain", "MinIris", "MaxIris", "ExposureTime", "Gain", "Iris"];
const FOCUS_FIELDS: [&str; 3] = ["DefaultSpeed", "NearLimit", "FarLimit"];
const WHITE_BALANCE_FIELDS: [&str; 2] = ["CrGain", "CbGain"];
const WHITE_BALANCE_RANGES: [&str; 2] = ["YrGain", "YbGain"];

/// Numbers by element name.
pub type Fields = Vec<(&'static str, f64)>;
/// Ranges by element name.
pub type Ranges = Vec<(&'static str, Range)>;

/// A feature that has a mode (`ON`, `OFF`) and a level.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModeLevel {
    /// The mode.
    pub mode: String,
    /// The level.
    pub level: Option<f64>,
}

/// A feature with a mode and numbers: exposure and white balance.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModeFields {
    /// `AUTO` or `MANUAL`.
    pub mode: String,
    /// `Priority` (`LowNoise`, `FrameRate`), of exposure only.
    pub priority: Option<String>,
    /// The numbers given.
    pub values: Fields,
}

/// The focus settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FocusSettings {
    /// `AUTO` or `MANUAL`.
    pub mode: String,
    /// `DefaultSpeed`, `NearLimit`, `FarLimit`.
    pub values: Fields,
}

/// `tt:ImagingSettings20`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImagingSettings {
    /// `Brightness`, `ColorSaturation`, `Contrast`, `Sharpness` ([`LEVELS`]).
    pub levels: Fields,
    /// `ON`, `OFF` or `AUTO`: whether the infrared cut filter is in place.
    pub ir_cut_filter: Option<String>,
    /// Backlight compensation.
    pub backlight: Option<ModeLevel>,
    /// Exposure.
    pub exposure: Option<ModeFields>,
    /// Focus.
    pub focus: Option<FocusSettings>,
    /// Wide dynamic range.
    pub wide_dynamic_range: Option<ModeLevel>,
    /// White balance.
    pub white_balance: Option<ModeFields>,
}

impl ImagingSettings {
    /// The level called `name`.
    pub fn level(&self, name: &str) -> Option<f64> {
        self.levels.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }
}

fn mode(node: &Node) -> String {
    node.kid_text("Mode").unwrap_or_default().to_string()
}

fn fields(node: &Node, names: &[&'static str]) -> Fields {
    names.iter().filter_map(|n| Some((*n, node.kid_f64(n)?))).collect()
}

fn ranges(node: &Node, names: &[&'static str]) -> Ranges {
    names.iter().filter_map(|n| Some((*n, range_kid(node, n)?))).collect()
}

fn mode_level(node: &Node) -> ModeLevel {
    ModeLevel { mode: mode(node), level: node.kid_f64("Level") }
}

/// Reads the settings held by `node`.
pub fn parse_settings(node: &Node) -> ImagingSettings {
    ImagingSettings {
        levels: fields(node, &LEVELS),
        ir_cut_filter: node.kid_text("IrCutFilter").map(str::to_string),
        backlight: node.kid("BacklightCompensation").map(mode_level),
        exposure: node.kid("Exposure").map(|n| ModeFields {
            mode: mode(n),
            priority: n.kid_text("Priority").map(str::to_string),
            values: fields(n, &EXPOSURE_FIELDS),
        }),
        focus: node.kid("Focus").map(|n| FocusSettings {
            mode: n.kid_text("AutoFocusMode").unwrap_or_default().to_string(),
            values: fields(n, &FOCUS_FIELDS),
        }),
        wide_dynamic_range: node.kid("WideDynamicRange").map(mode_level),
        white_balance: node.kid("WhiteBalance").map(|n| ModeFields {
            mode: mode(n),
            priority: None,
            values: fields(n, &WHITE_BALANCE_FIELDS),
        }),
    }
}

fn number(w: &mut Writer, name: &str, value: f64) {
    w.element("tt", name, &[], &f64_text(value));
}

fn named(w: &mut Writer, list: &[(&'static str, f64)], names: &[&str]) {
    for name in names {
        if let Some((_, v)) = list.iter().find(|(n, _)| n == name) {
            number(w, name, *v);
        }
    }
}

/// Writes a `Mode`, left out when empty: a settings change may set the level alone.
fn write_mode(w: &mut Writer, name: &str, value: &str) {
    if !value.is_empty() {
        w.element("tt", name, &[], value);
    }
}

fn write_mode_level(w: &mut Writer, name: &str, m: &Option<ModeLevel>) {
    let Some(m) = m else { return };
    w.open("tt", name, &[]);
    write_mode(w, "Mode", &m.mode);
    if let Some(v) = m.level {
        number(w, "Level", v);
    }
    w.close("tt", name);
}

/// Writes `s` as `<prefix:local>`, the children in the schema's order.
pub fn write_settings(w: &mut Writer, prefix: &str, local: &str, s: &ImagingSettings) {
    w.open(prefix, local, &[]);
    write_mode_level(w, "BacklightCompensation", &s.backlight);
    named(w, &s.levels, &["Brightness", "ColorSaturation", "Contrast"]);
    if let Some(e) = &s.exposure {
        w.open("tt", "Exposure", &[]);
        write_mode(w, "Mode", &e.mode);
        if let Some(p) = &e.priority {
            w.element("tt", "Priority", &[], p);
        }
        named(w, &e.values, &EXPOSURE_FIELDS);
        w.close("tt", "Exposure");
    }
    if let Some(f) = &s.focus {
        w.open("tt", "Focus", &[]);
        write_mode(w, "AutoFocusMode", &f.mode);
        named(w, &f.values, &FOCUS_FIELDS);
        w.close("tt", "Focus");
    }
    if let Some(v) = &s.ir_cut_filter {
        w.element("tt", "IrCutFilter", &[], v);
    }
    named(w, &s.levels, &["Sharpness"]);
    write_mode_level(w, "WideDynamicRange", &s.wide_dynamic_range);
    if let Some(b) = &s.white_balance {
        w.open("tt", "WhiteBalance", &[]);
        write_mode(w, "Mode", &b.mode);
        named(w, &b.values, &WHITE_BALANCE_FIELDS);
        w.close("tt", "WhiteBalance");
    }
    w.close(prefix, local);
}

/// The modes a feature takes and the range of each of its numbers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModeOptions {
    /// The modes.
    pub modes: Vec<String>,
    /// The priorities, of exposure only.
    pub priorities: Vec<String>,
    /// The ranges by element name.
    pub ranges: Ranges,
}

/// `tt:ImagingOptions20`: what a `SetImagingSettings` may ask.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImagingOptions {
    /// The ranges of [`LEVELS`].
    pub levels: Ranges,
    /// The values the infrared cut filter takes.
    pub ir_cut_filter_modes: Vec<String>,
    /// Backlight compensation (`Level`).
    pub backlight: Option<ModeOptions>,
    /// Exposure ([`EXPOSURE_FIELDS`]).
    pub exposure: Option<ModeOptions>,
    /// Focus (`DefaultSpeed`, `NearLimit`, `FarLimit`; the modes are
    /// `AutoFocusModes`).
    pub focus: Option<ModeOptions>,
    /// Wide dynamic range (`Level`).
    pub wide_dynamic_range: Option<ModeOptions>,
    /// White balance (`YrGain`, `YbGain`).
    pub white_balance: Option<ModeOptions>,
}

fn words<'a>(node: &'a Node, name: &'a str) -> Vec<String> {
    limited(node.kids(name).map(|n| n.text_of().to_string()).filter(|t| !t.is_empty()), MAX_ENTRIES).0
}

fn mode_options(node: &Node, mode_name: &str, names: &[&'static str]) -> ModeOptions {
    ModeOptions { modes: words(node, mode_name), priorities: words(node, "Priority"), ranges: ranges(node, names) }
}

/// Reads the options held by `node`.
pub fn parse_options(node: &Node) -> ImagingOptions {
    let part =
        |name: &str, mode_name: &str, names: &[&'static str]| node.kid(name).map(|n| mode_options(n, mode_name, names));
    ImagingOptions {
        levels: ranges(node, &LEVELS),
        ir_cut_filter_modes: words(node, "IrCutFilterModes"),
        backlight: part("BacklightCompensation", "Mode", &["Level"]),
        exposure: part("Exposure", "Mode", &EXPOSURE_FIELDS),
        focus: part("Focus", "AutoFocusModes", &FOCUS_FIELDS),
        wide_dynamic_range: part("WideDynamicRange", "Mode", &["Level"]),
        white_balance: part("WhiteBalance", "Mode", &WHITE_BALANCE_RANGES),
    }
}

fn named_ranges(w: &mut Writer, list: &[(&'static str, Range)], names: &[&str]) {
    for name in names {
        if let Some((_, r)) = list.iter().find(|(n, _)| n == name) {
            write_range(w, name, r);
        }
    }
}

fn write_words(w: &mut Writer, name: &str, list: &[String]) {
    for word in list.iter().filter(|t| !t.is_empty()) {
        w.element("tt", name, &[], word);
    }
}

fn write_mode_options(w: &mut Writer, name: &str, mode_name: &str, names: &[&str], m: &Option<ModeOptions>) {
    let Some(m) = m else { return };
    w.open("tt", name, &[]);
    write_words(w, mode_name, &m.modes);
    write_words(w, "Priority", &m.priorities);
    named_ranges(w, &m.ranges, names);
    w.close("tt", name);
}

/// Writes `o` as `<prefix:local>`, the children in the schema's order.
pub fn write_options(w: &mut Writer, prefix: &str, local: &str, o: &ImagingOptions) {
    w.open(prefix, local, &[]);
    write_mode_options(w, "BacklightCompensation", "Mode", &["Level"], &o.backlight);
    named_ranges(w, &o.levels, &["Brightness", "ColorSaturation", "Contrast"]);
    write_mode_options(w, "Exposure", "Mode", &EXPOSURE_FIELDS, &o.exposure);
    write_mode_options(w, "Focus", "AutoFocusModes", &FOCUS_FIELDS, &o.focus);
    write_words(w, "IrCutFilterModes", &o.ir_cut_filter_modes);
    named_ranges(w, &o.levels, &["Sharpness"]);
    write_mode_options(w, "WideDynamicRange", "Mode", &["Level"], &o.wide_dynamic_range);
    write_mode_options(w, "WhiteBalance", "Mode", &WHITE_BALANCE_RANGES, &o.white_balance);
    w.close(prefix, local);
}

/// A focus move: one of the three kinds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FocusMove {
    /// To a position.
    Absolute {
        /// The position.
        position: f64,
        /// How fast.
        speed: Option<f64>,
    },
    /// By a distance.
    Relative {
        /// The distance.
        distance: f64,
        /// How fast.
        speed: Option<f64>,
    },
    /// Until stopped.
    Continuous {
        /// The speed; its sign is the direction.
        speed: f64,
    },
}

/// Reads a `tt:FocusMove`.
pub fn parse_focus_move(node: &Node) -> Option<FocusMove> {
    let speed = |n: &Node| n.kid_text("Speed").and_then(parse_f64);
    if let Some(n) = node.kid("Absolute") {
        return Some(FocusMove::Absolute { position: n.kid_f64("Position")?, speed: speed(n) });
    }
    if let Some(n) = node.kid("Relative") {
        return Some(FocusMove::Relative { distance: n.kid_f64("Distance")?, speed: speed(n) });
    }
    node.kid("Continuous").and_then(speed).map(|speed| FocusMove::Continuous { speed })
}

/// Writes `m` as `<prefix:local>`.
pub fn write_focus_move(w: &mut Writer, prefix: &str, local: &str, m: &FocusMove) {
    let (kind, first, speed) = match *m {
        FocusMove::Absolute { position, speed } => ("Absolute", Some(("Position", position)), speed),
        FocusMove::Relative { distance, speed } => ("Relative", Some(("Distance", distance)), speed),
        FocusMove::Continuous { speed } => ("Continuous", None, Some(speed)),
    };
    w.open(prefix, local, &[]);
    w.open("tt", kind, &[]);
    if let Some((name, value)) = first {
        number(w, name, value);
    }
    if let Some(v) = speed {
        number(w, "Speed", v);
    }
    w.close("tt", kind);
    w.close(prefix, local);
}

/// `tt:MoveOptions20`: the focus moves the source takes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoveOptions {
    /// `Position` and `Speed` of an absolute move, when it has one.
    pub absolute: Option<Ranges>,
    /// `Distance` and `Speed` of a relative move.
    pub relative: Option<Ranges>,
    /// `Speed` of a continuous move.
    pub continuous: Option<Ranges>,
}

const MOVE_KINDS: [(&str, &[&str]); 3] =
    [("Absolute", &["Position", "Speed"]), ("Relative", &["Distance", "Speed"]), ("Continuous", &["Speed"])];

/// Reads the move options held by `node`.
pub fn parse_move_options(node: &Node) -> MoveOptions {
    let [absolute, relative, continuous] = MOVE_KINDS.map(|(kind, names)| node.kid(kind).map(|n| ranges(n, names)));
    MoveOptions { absolute, relative, continuous }
}

/// Writes `o` as `<prefix:local>`.
pub fn write_move_options(w: &mut Writer, prefix: &str, local: &str, o: &MoveOptions) {
    w.open(prefix, local, &[]);
    for ((kind, names), list) in MOVE_KINDS.iter().zip([&o.absolute, &o.relative, &o.continuous]) {
        if let Some(list) = list {
            w.open("tt", kind, &[]);
            named_ranges(w, list, names);
            w.close("tt", kind);
        }
    }
    w.close(prefix, local);
}
