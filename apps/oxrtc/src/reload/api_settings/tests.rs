use std::sync::Arc;

use oxrtc_api::config::keys::{self, Reload};
use oxrtc_api::config::{Config, parse};
use oxrtc_api::{ApiState, Auth};
use oxrtc_core::{Drivers, Hub, Limits};

use super::*;

fn config(yaml: &str) -> Arc<Config> {
    Arc::new(parse(yaml).expect("the test's yaml is valid").0)
}

fn running(yaml: &str) -> (ApiState, ApiSettingsComponent, Arc<Config>) {
    let started = config(yaml);
    let hub = Hub::new(Drivers::default(), Limits::default());
    let settings = Settings::from_config(&started.api).expect("a credential");
    let api = ApiState::new(hub, "test", Auth::from_config(&started.api).expect("a credential"));
    let handle = api.settings_handle();
    handle.apply(settings);
    (api, ApiSettingsComponent::new(handle), started)
}

fn apply(component: &ApiSettingsComponent, old: &Arc<Config>, new: &Arc<Config>) -> Result<(), String> {
    let change = Change { keys: vec!["api.token".into()], old: old.clone(), new: new.clone() };
    let done = component.prepare(&change)?.commit();
    assert!(done.refused.is_empty() && done.baseline.is_none());
    Ok(())
}

#[test]
fn the_credential_the_permissions_and_the_rest_reach_the_running_api() {
    let (api, component, started) = running("api:\n  token: one\n");
    let now = component.handle.current();
    assert!(!now.is_unauthenticated());
    let moved = config(
        "api:\n  token: two\n  allow_stream_changes: true\n  web_ui: false\n  origin: ['http://nvr.lan:8123']\n  \
         reported_version: oxrtc\n",
    );
    apply(&component, &started, &moved).expect("applied");
    let handle = api.settings_handle();
    assert_eq!(*handle.current(), Settings::from_config(&moved.api).unwrap());
    assert_ne!(*handle.current(), *now, "the candidate moved the settings");
}

#[test]
fn a_candidate_with_no_credential_is_a_failed_prepare_and_the_old_settings_stay() {
    let (_api, component, started) = running("api:\n  token: one\n");
    let before = component.handle.current();
    let mut open = Config::default();
    open.api.token = None;
    let error = apply(&component, &started, &Arc::new(open)).unwrap_err();
    assert!(!error.is_empty());
    assert!(!error.contains("one"), "a credential is never in a refusal: {error}");
    assert_eq!(component.handle.current(), before);
    let half = config("api:\n  token: one\n  username: u\n");
    assert!(apply(&component, &started, &half).is_err(), "a user name without its password");
}

#[test]
fn an_explicitly_open_api_is_accepted_and_a_removed_key_returns_to_its_default() {
    let (_api, component, started) = running("api:\n  token: one\n  allow_config_write: true\n");
    let open = config("api:\n  allow_unauthenticated: true\n");
    apply(&component, &started, &open).expect("opt-in is a credential decision of the file");
    assert!(component.handle.current().is_unauthenticated());
    let back = config("api:\n  token: one\n");
    apply(&component, &open, &back).expect("applied");
    assert!(!component.handle.current().is_unauthenticated());
}

#[test]
fn the_same_candidate_twice_is_harmless() {
    let (_api, component, started) = running("api:\n  token: one\n");
    apply(&component, &started, &started).expect("once");
    apply(&component, &started, &started).expect("twice");
}

#[test]
fn the_claimed_keys_are_the_rows_the_registry_says_are_live() {
    let component = ApiSettingsComponent::new(
        ApiState::new(Hub::new(Drivers::default(), Limits::default()), "t", Auth::Unauthenticated).settings_handle(),
    );
    let claimed: std::collections::BTreeSet<&str> = component.prefixes().iter().copied().collect();
    assert_eq!(claimed.len(), component.prefixes().len(), "a key claimed twice");
    for path in &claimed {
        let key = keys::find(path).unwrap_or_else(|| panic!("{path} is not a row of the registry"));
        assert_eq!(key.reload, Reload::Live, "{path} is applied by this component and says it needs a restart");
    }
    // Rows another component applies are not this one's to claim, and the
    // rows of the `api:` section that are not live are not claimed here.
    for key in keys::all().filter(|k| k.reload == Reload::Live && k.path.starts_with("api.")) {
        assert!(claimed.contains(key.path), "{} is live but no component claims it", key.path);
    }
    for permission in oxrtc_api::config::PERMISSION_KEYS {
        assert!(claimed.contains(format!("api.{permission}").as_str()), "api.{permission}");
    }
}

#[test]
fn every_claimed_key_is_read_by_the_parser() {
    let yaml = "api:\n  token: t\n  username: u\n  password: p\n  allow_unauthenticated: false\n  local_auth: true\n  \
                allow_stream_changes: true\n  allow_config_read: true\n  allow_config_write: true\n  \
                allow_restart: true\n  allow_exit: true\n  allow_reload: true\n  allow_kick: true\n  \
                allow_hooks_test: true\n  origin: '*'\n  frame_ancestors: ['https://a.example']\n  \
                reported_version: oxrtc\n  web_ui: false\n";
    let (parsed, warnings) = parse(yaml).expect("the parser reads every claimed key");
    assert!(warnings.is_empty(), "{warnings:?}");
    let settings = Settings::from_config(&parsed.api).expect("settings");
    assert!(!settings.is_unauthenticated());
}

const GET_INFO: &str = r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/></s:Body></s:Envelope>"#;

/// The status the ONVIF device answers a `GetDeviceInformation` with, `Basic` as given.
fn onvif_status(device: &crate::onvif_device::Device, basic: &str) -> u16 {
    use oxrtc_api::{OnvifContext, OnvifDevice, OnvifRequest};
    let headers = vec![
        ("Content-Type".to_owned(), "application/soap+xml".to_owned()),
        ("Authorization".to_owned(), format!("Basic {basic}")),
    ];
    device
        .handle(OnvifRequest {
            method: "POST".into(),
            target: "/onvif/device_service".into(),
            prefix: String::new(),
            headers,
            body: GET_INFO.as_bytes().to_vec().into(),
            context: OnvifContext { peer: Some("192.168.1.9:5000".parse().unwrap()), local: None, secure: false },
        })
        .status
}

#[test]
fn the_onvif_device_that_falls_back_to_the_apis_pair_follows_a_rotated_password() {
    use base64::Engine;
    let started = config("api:\n  username: api\n  password: first\n");
    let auth = Auth::from_config(&started.api).unwrap();
    let device = crate::onvif_device::build(&started, &auth, None).unwrap().expect("served");
    let (_api, component, _) = running("api:\n  username: api\n  password: first\n");
    let component = component.with_onvif(Some(crate::onvif_device::Guard::new(device.clone(), &started)));
    let basic = |password: &str| base64::engine::general_purpose::STANDARD.encode(format!("api:{password}"));
    assert_eq!(onvif_status(&device, &basic("first")), 200);
    let rotated = config("api:\n  username: api\n  password: second\n");
    apply(&component, &started, &rotated).expect("applied");
    assert_eq!(onvif_status(&device, &basic("first")), 401, "the replaced password no longer opens /onvif/");
    assert_eq!(onvif_status(&device, &basic("second")), 200);
    // A file with no Basic pair would leave the device open behind a token: refused, and it keeps the pair it has.
    let token_only = config("api:\n  token: t\n");
    let error = apply(&component, &rotated, &token_only).unwrap_err();
    assert!(error.contains("onvif.username"), "{error}");
    assert_eq!(onvif_status(&device, &basic("second")), 200);
}

#[test]
fn an_onvif_device_with_a_pair_of_its_own_ignores_the_apis() {
    use base64::Engine;
    let yaml = "api:\n  username: api\n  password: first\nonvif:\n  username: cam\n  password: camw\n";
    let started = config(yaml);
    let device =
        crate::onvif_device::build(&started, &Auth::from_config(&started.api).unwrap(), None).unwrap().expect("served");
    let (_api, component, _) = running(yaml);
    let component = component.with_onvif(Some(crate::onvif_device::Guard::new(device.clone(), &started)));
    let moved = config("api:\n  username: api\n  password: second\nonvif:\n  username: cam\n  password: camw\n");
    apply(&component, &started, &moved).expect("applied");
    let cam = base64::engine::general_purpose::STANDARD.encode("cam:camw");
    assert_eq!(onvif_status(&device, &cam), 200, "its own pair stands");
}
