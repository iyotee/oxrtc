//! Every Imaging, PTZ and Events message (F18 OVA5), through a whole SOAP
//! envelope in both versions: what a builder writes, the parser of the other
//! side reads back unchanged.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::control::*;
use common::{body_of, request_back, response_back};
use oxrtc_onvif::events::{self, PullAnswer, PullPointRequest, PullRequest, Subscription, Termination, TopicFilter};
use oxrtc_onvif::imaging::{self, FocusRequest, FocusStatus, SetSettingsRequest};
use oxrtc_onvif::imaging_settings::FocusMove;
use oxrtc_onvif::notification::MAX_MESSAGES;
use oxrtc_onvif::op::{Operation, response_envelope};
use oxrtc_onvif::ptz::{self, AuxiliaryRequest, ContinuousMoveRequest, MoveRequest, MoveState, StopRequest};
use oxrtc_onvif::ptz_nodes;
use oxrtc_onvif::ptz_presets::{self, MAX_PRESETS, Preset, PresetList, PresetRequest, SetPresetRequest};
use oxrtc_onvif::ptz_types::PtzVector;
use oxrtc_onvif::soap::Version;
use oxrtc_onvif::topic_set::MAX_TOPICS;
use oxrtc_onvif::wsn::{self, PushRequest, Renewed};

fn s(v: &str) -> String {
    v.to_string()
}

#[test]
fn the_moves_round_trip() {
    let cont = ContinuousMoveRequest {
        profile_token: s("p"),
        velocity: PtzVector::new(-0.5, 0.25, 0.0),
        timeout: Some(Duration::from_secs(5)),
    };
    assert_eq!(request_back::<ptz::ContinuousMove>(&cont), cont);
    let mv = MoveRequest { profile_token: s("p"), target: vector(1.0, -1.0, 0.5), speed: Some(vector(0.5, 0.5, 1.0)) };
    assert_eq!(request_back::<ptz::RelativeMove>(&mv), mv);
    assert_eq!(request_back::<ptz::AbsoluteMove>(&mv), mv);
    let pan_only = MoveRequest { target: PtzVector { zoom: None, ..vector(0.5, 0.0, 0.0) }, speed: None, ..mv };
    assert_eq!(request_back::<ptz::RelativeMove>(&pan_only), pan_only);
    let stop = StopRequest { profile_token: s("p"), pan_tilt: Some(true), zoom: Some(false) };
    assert_eq!(request_back::<ptz::Stop>(&stop), stop);
    let aux = AuxiliaryRequest { profile_token: s("p"), data: s("tt:Wiper|On") };
    assert_eq!(request_back::<ptz::SendAuxiliaryCommand>(&aux), aux);
    assert_eq!(response_back::<ptz::SendAuxiliaryCommand>(&s("done")), "done");
    response_back::<ptz::ContinuousMove>(&());
    response_back::<ptz::Stop>(&());
}

#[test]
fn status_presets_and_home_round_trip() {
    assert_eq!(request_back::<ptz::GetStatus>(&s("p")), "p");
    assert_eq!(response_back::<ptz::GetStatus>(&status()), status());
    let unknown = ptz::PtzStatus { pan_tilt: Some(MoveState::Unknown), ..Default::default() };
    assert_eq!(response_back::<ptz::GetStatus>(&unknown), unknown);
    assert_eq!(response_back::<ptz_presets::GetPresets>(&presets()), presets());
    let set = SetPresetRequest { profile_token: s("p"), name: Some(s("gate")), preset_token: Some(s("3")) };
    assert_eq!(request_back::<ptz_presets::SetPreset>(&set), set);
    assert_eq!(response_back::<ptz_presets::SetPreset>(&s("3")), "3");
    let goto = PresetRequest { profile_token: s("p"), preset_token: s("3"), speed: Some(vector(1.0, 1.0, 1.0)) };
    assert_eq!(request_back::<ptz_presets::GotoPreset>(&goto), goto);
    assert_eq!(request_back::<ptz_presets::RemovePreset>(&goto).speed, None);
    let home = (s("p"), Some(PtzVector::new(0.5, 0.5, 0.5)));
    assert_eq!(request_back::<ptz_presets::GotoHomePosition>(&home), home);
    assert_eq!(request_back::<ptz_presets::SetHomePosition>(&s("p")), "p");
}

#[test]
fn nodes_and_configurations_round_trip_with_every_space_and_limit() {
    assert_eq!(response_back::<ptz_nodes::GetNodes>(&vec![node()]), vec![node()]);
    assert_eq!(request_back::<ptz_nodes::GetNode>(&s("node")), "node");
    assert_eq!(response_back::<ptz_nodes::GetNode>(&node()), node());
    let configs = vec![configuration()];
    assert_eq!(response_back::<ptz_nodes::GetConfigurations>(&configs), configs);
    assert_eq!(request_back::<ptz_nodes::GetCompatibleConfigurations>(&s("p")), "p");
    assert_eq!(response_back::<ptz_nodes::GetCompatibleConfigurations>(&configs), configs);
    assert_eq!(request_back::<ptz_nodes::GetConfiguration>(&s("ptz")), "ptz");
    assert_eq!(response_back::<ptz_nodes::GetConfiguration>(&configuration()), configuration());
}

#[test]
fn imaging_round_trips() {
    let token = s("vs");
    assert_eq!(request_back::<imaging::GetImagingSettings>(&token), token);
    assert_eq!(response_back::<imaging::GetImagingSettings>(&settings()), settings());
    let set = SetSettingsRequest { video_source_token: s("vs"), settings: settings(), force_persistence: Some(true) };
    assert_eq!(request_back::<imaging::SetImagingSettings>(&set), set);
    assert_eq!(response_back::<imaging::GetOptions>(&options()), options());
    assert_eq!(response_back::<imaging::GetMoveOptions>(&move_options()), move_options());
    let focus = Some(FocusStatus { position: 0.5, state: MoveState::Idle, error: None });
    assert_eq!(response_back::<imaging::GetStatus>(&focus), focus);
    assert_eq!(response_back::<imaging::GetStatus>(&None), None);
    for mv in [
        FocusMove::Absolute { position: 0.5, speed: Some(1.0) },
        FocusMove::Relative { distance: -0.25, speed: None },
        FocusMove::Continuous { speed: -1.0 },
    ] {
        let req = FocusRequest { video_source_token: s("vs"), focus: mv };
        assert_eq!(request_back::<imaging::Move>(&req), req);
    }
    assert_eq!(request_back::<imaging::Stop>(&token), token);
}

#[test]
fn the_pull_point_round_trips() {
    let filter = TopicFilter {
        expression: s("tns1:RuleEngine//.|tns1:Device/Trigger/DigitalInput"),
        dialect: Some(s("http://www.onvif.org/ver10/tev/topicExpression/ConcreteSet")),
    };
    for end in [Termination::After(Duration::from_secs(600)), Termination::At(1_800_000_600)] {
        let req = PullPointRequest { filter: Some(filter.clone()), initial_termination: Some(end) };
        assert_eq!(request_back::<events::CreatePullPointSubscription>(&req), req);
    }
    let sub = Subscription {
        address: s("http://10.0.0.7/onvif/subscription/abc"),
        current_time: Some(1_800_000_000),
        termination_time: Some(1_800_000_600),
    };
    assert_eq!(response_back::<events::CreatePullPointSubscription>(&sub), sub);
    let pull = PullRequest { timeout: Duration::from_secs(60), message_limit: 100 };
    assert_eq!(request_back::<events::PullMessages>(&pull), pull);
    let answer = PullAnswer {
        current_time: Some(1_800_000_000),
        termination_time: Some(1_800_000_600),
        messages: vec![motion(), input()],
        truncated: false,
    };
    assert_eq!(response_back::<events::PullMessages>(&answer), answer);
    request_back::<events::SetSynchronizationPoint>(&());
    assert_eq!(response_back::<events::GetEventProperties>(&properties()), properties());
}

#[test]
fn renew_unsubscribe_and_the_push_form_round_trip() {
    let end = Termination::After(Duration::from_secs(60));
    assert_eq!(request_back::<wsn::Renew>(&end), end);
    let renewed = Renewed { current_time: Some(1_800_000_000), termination_time: Some(1_800_000_060) };
    assert_eq!(response_back::<wsn::Renew>(&renewed), renewed);
    request_back::<wsn::Unsubscribe>(&());
    response_back::<wsn::Unsubscribe>(&());
    let push =
        PushRequest { consumer: s("http://10.0.0.2:8123/api/webhook/x"), filter: None, initial_termination: Some(end) };
    assert_eq!(request_back::<wsn::Subscribe>(&push), push);
    let notify = vec![motion(), input()];
    assert_eq!(request_back::<wsn::Notify>(&notify), notify);
}

#[test]
fn the_lists_are_bounded_and_say_so() {
    let many = PresetList {
        presets: (0..MAX_PRESETS + 5).map(|i| Preset { token: i.to_string(), ..Preset::default() }).collect(),
        truncated: false,
    };
    let back = read::<ptz_presets::GetPresets>(&many);
    assert_eq!((back.presets.len(), back.truncated), (MAX_PRESETS, true));
    let answer = PullAnswer { messages: vec![motion(); MAX_MESSAGES + 3], ..PullAnswer::default() };
    let back = read::<events::PullMessages>(&answer);
    assert_eq!((back.messages.len(), back.truncated), (MAX_MESSAGES, true));
    let mut props = properties();
    let one = props.topics[0].clone();
    props.topics = (0..MAX_TOPICS + 9)
        .map(|i| oxrtc_onvif::events::Topic { path: vec![s("A"), format!("T{i}")], ..one.clone() })
        .collect();
    assert_eq!(read::<events::GetEventProperties>(&props).topics.len(), MAX_TOPICS);
}

fn read<O: Operation>(resp: &O::Response) -> O::Response {
    let text = response_envelope::<O>(Version::V12, resp);
    O::parse_response(&body_of(&text)).unwrap()
}
