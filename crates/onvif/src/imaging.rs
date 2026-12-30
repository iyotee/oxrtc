//! The Imaging service (F18 OVA5): the settings of a video source, their
//! ranges, and focus. The data model is in [`crate::imaging_settings`]. Every
//! request names the video source (`VideoSourceConfiguration/SourceToken`),
//! not a profile.

use crate::imaging_settings::{
    FocusMove, ImagingOptions, ImagingSettings, MoveOptions, parse_focus_move, parse_move_options, parse_options,
    parse_settings, write_focus_move, write_move_options, write_options, write_settings,
};
use crate::op::{Operation, body, expect_request, expect_response, required_text, text_request, unit_response};
use crate::ptz::MoveState;
use crate::svc_caps::service_capabilities_op;
use crate::tree::Node;
use crate::value::{Error, NodeExt, bool_text, f64_text};
use crate::writer::{Writer, ns};

service_capabilities_op!(
    /// Imaging `GetServiceCapabilities`.
    GetServiceCapabilities,
    ns::TIMG
);

fn source_body(name: &str, token: &str, f: impl FnOnce(&mut Writer, &'static str)) -> String {
    body(ns::TIMG, name, |w, p| {
        w.element(p, "VideoSourceToken", &[], token);
        f(w, p);
    })
}

macro_rules! source_op {
    ($(#[$doc:meta])* $name:ident, $response:ty, $element:literal, $read:ident, $write:ident) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TIMG;
            const NAME: &'static str = stringify!($name);
            type Request = String;
            type Response = $response;
            text_request!("VideoSourceToken");

            fn build_response(r: &$response) -> String {
                body(ns::TIMG, &format!("{}Response", Self::NAME), |w, p| $write(w, p, $element, r))
            }

            fn parse_response(b: &Node) -> Result<$response, Error> {
                expect_response::<Self>(b)?;
                b.kid($element).map($read).ok_or(Error::Missing($element))
            }
        }
    };
}

source_op!(
    /// Imaging `GetImagingSettings`.
    GetImagingSettings,
    ImagingSettings,
    "ImagingSettings",
    parse_settings,
    write_settings
);
source_op!(
    /// Imaging `GetOptions`.
    GetOptions,
    ImagingOptions,
    "ImagingOptions",
    parse_options,
    write_options
);
source_op!(
    /// Imaging `GetMoveOptions`.
    GetMoveOptions,
    MoveOptions,
    "MoveOptions",
    parse_move_options,
    write_move_options
);

/// The request of `SetImagingSettings`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetSettingsRequest {
    /// The video source.
    pub video_source_token: String,
    /// What changes.
    pub settings: ImagingSettings,
    /// Whether the change survives a restart of the camera.
    pub force_persistence: Option<bool>,
}

/// Imaging `SetImagingSettings`.
pub struct SetImagingSettings;

impl Operation for SetImagingSettings {
    const NS: &'static str = ns::TIMG;
    const NAME: &'static str = "SetImagingSettings";
    type Request = SetSettingsRequest;
    type Response = ();
    unit_response!();

    fn build_request(req: &SetSettingsRequest) -> String {
        source_body(Self::NAME, &req.video_source_token, |w, p| {
            write_settings(w, p, "ImagingSettings", &req.settings);
            if let Some(v) = req.force_persistence {
                w.element(p, "ForcePersistence", &[], bool_text(v));
            }
        })
    }

    fn parse_request(b: &Node) -> Result<SetSettingsRequest, Error> {
        expect_request::<Self>(b)?;
        Ok(SetSettingsRequest {
            video_source_token: required_text(b, "VideoSourceToken")?,
            settings: b.kid("ImagingSettings").map(parse_settings).ok_or(Error::Missing("ImagingSettings"))?,
            force_persistence: b.kid_bool("ForcePersistence"),
        })
    }
}

/// `tt:FocusStatus20`, the answer of `GetStatus`.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusStatus {
    /// The focus position.
    pub position: f64,
    /// Whether it moves.
    pub state: MoveState,
    /// The camera's error text.
    pub error: Option<String>,
}

/// Imaging `GetStatus`; `None` for a source with no focus motor.
pub struct GetStatus;

impl Operation for GetStatus {
    const NS: &'static str = ns::TIMG;
    const NAME: &'static str = "GetStatus";
    type Request = String;
    type Response = Option<FocusStatus>;
    text_request!("VideoSourceToken");

    fn build_response(r: &Option<FocusStatus>) -> String {
        body(ns::TIMG, "GetStatusResponse", |w, p| {
            w.open(p, "Status", &[]);
            if let Some(f) = r {
                w.open("tt", "FocusStatus20", &[]);
                w.element("tt", "Position", &[], &f64_text(f.position));
                w.element("tt", "MoveStatus", &[], f.state.as_str());
                if let Some(e) = &f.error {
                    w.element("tt", "Error", &[], e);
                }
                w.close("tt", "FocusStatus20");
            }
            w.close(p, "Status");
        })
    }

    fn parse_response(b: &Node) -> Result<Option<FocusStatus>, Error> {
        expect_response::<Self>(b)?;
        let status = b.kid("Status").ok_or(Error::Missing("Status"))?;
        Ok(status.kid("FocusStatus20").and_then(|f| {
            Some(FocusStatus {
                position: f.kid_f64("Position")?,
                state: MoveState::parse(f.kid_text("MoveStatus").unwrap_or_default()),
                error: f.kid_text("Error").map(str::to_string),
            })
        }))
    }
}

/// The request of `Move`.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusRequest {
    /// The video source.
    pub video_source_token: String,
    /// The move.
    pub focus: FocusMove,
}

/// Imaging `Move` (focus).
pub struct Move;

impl Operation for Move {
    const NS: &'static str = ns::TIMG;
    const NAME: &'static str = "Move";
    type Request = FocusRequest;
    type Response = ();
    unit_response!();

    fn build_request(req: &FocusRequest) -> String {
        source_body(Self::NAME, &req.video_source_token, |w, p| write_focus_move(w, p, "Focus", &req.focus))
    }

    fn parse_request(b: &Node) -> Result<FocusRequest, Error> {
        expect_request::<Self>(b)?;
        Ok(FocusRequest {
            video_source_token: required_text(b, "VideoSourceToken")?,
            focus: b.kid("Focus").and_then(parse_focus_move).ok_or(Error::Missing("Focus"))?,
        })
    }
}

/// Imaging `Stop` (focus): the request is the video source.
pub struct Stop;

impl Operation for Stop {
    const NS: &'static str = ns::TIMG;
    const NAME: &'static str = "Stop";
    type Request = String;
    type Response = ();
    text_request!("VideoSourceToken");
    unit_response!();
}
