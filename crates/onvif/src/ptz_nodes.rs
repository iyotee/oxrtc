//! PTZ nodes and configurations (F18 OVA5): what a camera's mechanics can do
//! and in which ranges, which is what a caller clamps its moves to.

use crate::config::{PtzConfig, parse_ptz, write_ptz_with};
use crate::op::{Operation, body, expect_response, text_request};
use crate::ptz_types::{PtzVector, SpaceRange, parse_space, vector_kid, write_space, write_vector};
use crate::tree::Node;
use crate::value::{Error, MAX_CONFIGS, MAX_ENTRIES, NodeExt, bool_text, limited};
use crate::writer::{Writer, ns};

/// The kind of a coordinate space, which is its element's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    /// `AbsolutePanTiltPositionSpace`.
    AbsolutePanTilt,
    /// `AbsoluteZoomPositionSpace`.
    AbsoluteZoom,
    /// `RelativePanTiltTranslationSpace`.
    RelativePanTilt,
    /// `RelativeZoomTranslationSpace`.
    RelativeZoom,
    /// `ContinuousPanTiltVelocitySpace`.
    ContinuousPanTilt,
    /// `ContinuousZoomVelocitySpace`.
    ContinuousZoom,
    /// `PanTiltSpeedSpace`.
    PanTiltSpeed,
    /// `ZoomSpeedSpace`.
    ZoomSpeed,
}

impl SpaceKind {
    /// Every kind, in the order the schema writes them.
    pub const ALL: [SpaceKind; 8] = [
        SpaceKind::AbsolutePanTilt,
        SpaceKind::AbsoluteZoom,
        SpaceKind::RelativePanTilt,
        SpaceKind::RelativeZoom,
        SpaceKind::ContinuousPanTilt,
        SpaceKind::ContinuousZoom,
        SpaceKind::PanTiltSpeed,
        SpaceKind::ZoomSpeed,
    ];

    /// The element's name.
    pub fn element(self) -> &'static str {
        match self {
            SpaceKind::AbsolutePanTilt => "AbsolutePanTiltPositionSpace",
            SpaceKind::AbsoluteZoom => "AbsoluteZoomPositionSpace",
            SpaceKind::RelativePanTilt => "RelativePanTiltTranslationSpace",
            SpaceKind::RelativeZoom => "RelativeZoomTranslationSpace",
            SpaceKind::ContinuousPanTilt => "ContinuousPanTiltVelocitySpace",
            SpaceKind::ContinuousZoom => "ContinuousZoomVelocitySpace",
            SpaceKind::PanTiltSpeed => "PanTiltSpeedSpace",
            SpaceKind::ZoomSpeed => "ZoomSpeedSpace",
        }
    }
}

/// A `tt:PTZNode`: one pan, tilt and zoom mechanism.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtzNode {
    /// Its token.
    pub token: String,
    /// Its name.
    pub name: String,
    /// The spaces it moves in, each with its range.
    pub spaces: Vec<(SpaceKind, SpaceRange)>,
    /// How many presets it keeps.
    pub max_presets: u32,
    /// Whether it has a home position.
    pub home_supported: bool,
    /// The auxiliary commands it takes.
    pub aux_commands: Vec<String>,
}

impl PtzNode {
    /// The first space of `kind`.
    pub fn space(&self, kind: SpaceKind) -> Option<&SpaceRange> {
        self.spaces.iter().find(|(k, _)| *k == kind).map(|(_, s)| s)
    }
}

/// Reads a node from `node`; spaces of one kind past 16 are left out.
pub fn parse_node(node: &Node) -> PtzNode {
    let spaces = node.kid("SupportedPTZSpaces").map_or_else(Vec::new, |list| {
        SpaceKind::ALL
            .into_iter()
            .flat_map(|k| list.kids(k.element()).take(16).map(move |n| (k, parse_space(n))))
            .collect()
    });
    PtzNode {
        token: node.attr_any("token").unwrap_or_default().to_string(),
        name: node.kid_text("Name").unwrap_or_default().to_string(),
        spaces,
        max_presets: node.kid_u32("MaximumNumberOfPresets").unwrap_or(0),
        home_supported: node.kid_bool("HomeSupported").unwrap_or(false),
        aux_commands: limited(node.kids("AuxiliaryCommands").map(|n| n.text_of().to_string()), MAX_ENTRIES).0,
    }
}

fn write_node(w: &mut Writer, prefix: &str, n: &PtzNode) {
    w.open(prefix, "PTZNode", &[("token", &n.token)]);
    w.element("tt", "Name", &[], &n.name);
    w.open("tt", "SupportedPTZSpaces", &[]);
    for kind in SpaceKind::ALL {
        for (_, s) in n.spaces.iter().filter(|(k, _)| *k == kind).take(16) {
            write_space(w, kind.element(), s);
        }
    }
    w.close("tt", "SupportedPTZSpaces");
    w.element("tt", "MaximumNumberOfPresets", &[], &n.max_presets.to_string());
    w.element("tt", "HomeSupported", &[], bool_text(n.home_supported));
    for aux in &n.aux_commands {
        w.element("tt", "AuxiliaryCommands", &[], aux);
    }
    w.close(prefix, "PTZNode");
}

/// A `tt:PTZConfiguration` as the PTZ service gives it: the part a profile
/// carries and the defaults and limits.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtzConfiguration {
    /// Token, name, node, default spaces and timeout.
    pub config: PtzConfig,
    /// The speed a move takes when it names none.
    pub default_speed: Option<PtzVector>,
    /// The pan and tilt range the configuration allows.
    pub pan_tilt_limits: Option<SpaceRange>,
    /// The zoom range the configuration allows.
    pub zoom_limits: Option<SpaceRange>,
}

/// Reads a configuration from `node`.
pub fn parse_configuration(node: &Node) -> PtzConfiguration {
    let limits = |name| node.path(&[name, "Range"]).map(parse_space);
    PtzConfiguration {
        config: parse_ptz(node),
        default_speed: vector_kid(node, "DefaultPTZSpeed"),
        pan_tilt_limits: limits("PanTiltLimits"),
        zoom_limits: limits("ZoomLimits"),
    }
}

fn write_configuration(w: &mut Writer, prefix: &str, c: &PtzConfiguration) {
    write_ptz_with(
        w,
        prefix,
        "PTZConfiguration",
        &c.config,
        |w| {
            if let Some(s) = &c.default_speed {
                write_vector(w, "tt", "DefaultPTZSpeed", s);
            }
        },
        |w| {
            for (name, limit) in [("PanTiltLimits", &c.pan_tilt_limits), ("ZoomLimits", &c.zoom_limits)] {
                if let Some(range) = limit {
                    w.open("tt", name, &[]);
                    write_space(w, "Range", range);
                    w.close("tt", name);
                }
            }
        },
    );
}

macro_rules! list_op {
    ($(#[$doc:meta])* $name:ident, $request:ty, $item:ty, $element:literal, $read:ident, $write:ident, { $($req:tt)* }) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TPTZ;
            const NAME: &'static str = stringify!($name);
            type Request = $request;
            type Response = Vec<$item>;
            $($req)*

            fn build_response(r: &Vec<$item>) -> String {
                body(ns::TPTZ, &format!("{}Response", Self::NAME), |w, p| {
                    r.iter().for_each(|item| $write(w, p, item));
                })
            }

            fn parse_response(b: &Node) -> Result<Vec<$item>, Error> {
                expect_response::<Self>(b)?;
                Ok(limited(b.kids($element).map($read), MAX_CONFIGS).0)
            }
        }
    };
}

macro_rules! one_op {
    ($(#[$doc:meta])* $name:ident, $item:ty, $element:literal, $read:ident, $write:ident, $token:literal) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TPTZ;
            const NAME: &'static str = stringify!($name);
            type Request = String;
            type Response = $item;
            text_request!($token);

            fn build_response(r: &$item) -> String {
                body(ns::TPTZ, &format!("{}Response", Self::NAME), |w, p| $write(w, p, r))
            }

            fn parse_response(b: &Node) -> Result<$item, Error> {
                expect_response::<Self>(b)?;
                b.kid($element).map($read).ok_or(Error::Missing($element))
            }
        }
    };
}

list_op!(
    /// PTZ `GetNodes`.
    GetNodes, (), PtzNode, "PTZNode", parse_node, write_node,
    { crate::op::unit_request!(); }
);
list_op!(
    /// PTZ `GetConfigurations`.
    GetConfigurations, (), PtzConfiguration, "PTZConfiguration", parse_configuration, write_configuration,
    { crate::op::unit_request!(); }
);
list_op!(
    /// PTZ `GetCompatibleConfigurations`: the request is a profile token.
    GetCompatibleConfigurations, String, PtzConfiguration, "PTZConfiguration", parse_configuration,
    write_configuration,
    { text_request!("ProfileToken"); }
);
one_op!(
    /// PTZ `GetNode`.
    GetNode,
    PtzNode,
    "PTZNode",
    parse_node,
    write_node,
    "NodeToken"
);
one_op!(
    /// PTZ `GetConfiguration`.
    GetConfiguration,
    PtzConfiguration,
    "PTZConfiguration",
    parse_configuration,
    write_configuration,
    "PTZConfigurationToken"
);
