//! PTZ presets and the home position (F18 OVA5).

use crate::op::{Operation, body, expect_request, expect_response, required_text, text_request, unit_response};
use crate::ptz::profile_body;
use crate::ptz_types::{PtzVector, vector_kid, write_vector};
use crate::tree::Node;
use crate::value::{Error, NodeExt, limited};
use crate::writer::ns;

/// Presets read from one `GetPresets` answer.
pub const MAX_PRESETS: usize = 256;

/// A `tt:PTZPreset`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Preset {
    /// Its token.
    pub token: String,
    /// Its name, when the camera gives one.
    pub name: Option<String>,
    /// Where it points, when the camera says.
    pub position: Option<PtzVector>,
}

/// The answer of `GetPresets`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PresetList {
    /// The presets.
    pub presets: Vec<Preset>,
    /// Whether the camera had more than [`MAX_PRESETS`].
    pub truncated: bool,
}

/// The request of `SetPreset`: with no token a preset is made, with one it is
/// written over.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetPresetRequest {
    /// The profile whose position is saved.
    pub profile_token: String,
    /// The name to give it.
    pub name: Option<String>,
    /// The preset to write over.
    pub preset_token: Option<String>,
}

/// The request of `GotoPreset`, `RemovePreset` (no speed) and
/// `GotoHomePosition` (no preset).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PresetRequest {
    /// The profile whose PTZ moves.
    pub profile_token: String,
    /// The preset.
    pub preset_token: String,
    /// How fast; the configuration's default when absent.
    pub speed: Option<PtzVector>,
}

/// PTZ `GetPresets`.
pub struct GetPresets;

impl Operation for GetPresets {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "GetPresets";
    type Request = String;
    type Response = PresetList;
    text_request!("ProfileToken");

    fn build_response(r: &PresetList) -> String {
        body(ns::TPTZ, "GetPresetsResponse", |w, p| {
            for preset in &r.presets {
                w.open(p, "Preset", &[("token", &preset.token)]);
                if let Some(n) = &preset.name {
                    w.element("tt", "Name", &[], n);
                }
                if let Some(v) = &preset.position {
                    write_vector(w, "tt", "PTZPosition", v);
                }
                w.close(p, "Preset");
            }
        })
    }

    fn parse_response(b: &Node) -> Result<PresetList, Error> {
        expect_response::<Self>(b)?;
        let (presets, truncated) = limited(
            b.kids("Preset").map(|n| Preset {
                token: n.attr_any("token").unwrap_or_default().to_string(),
                name: n.kid_text("Name").map(str::to_string),
                position: vector_kid(n, "PTZPosition"),
            }),
            MAX_PRESETS,
        );
        Ok(PresetList { presets, truncated })
    }
}

/// PTZ `SetPreset`; the answer is the preset's token.
pub struct SetPreset;

impl Operation for SetPreset {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "SetPreset";
    type Request = SetPresetRequest;
    type Response = String;

    fn build_request(req: &SetPresetRequest) -> String {
        profile_body(Self::NAME, &req.profile_token, |w, p| {
            if let Some(n) = &req.name {
                w.element(p, "PresetName", &[], n);
            }
            if let Some(t) = &req.preset_token {
                w.element(p, "PresetToken", &[], t);
            }
        })
    }

    fn parse_request(b: &Node) -> Result<SetPresetRequest, Error> {
        expect_request::<Self>(b)?;
        Ok(SetPresetRequest {
            profile_token: required_text(b, "ProfileToken")?,
            name: b.kid_text("PresetName").map(str::to_string),
            preset_token: b.kid_text("PresetToken").map(str::to_string),
        })
    }

    fn build_response(r: &String) -> String {
        body(ns::TPTZ, "SetPresetResponse", |w, p| {
            w.element(p, "PresetToken", &[], r.trim());
        })
    }

    fn parse_response(b: &Node) -> Result<String, Error> {
        expect_response::<Self>(b)?;
        required_text(b, "PresetToken")
    }
}

macro_rules! preset_op {
    ($(#[$doc:meta])* $name:ident, $speed:expr) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TPTZ;
            const NAME: &'static str = stringify!($name);
            type Request = PresetRequest;
            type Response = ();
            unit_response!();

            fn build_request(req: &PresetRequest) -> String {
                profile_body(Self::NAME, &req.profile_token, |w, p| {
                    w.element(p, "PresetToken", &[], &req.preset_token);
                    if let Some(s) = req.speed.as_ref().filter(|_| $speed) {
                        write_vector(w, p, "Speed", s);
                    }
                })
            }

            fn parse_request(b: &Node) -> Result<PresetRequest, Error> {
                expect_request::<Self>(b)?;
                Ok(PresetRequest {
                    profile_token: required_text(b, "ProfileToken")?,
                    preset_token: required_text(b, "PresetToken")?,
                    speed: vector_kid(b, "Speed").filter(|_| $speed),
                })
            }
        }
    };
}

preset_op!(
    /// PTZ `GotoPreset`.
    GotoPreset,
    true
);
preset_op!(
    /// PTZ `RemovePreset`; it takes no speed.
    RemovePreset,
    false
);

/// PTZ `GotoHomePosition`.
pub struct GotoHomePosition;

impl Operation for GotoHomePosition {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "GotoHomePosition";
    type Request = (String, Option<PtzVector>);
    type Response = ();
    unit_response!();

    fn build_request(req: &(String, Option<PtzVector>)) -> String {
        profile_body(Self::NAME, &req.0, |w, p| {
            if let Some(s) = &req.1 {
                write_vector(w, p, "Speed", s);
            }
        })
    }

    fn parse_request(b: &Node) -> Result<(String, Option<PtzVector>), Error> {
        expect_request::<Self>(b)?;
        Ok((required_text(b, "ProfileToken")?, vector_kid(b, "Speed")))
    }
}

/// PTZ `SetHomePosition`: the request is the profile's token.
pub struct SetHomePosition;

impl Operation for SetHomePosition {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "SetHomePosition";
    type Request = String;
    type Response = ();
    text_request!("ProfileToken");
    unit_response!();
}
