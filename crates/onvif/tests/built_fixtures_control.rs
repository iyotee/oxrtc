//! The kept Imaging, PTZ and Events messages (F18 OVA5), the same way as
//! `built_fixtures`: what onvif-zeep-async 4.3.0's WSDL-driven deserializer
//! reads (`tests/zeep/check_with_zeep.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::case;
use common::control::*;
use oxrtc_onvif::events::{self, PullAnswer, PullPointRequest, PullRequest, Subscription, Termination, TopicFilter};
use oxrtc_onvif::imaging::{self, FocusRequest, FocusStatus, SetSettingsRequest};
use oxrtc_onvif::imaging_settings::FocusMove;
use oxrtc_onvif::ptz::{self, AuxiliaryRequest, ContinuousMoveRequest, MoveRequest, MoveState, StopRequest};
use oxrtc_onvif::ptz_nodes;
use oxrtc_onvif::ptz_presets::{self, PresetRequest, SetPresetRequest};
use oxrtc_onvif::svc_caps::ServiceCaps;
use oxrtc_onvif::wsn::{self, PushRequest, Renewed};

fn s(v: &str) -> String {
    v.to_string()
}

fn caps(flags: &[(&str, &str)]) -> ServiceCaps {
    ServiceCaps { attrs: flags.iter().map(|(k, v)| (s(k), s(v))).collect(), groups: vec![] }
}

#[test]
fn ptz_messages_are_the_kept_files() {
    let p = || s("profile");
    case::<ptz::GetServiceCapabilities>("ptz", &(), &caps(&[("EFlip", "false"), ("MoveStatus", "true")]));
    let cont = ContinuousMoveRequest {
        profile_token: p(),
        velocity: vector(0.5, -0.5, 0.0),
        timeout: Some(Duration::from_secs(5)),
    };
    case::<ptz::ContinuousMove>("ptz", &cont, &());
    let mv = MoveRequest { profile_token: p(), target: vector(0.1, 0.2, 0.3), speed: Some(vector(1.0, 1.0, 1.0)) };
    case::<ptz::RelativeMove>("ptz", &mv, &());
    case::<ptz::AbsoluteMove>("ptz", &mv, &());
    let stop = StopRequest { profile_token: p(), pan_tilt: Some(true), zoom: Some(true) };
    case::<ptz::Stop>("ptz", &stop, &());
    case::<ptz::GetStatus>("ptz", &p(), &status());
    let aux = AuxiliaryRequest { profile_token: p(), data: s("tt:Wiper|On") };
    case::<ptz::SendAuxiliaryCommand>("ptz", &aux, &s("tt:Wiper|On"));
    case::<ptz_presets::GetPresets>("ptz", &p(), &presets());
    let set = SetPresetRequest { profile_token: p(), name: Some(s("Door")), preset_token: None };
    case::<ptz_presets::SetPreset>("ptz", &set, &s("1"));
    let goto = PresetRequest { profile_token: p(), preset_token: s("1"), speed: None };
    case::<ptz_presets::GotoPreset>("ptz", &goto, &());
    case::<ptz_presets::RemovePreset>("ptz", &goto, &());
    case::<ptz_presets::GotoHomePosition>("ptz", &(p(), None), &());
    case::<ptz_presets::SetHomePosition>("ptz", &p(), &());
    case::<ptz_nodes::GetNodes>("ptz", &(), &vec![node()]);
    case::<ptz_nodes::GetNode>("ptz", &s("node"), &node());
    case::<ptz_nodes::GetConfigurations>("ptz", &(), &vec![configuration()]);
    case::<ptz_nodes::GetConfiguration>("ptz", &s("ptz"), &configuration());
    case::<ptz_nodes::GetCompatibleConfigurations>("ptz", &p(), &vec![configuration()]);
}

#[test]
fn imaging_messages_are_the_kept_files() {
    let v = || s("source");
    case::<imaging::GetServiceCapabilities>("imaging", &(), &caps(&[("ImageStabilization", "false")]));
    case::<imaging::GetImagingSettings>("imaging", &v(), &settings());
    let set = SetSettingsRequest { video_source_token: v(), settings: settings(), force_persistence: Some(true) };
    case::<imaging::SetImagingSettings>("imaging", &set, &());
    case::<imaging::GetOptions>("imaging", &v(), &options());
    let focus = Some(FocusStatus { position: 0.5, state: MoveState::Idle, error: None });
    case::<imaging::GetStatus>("imaging", &v(), &focus);
    let mv = FocusRequest { video_source_token: v(), focus: FocusMove::Continuous { speed: 0.5 } };
    case::<imaging::Move>("imaging", &mv, &());
    case::<imaging::Stop>("imaging", &v(), &());
    case::<imaging::GetMoveOptions>("imaging", &v(), &move_options());
}

#[test]
fn events_messages_are_the_kept_files() {
    case::<events::GetServiceCapabilities>("events", &(), &caps(&[("WSPullPointSupport", "true")]));
    case::<events::GetEventProperties>("events", &(), &properties());
    let end = Termination::After(Duration::from_secs(600));
    let filter = TopicFilter { expression: s("tns1:RuleEngine//."), dialect: None };
    let req = PullPointRequest { filter: Some(filter), initial_termination: Some(end) };
    let sub = Subscription {
        address: s("http://192.0.2.7/onvif/subscription/1"),
        current_time: Some(1_800_000_000),
        termination_time: Some(1_800_000_600),
    };
    case::<events::CreatePullPointSubscription>("events", &req, &sub);
    let pull = PullRequest { timeout: Duration::from_secs(60), message_limit: 100 };
    let answer = PullAnswer {
        current_time: Some(1_800_000_000),
        termination_time: Some(1_800_000_600),
        messages: vec![motion(), input()],
        truncated: false,
    };
    case::<events::PullMessages>("pullpoint", &pull, &answer);
    case::<events::SetSynchronizationPoint>("pullpoint", &(), &());
    let renewed = Renewed { current_time: Some(1_800_000_000), termination_time: Some(1_800_000_600) };
    case::<wsn::Renew>("subscription", &end, &renewed);
    case::<wsn::Unsubscribe>("subscription", &(), &());
    let push = PushRequest { consumer: s("http://192.0.2.8/notify"), filter: None, initial_termination: Some(end) };
    case::<wsn::Subscribe>("producer", &push, &sub);
    case::<wsn::Notify>("consumer", &vec![motion()], &());
}
