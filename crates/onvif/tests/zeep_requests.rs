//! The requests Home Assistant's ONVIF integration makes, as onvif-zeep-async
//! 4.3.0 serializes them (`tests/zeep/make_ha_requests.py`), read by this
//! crate's parsers: what oxrtc as a device will receive (F18 OVA5).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::body_of;
use oxrtc_onvif::events::{self, PullRequest, Termination};
use oxrtc_onvif::imaging;
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::ptz::{self, StopRequest};
use oxrtc_onvif::ptz_presets;
use oxrtc_onvif::ptz_types::PtzVector;
use oxrtc_onvif::wsn;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/zeep_onvif_zeep_async_4.3.0/requests");

fn request<O: Operation>(file: &str) -> O::Request {
    let path = format!("{DIR}/{file}.xml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    O::parse_request(&body_of(&text)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn pair() -> PtzVector {
    PtzVector::new(0.5, -0.5, 0.25)
}

#[test]
fn the_ptz_calls_are_read_as_made() {
    let cont = request::<ptz::ContinuousMove>("ptz__ContinuousMove");
    assert_eq!((cont.profile_token.as_str(), &cont.velocity, cont.timeout), ("p1", &pair(), None));
    let stop = request::<ptz::Stop>("ptz__Stop");
    assert_eq!(stop, StopRequest { profile_token: "p1".into(), pan_tilt: Some(true), zoom: Some(false) });
    let speed = PtzVector::new(0.5, 0.5, 0.5);
    for mv in [request::<ptz::RelativeMove>("ptz__RelativeMove"), request::<ptz::AbsoluteMove>("ptz__AbsoluteMove")] {
        assert_eq!((&mv.target, &mv.speed), (&pair(), &Some(speed.clone())));
    }
    let goto = request::<ptz_presets::GotoPreset>("ptz__GotoPreset");
    assert_eq!((goto.preset_token.as_str(), goto.speed), ("2", Some(speed)));
    assert_eq!(request::<ptz_presets::GetPresets>("ptz__GetPresets"), "p1");
    assert_eq!(request::<ptz::SendAuxiliaryCommand>("ptz__SendAuxiliaryCommand").data, "tt:Wiper|On");
}

#[test]
fn the_imaging_settings_are_read_as_made() {
    let set = request::<imaging::SetImagingSettings>("imaging__SetImagingSettings");
    assert_eq!((set.video_source_token.as_str(), set.force_persistence), ("v1", None));
    assert_eq!(set.settings.ir_cut_filter.as_deref(), Some("ON"));
    assert!(set.settings.levels.is_empty() && set.settings.focus.is_none());
    let set = request::<imaging::SetImagingSettings>("imaging__SetImagingSettings_levels");
    assert_eq!((set.settings.level("Brightness"), set.force_persistence), (Some(55.0), Some(true)));
    assert_eq!(set.settings.focus.unwrap().mode, "AUTO");
}

#[test]
fn the_pull_point_calls_are_read_as_made() {
    let create = request::<events::CreatePullPointSubscription>("events__CreatePullPointSubscription");
    assert_eq!(create.initial_termination, Some(Termination::After(Duration::from_secs(600))));
    assert_eq!(create.filter, None);
    let pull = request::<events::PullMessages>("pullpoint__PullMessages");
    assert_eq!(pull, PullRequest { timeout: Duration::from_secs(60), message_limit: 100 });
    request::<events::SetSynchronizationPoint>("pullpoint__SetSynchronizationPoint");
    assert_eq!(request::<wsn::Renew>("subscription__Renew"), Termination::After(Duration::from_secs(600)));
    request::<wsn::Unsubscribe>("subscription__Unsubscribe");
}
