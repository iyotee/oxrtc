use std::time::Duration;

use super::*;
use crate::settings::{Instance, Settings};

fn factory(url: &str) -> HassFactory {
    let settings = Settings {
        instance: Some(Instance { url: url.to_owned(), token: Secret::new("t0k3n") }),
        ..Settings::default()
    };
    HassFactory::new(Pool::new(settings))
}

fn plan(factory: &HassFactory, raw: &str) -> Result<Plan, SpecError> {
    factory.plan(&SourceSpec::parse(raw).unwrap())
}

#[test]
fn a_name_goes_to_the_configured_instance_with_its_token() {
    let f = factory("https://ha.example:8123/");
    let p = plan(&f, "hass:camera.porch").unwrap();
    assert_eq!(p.ws_url, "wss://ha.example:8123/api/websocket");
    assert_eq!(p.token.expose(), "t0k3n");
    assert!(p.verify);
    assert!(!plan(&f, "hass:camera.porch#insecure").unwrap().verify);
}

#[test]
fn the_remote_spelling_uses_its_own_token_and_never_the_stored_one() {
    let f = factory("http://ha.example:8123");
    let p = plan(&f, "hass://other.example:8123?entity_id=camera.p&token=mine").unwrap();
    assert_eq!(p.ws_url, "ws://other.example:8123/api/websocket");
    assert_eq!(p.token.expose(), "mine");
    // No token in the spec: the configured one is NOT lent to another host.
    let e = plan(&f, "hass://other.example:8123?entity_id=camera.p").err().unwrap().to_string();
    assert!(e.contains("token"), "{e}");
    assert!(!e.contains("t0k3n"));
    assert!(plan(&f, "hass://ha.example:8123?entity_id=camera.p#tls").is_err());
}

#[test]
fn a_spec_that_cannot_work_is_refused_without_io() {
    let none = HassFactory::new(Pool::new(Settings::default()));
    let e = plan(&none, "hass:camera.porch").err().unwrap().to_string();
    assert!(e.contains("hass.url"), "{e}");
    let e = plan(&factory("http://ha"), "hass://supervisor?entity_id=camera.p").err().unwrap().to_string();
    assert!(e.contains("not served yet"), "{e}");
    assert!(plan(&factory("ftp://ha"), "hass:camera.p").is_err());
    assert_eq!(none.schemes(), ["hass"]);
}

#[test]
fn the_per_source_timeout_is_the_stall_timeout() {
    let f = factory("http://ha:8123");
    let driver = HassDriver { plan: plan(&f, "hass:camera.p#timeout=20").unwrap(), pool: f.pool.clone() };
    assert_eq!(driver.stall_timeout(), Some(Duration::from_secs(20)));
}
