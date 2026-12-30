//! The configuration entities a profile is made of (F18 OVA3): the video and
//! audio sources, the PTZ and metadata configurations. Media (ver10) and
//! Media2 (ver20) name the root element of each differently
//! (`tt:VideoSourceConfiguration` against `tr2:VideoSource`) but the
//! children are the same `tt` elements, so one parser and one writer serve
//! both, the writer taking the root's name. The encoders, which differ in
//! their children, are in [`crate::encoder`].

use std::time::Duration;

use crate::duration;
use crate::tree::Node;
use crate::value::{NodeExt, attr_or_kid_u32};
use crate::writer::Writer;

/// A `tt:IntRectangle`: the part of the source the profile shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bounds {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// A video source configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoSourceConfig {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
    /// The token of the physical video source it reads.
    pub source_token: String,
    /// The area of that source, when the answer gave one.
    pub bounds: Option<Bounds>,
}

/// An audio source configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioSourceConfig {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
    /// The token of the physical audio source it reads.
    pub source_token: String,
}

/// A PTZ configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PtzConfig {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
    /// The PTZ node it drives.
    pub node_token: String,
    /// The coordinate spaces a move uses when it names none. A client reads
    /// their presence as "this kind of move works" (Home Assistant does).
    pub spaces: PtzDefaultSpaces,
    /// The move a `ContinuousMove` without a timeout is given.
    pub timeout: Option<Duration>,
}

/// The six default coordinate spaces of a PTZ configuration (space URIs).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PtzDefaultSpaces {
    /// `DefaultAbsolutePantTiltPositionSpace` (the schema's own spelling).
    pub absolute_pan_tilt: Option<String>,
    /// `DefaultAbsoluteZoomPositionSpace`.
    pub absolute_zoom: Option<String>,
    /// `DefaultRelativePanTiltTranslationSpace`.
    pub relative_pan_tilt: Option<String>,
    /// `DefaultRelativeZoomTranslationSpace`.
    pub relative_zoom: Option<String>,
    /// `DefaultContinuousPanTiltVelocitySpace`.
    pub continuous_pan_tilt: Option<String>,
    /// `DefaultContinuousZoomVelocitySpace`.
    pub continuous_zoom: Option<String>,
}

const SPACE_ELEMENTS: [&str; 6] = [
    "DefaultAbsolutePantTiltPositionSpace",
    "DefaultAbsoluteZoomPositionSpace",
    "DefaultRelativePanTiltTranslationSpace",
    "DefaultRelativeZoomTranslationSpace",
    "DefaultContinuousPanTiltVelocitySpace",
    "DefaultContinuousZoomVelocitySpace",
];

/// A metadata configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MetadataConfig {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
}

fn token(node: &Node) -> String {
    node.attr_any("token").unwrap_or_default().to_string()
}

fn name(node: &Node) -> String {
    node.kid_text("Name").unwrap_or_default().to_string()
}

fn signed(node: &Node, local: &str) -> i32 {
    node.attr_any(local)
        .or_else(|| node.kid_text(local))
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map_or(0, |v| v as i32)
}

/// Reads a video source configuration from `node` (any root name).
pub fn parse_video_source(node: &Node) -> VideoSourceConfig {
    let bounds = node.kid("Bounds").map(|b| Bounds {
        x: signed(b, "x"),
        y: signed(b, "y"),
        width: attr_or_kid_u32(b, "width").unwrap_or(0),
        height: attr_or_kid_u32(b, "height").unwrap_or(0),
    });
    VideoSourceConfig {
        token: token(node),
        name: name(node),
        source_token: node.kid_text("SourceToken").unwrap_or_default().to_string(),
        bounds,
    }
}

/// Reads an audio source configuration from `node`.
pub fn parse_audio_source(node: &Node) -> AudioSourceConfig {
    AudioSourceConfig {
        token: token(node),
        name: name(node),
        source_token: node.kid_text("SourceToken").unwrap_or_default().to_string(),
    }
}

/// Reads a PTZ configuration from `node`.
pub fn parse_ptz(node: &Node) -> PtzConfig {
    PtzConfig {
        token: token(node),
        name: name(node),
        node_token: node.kid_text("NodeToken").unwrap_or_default().to_string(),
        spaces: {
            let [a, b, c, d, e, f] = SPACE_ELEMENTS.map(|n| node.kid_text(n).map(str::to_string));
            PtzDefaultSpaces {
                absolute_pan_tilt: a,
                absolute_zoom: b,
                relative_pan_tilt: c,
                relative_zoom: d,
                continuous_pan_tilt: e,
                continuous_zoom: f,
            }
        },
        timeout: node.kid_text("DefaultPTZTimeout").and_then(duration::parse),
    }
}

/// Reads a metadata configuration from `node`.
pub fn parse_metadata(node: &Node) -> MetadataConfig {
    MetadataConfig { token: token(node), name: name(node) }
}

/// `<tt:Multicast>` with the unset address every unicast-only device writes.
pub fn write_multicast(w: &mut Writer) {
    w.open("tt", "Multicast", &[]);
    w.open("tt", "Address", &[]);
    w.element("tt", "Type", &[], "IPv4");
    w.element("tt", "IPv4Address", &[], "0.0.0.0");
    w.close("tt", "Address");
    w.element("tt", "Port", &[], "0");
    w.element("tt", "TTL", &[], "0");
    w.element("tt", "AutoStart", &[], "false");
    w.close("tt", "Multicast");
}

/// Writes `cfg` as `<root_prefix:root_local token="...">`.
pub fn write_video_source(w: &mut Writer, root_prefix: &str, root_local: &str, cfg: &VideoSourceConfig) {
    w.open(root_prefix, root_local, &[("token", &cfg.token)]);
    w.element("tt", "Name", &[], &cfg.name);
    w.element("tt", "UseCount", &[], "1");
    w.element("tt", "SourceToken", &[], &cfg.source_token);
    let b = cfg.bounds.unwrap_or_default();
    w.element(
        "tt",
        "Bounds",
        &[
            ("x", &b.x.to_string()),
            ("y", &b.y.to_string()),
            ("width", &b.width.to_string()),
            ("height", &b.height.to_string()),
        ],
        "",
    );
    w.close(root_prefix, root_local);
}

/// Writes `cfg` as `<root_prefix:root_local token="...">`.
pub fn write_audio_source(w: &mut Writer, root_prefix: &str, root_local: &str, cfg: &AudioSourceConfig) {
    w.open(root_prefix, root_local, &[("token", &cfg.token)]);
    w.element("tt", "Name", &[], &cfg.name);
    w.element("tt", "UseCount", &[], "1");
    w.element("tt", "SourceToken", &[], &cfg.source_token);
    w.close(root_prefix, root_local);
}

/// Writes `cfg` as `<root_prefix:root_local token="...">`.
pub fn write_ptz(w: &mut Writer, root_prefix: &str, root_local: &str, cfg: &PtzConfig) {
    write_ptz_with(w, root_prefix, root_local, cfg, |_| {}, |_| {});
}

/// [`write_ptz`] with what the PTZ service adds, in the schema's order:
/// `speed` writes `DefaultPTZSpeed` and `limits` the pan, tilt and zoom limits.
pub(crate) fn write_ptz_with(
    w: &mut Writer,
    root_prefix: &str,
    root_local: &str,
    cfg: &PtzConfig,
    speed: impl FnOnce(&mut Writer),
    limits: impl FnOnce(&mut Writer),
) {
    w.open(root_prefix, root_local, &[("token", &cfg.token)]);
    w.element("tt", "Name", &[], &cfg.name);
    w.element("tt", "UseCount", &[], "1");
    w.element("tt", "NodeToken", &[], &cfg.node_token);
    let s = &cfg.spaces;
    let values = [
        &s.absolute_pan_tilt,
        &s.absolute_zoom,
        &s.relative_pan_tilt,
        &s.relative_zoom,
        &s.continuous_pan_tilt,
        &s.continuous_zoom,
    ];
    for (name, value) in SPACE_ELEMENTS.iter().zip(values) {
        if let Some(uri) = value {
            w.element("tt", name, &[], uri);
        }
    }
    speed(w);
    if let Some(t) = cfg.timeout {
        w.element("tt", "DefaultPTZTimeout", &[], &duration::format(t));
    }
    limits(w);
    w.close(root_prefix, root_local);
}

/// Writes `cfg` as `<root_prefix:root_local token="...">`.
pub fn write_metadata(w: &mut Writer, root_prefix: &str, root_local: &str, cfg: &MetadataConfig) {
    w.open(root_prefix, root_local, &[("token", &cfg.token)]);
    w.element("tt", "Name", &[], &cfg.name);
    w.element("tt", "UseCount", &[], "1");
    write_multicast(w);
    w.element("tt", "SessionTimeout", &[], "PT60S");
    w.close(root_prefix, root_local);
}
