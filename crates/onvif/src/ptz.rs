//! The PTZ service's moves, status and auxiliary commands (F18 OVA5). Presets
//! are in [`crate::ptz_presets`], nodes and configurations in
//! [`crate::ptz_nodes`], the coordinates in [`crate::ptz_types`].

use std::time::Duration;

use crate::clock::{format_utc, parse_xs_datetime};
use crate::duration;
use crate::op::{Operation, body, expect_request, expect_response, open_root, required_text, unit_response};
use crate::ptz_types::{PtzVector, vector_kid, write_vector};
use crate::svc_caps::service_capabilities_op;
use crate::tree::Node;
use crate::value::{Error, NodeExt, bool_text};
use crate::writer::{Writer, ns};

service_capabilities_op!(
    /// PTZ `GetServiceCapabilities`.
    GetServiceCapabilities,
    ns::TPTZ
);

/// The request of `ContinuousMove`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContinuousMoveRequest {
    /// The profile whose PTZ moves.
    pub profile_token: String,
    /// The velocity.
    pub velocity: PtzVector,
    /// When the move stops by itself.
    pub timeout: Option<Duration>,
}

/// The request of `RelativeMove` (a translation) and of `AbsoluteMove` (a
/// position).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoveRequest {
    /// The profile whose PTZ moves.
    pub profile_token: String,
    /// Where to: a translation or a position.
    pub target: PtzVector,
    /// How fast; the configuration's default when absent.
    pub speed: Option<PtzVector>,
}

/// The request of `Stop`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StopRequest {
    /// The profile whose PTZ stops.
    pub profile_token: String,
    /// Stop pan and tilt; the schema's default is yes.
    pub pan_tilt: Option<bool>,
    /// Stop zoom; the schema's default is yes.
    pub zoom: Option<bool>,
}

/// The request of `SendAuxiliaryCommand`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuxiliaryRequest {
    /// The profile the command goes to.
    pub profile_token: String,
    /// The command, such as `tt:Wiper|On`.
    pub data: String,
}

/// Opens a PTZ request and writes its `ProfileToken`, which every one of them
/// starts with.
pub(crate) fn profile_body(name: &str, token: &str, f: impl FnOnce(&mut Writer, &'static str)) -> String {
    body(ns::TPTZ, name, |w, p| {
        w.element(p, "ProfileToken", &[], token);
        f(w, p);
    })
}

/// PTZ `ContinuousMove`.
pub struct ContinuousMove;

impl Operation for ContinuousMove {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "ContinuousMove";
    type Request = ContinuousMoveRequest;
    type Response = ();
    unit_response!();

    fn build_request(req: &ContinuousMoveRequest) -> String {
        profile_body(Self::NAME, &req.profile_token, |w, p| {
            write_vector(w, p, "Velocity", &req.velocity);
            if let Some(t) = req.timeout {
                w.element(p, "Timeout", &[], &duration::format(t));
            }
        })
    }

    fn parse_request(b: &Node) -> Result<ContinuousMoveRequest, Error> {
        expect_request::<Self>(b)?;
        let timeout = match b.kid_text("Timeout") {
            None => None,
            Some(t) => Some(duration::parse(t).ok_or_else(|| Error::invalid("Timeout", t))?),
        };
        Ok(ContinuousMoveRequest {
            profile_token: required_text(b, "ProfileToken")?,
            velocity: vector_kid(b, "Velocity").ok_or(Error::Missing("Velocity"))?,
            timeout,
        })
    }
}

macro_rules! move_op {
    ($(#[$doc:meta])* $name:ident, $element:literal) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TPTZ;
            const NAME: &'static str = stringify!($name);
            type Request = MoveRequest;
            type Response = ();
            unit_response!();

            fn build_request(req: &MoveRequest) -> String {
                profile_body(Self::NAME, &req.profile_token, |w, p| {
                    write_vector(w, p, $element, &req.target);
                    if let Some(s) = &req.speed {
                        write_vector(w, p, "Speed", s);
                    }
                })
            }

            fn parse_request(b: &Node) -> Result<MoveRequest, Error> {
                expect_request::<Self>(b)?;
                Ok(MoveRequest {
                    profile_token: required_text(b, "ProfileToken")?,
                    target: vector_kid(b, $element).ok_or(Error::Missing($element))?,
                    speed: vector_kid(b, "Speed"),
                })
            }
        }
    };
}

move_op!(
    /// PTZ `RelativeMove`.
    RelativeMove,
    "Translation"
);
move_op!(
    /// PTZ `AbsoluteMove`.
    AbsoluteMove,
    "Position"
);

/// PTZ `Stop`.
pub struct Stop;

impl Operation for Stop {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "Stop";
    type Request = StopRequest;
    type Response = ();
    unit_response!();

    fn build_request(req: &StopRequest) -> String {
        profile_body(Self::NAME, &req.profile_token, |w, p| {
            for (name, flag) in [("PanTilt", req.pan_tilt), ("Zoom", req.zoom)] {
                if let Some(v) = flag {
                    w.element(p, name, &[], bool_text(v));
                }
            }
        })
    }

    fn parse_request(b: &Node) -> Result<StopRequest, Error> {
        expect_request::<Self>(b)?;
        Ok(StopRequest {
            profile_token: required_text(b, "ProfileToken")?,
            pan_tilt: b.kid_bool("PanTilt"),
            zoom: b.kid_bool("Zoom"),
        })
    }
}

/// `tt:MoveStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveState {
    /// `IDLE`.
    Idle,
    /// `MOVING`.
    Moving,
    /// `UNKNOWN`, or any word that is neither.
    Unknown,
}

impl MoveState {
    /// The wire name.
    pub fn as_str(&self) -> &'static str {
        match self {
            MoveState::Idle => "IDLE",
            MoveState::Moving => "MOVING",
            MoveState::Unknown => "UNKNOWN",
        }
    }

    /// Reads a state, in any case.
    pub fn parse(text: &str) -> MoveState {
        [MoveState::Idle, MoveState::Moving]
            .into_iter()
            .find(|s| s.as_str().eq_ignore_ascii_case(text.trim()))
            .unwrap_or(MoveState::Unknown)
    }
}

/// `tt:PTZStatus`, the answer of `GetStatus`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PtzStatus {
    /// Where the camera points, when it says.
    pub position: Option<PtzVector>,
    /// Whether pan and tilt move.
    pub pan_tilt: Option<MoveState>,
    /// Whether the zoom moves.
    pub zoom: Option<MoveState>,
    /// The camera's error text.
    pub error: Option<String>,
    /// When it was read, in Unix seconds.
    pub utc: Option<i64>,
}

/// PTZ `GetStatus`.
pub struct GetStatus;

impl Operation for GetStatus {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "GetStatus";
    type Request = String;
    type Response = PtzStatus;
    crate::op::text_request!("ProfileToken");

    fn build_response(r: &PtzStatus) -> String {
        body(ns::TPTZ, "GetStatusResponse", |w, p| {
            w.open(p, "PTZStatus", &[]);
            if let Some(v) = &r.position {
                write_vector(w, "tt", "Position", v);
            }
            if r.pan_tilt.is_some() || r.zoom.is_some() {
                w.open("tt", "MoveStatus", &[]);
                for (name, state) in [("PanTilt", &r.pan_tilt), ("Zoom", &r.zoom)] {
                    if let Some(s) = state {
                        w.element("tt", name, &[], s.as_str());
                    }
                }
                w.close("tt", "MoveStatus");
            }
            if let Some(e) = &r.error {
                w.element("tt", "Error", &[], e);
            }
            if let Some(t) = r.utc {
                w.element("tt", "UtcTime", &[], &format_utc(t));
            }
            w.close(p, "PTZStatus");
        })
    }

    fn parse_response(b: &Node) -> Result<PtzStatus, Error> {
        expect_response::<Self>(b)?;
        let s = b.kid("PTZStatus").ok_or(Error::Missing("PTZStatus"))?;
        let moving = |name| s.path(&["MoveStatus", name]).map(|n| MoveState::parse(n.text_of()));
        Ok(PtzStatus {
            position: vector_kid(s, "Position"),
            pan_tilt: moving("PanTilt"),
            zoom: moving("Zoom"),
            error: s.kid_text("Error").map(str::to_string),
            utc: s.kid_text("UtcTime").and_then(parse_xs_datetime),
        })
    }
}

/// PTZ `SendAuxiliaryCommand`; the answer is the camera's
/// `AuxiliaryResponse`.
pub struct SendAuxiliaryCommand;

impl Operation for SendAuxiliaryCommand {
    const NS: &'static str = ns::TPTZ;
    const NAME: &'static str = "SendAuxiliaryCommand";
    type Request = AuxiliaryRequest;
    type Response = String;

    fn build_request(req: &AuxiliaryRequest) -> String {
        profile_body(Self::NAME, &req.profile_token, |w, p| {
            w.element(p, "AuxiliaryData", &[], &req.data);
        })
    }

    fn parse_request(b: &Node) -> Result<AuxiliaryRequest, Error> {
        expect_request::<Self>(b)?;
        Ok(AuxiliaryRequest {
            profile_token: required_text(b, "ProfileToken")?,
            data: required_text(b, "AuxiliaryData")?,
        })
    }

    fn build_response(r: &String) -> String {
        let mut w = Writer::new();
        let p = open_root(&mut w, ns::TPTZ, "SendAuxiliaryCommandResponse");
        w.element(p, "AuxiliaryResponse", &[], r.trim());
        w.close(p, "SendAuxiliaryCommandResponse");
        w.finish()
    }

    fn parse_response(b: &Node) -> Result<String, Error> {
        expect_response::<Self>(b)?;
        Ok(b.kid_text("AuxiliaryResponse").unwrap_or_default().to_string())
    }
}
