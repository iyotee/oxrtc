//! The coordinates of a PTZ (F18 OVA5): `tt:PTZVector` (used for a position, a
//! translation, a velocity and a speed), the coordinate spaces of the ONVIF
//! PTZ specification and their ranges.

use crate::media_opt::{Range, range_kid, write_range};
use crate::tree::Node;
use crate::value::{NodeExt, f64_text, parse_f64};
use crate::writer::Writer;

/// The generic spaces every ONVIF PTZ offers (PTZ specification, "coordinate
/// spaces").
pub mod spaces {
    /// Absolute pan and tilt, -1 to 1.
    pub const PAN_TILT_POSITION: &str = "http://www.onvif.org/ver10/tptz/PanTiltSpaces/PositionGenericSpace";
    /// Relative pan and tilt, -1 to 1.
    pub const PAN_TILT_TRANSLATION: &str = "http://www.onvif.org/ver10/tptz/PanTiltSpaces/TranslationGenericSpace";
    /// Pan and tilt velocity, -1 to 1.
    pub const PAN_TILT_VELOCITY: &str = "http://www.onvif.org/ver10/tptz/PanTiltSpaces/VelocityGenericSpace";
    /// Pan and tilt speed, 0 to 1.
    pub const PAN_TILT_SPEED: &str = "http://www.onvif.org/ver10/tptz/PanTiltSpaces/GenericSpeedSpace";
    /// Absolute zoom, 0 to 1.
    pub const ZOOM_POSITION: &str = "http://www.onvif.org/ver10/tptz/ZoomSpaces/PositionGenericSpace";
    /// Relative zoom, -1 to 1.
    pub const ZOOM_TRANSLATION: &str = "http://www.onvif.org/ver10/tptz/ZoomSpaces/TranslationGenericSpace";
    /// Zoom velocity, -1 to 1.
    pub const ZOOM_VELOCITY: &str = "http://www.onvif.org/ver10/tptz/ZoomSpaces/VelocityGenericSpace";
    /// Zoom speed, 0 to 1.
    pub const ZOOM_SPEED: &str = "http://www.onvif.org/ver10/tptz/ZoomSpaces/ZoomGenericSpeedSpace";
}

/// A `tt:Vector2D`: pan and tilt.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vector2 {
    /// Pan.
    pub x: f64,
    /// Tilt.
    pub y: f64,
    /// The coordinate space; the configuration's default when absent.
    pub space: Option<String>,
}

/// A `tt:Vector1D`: zoom.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vector1 {
    /// Zoom.
    pub x: f64,
    /// The coordinate space; the configuration's default when absent.
    pub space: Option<String>,
}

/// A `tt:PTZVector` (or `tt:PTZSpeed`): either half may be left out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtzVector {
    /// Pan and tilt.
    pub pan_tilt: Option<Vector2>,
    /// Zoom.
    pub zoom: Option<Vector1>,
}

impl PtzVector {
    /// A vector in the spaces the configuration defaults to.
    pub fn new(pan: f64, tilt: f64, zoom: f64) -> PtzVector {
        PtzVector {
            pan_tilt: Some(Vector2 { x: pan, y: tilt, space: None }),
            zoom: Some(Vector1 { x: zoom, space: None }),
        }
    }
}

fn number(node: &Node, name: &str) -> Option<f64> {
    node.attr_any(name).and_then(parse_f64)
}

fn space(node: &Node) -> Option<String> {
    node.attr_any("space").filter(|s| !s.is_empty()).map(str::to_string)
}

/// Reads the vector held by `node`; a half whose numbers do not read is left out.
pub fn parse_vector(node: &Node) -> PtzVector {
    PtzVector {
        pan_tilt: node
            .kid("PanTilt")
            .and_then(|n| Some(Vector2 { x: number(n, "x")?, y: number(n, "y")?, space: space(n) })),
        zoom: node.kid("Zoom").and_then(|n| Some(Vector1 { x: number(n, "x")?, space: space(n) })),
    }
}

/// The vector held by the child `local` of `node`.
pub fn vector_kid(node: &Node, local: &str) -> Option<PtzVector> {
    node.kid(local).map(parse_vector)
}

/// Writes `v` as `<prefix:local><tt:PanTilt x y/><tt:Zoom x/></prefix:local>`.
pub fn write_vector(w: &mut Writer, prefix: &str, local: &str, v: &PtzVector) {
    w.open(prefix, local, &[]);
    if let Some(p) = &v.pan_tilt {
        let (x, y) = (f64_text(p.x), f64_text(p.y));
        let mut attrs = vec![("x", x.as_str()), ("y", y.as_str())];
        if let Some(s) = &p.space {
            attrs.push(("space", s));
        }
        w.element("tt", "PanTilt", &attrs, "");
    }
    if let Some(z) = &v.zoom {
        let x = f64_text(z.x);
        let mut attrs = vec![("x", x.as_str())];
        if let Some(s) = &z.space {
            attrs.push(("space", s));
        }
        w.element("tt", "Zoom", &attrs, "");
    }
    w.close(prefix, local);
}

/// A space and the range of its coordinates (`tt:Space1DDescription` and, with
/// `y`, `tt:Space2DDescription`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpaceRange {
    /// The space's URI.
    pub uri: String,
    /// The first coordinate's range.
    pub x: Range,
    /// The second coordinate's range, for pan and tilt.
    pub y: Option<Range>,
}

/// Reads a space description from `node`.
pub fn parse_space(node: &Node) -> SpaceRange {
    SpaceRange {
        uri: node.kid_text("URI").unwrap_or_default().to_string(),
        x: range_kid(node, "XRange").unwrap_or_default(),
        y: range_kid(node, "YRange"),
    }
}

/// Writes a space description as `<tt:local>`.
pub fn write_space(w: &mut Writer, local: &str, s: &SpaceRange) {
    w.open("tt", local, &[]);
    w.element("tt", "URI", &[], &s.uri);
    write_range(w, "XRange", &s.x);
    if let Some(y) = &s.y {
        write_range(w, "YRange", y);
    }
    w.close("tt", local);
}
