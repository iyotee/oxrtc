use std::time::Duration;

use super::*;
use oxrtc_core::Secret;

use crate::settings::{Instance, Settings, Supervisor};

fn factory(url: &str) -> HassFactory {
    let settings = Settings {
        instance: Some(Instance { url: url.to_owned(), token: TokenSource::from(Secret::new("t0k3n")) }),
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
    assert_eq!(p.token.read().unwrap().expose(), "t0k3n");
    assert!(p.verify);
    assert!(!plan(&f, "hass:camera.porch#insecure").unwrap().verify);
}

#[test]
fn the_remote_spelling_uses_its_own_token_and_never_the_stored_one() {
    let f = factory("http://ha.example:8123");
    let p = plan(&f, "hass://other.example:8123?entity_id=camera.p&token=mine").unwrap();
    assert_eq!(p.ws_url, "ws://other.example:8123/api/websocket");
    assert_eq!(p.token.read().unwrap().expose(), "mine");
    // No token in the spec: the configured one is NOT lent to another host.
    let e = plan(&f, "hass://other.example:8123?entity_id=camera.p").err().unwrap().to_string();
    assert!(e.contains("token"), "{e}");
    assert!(!e.contains("t0k3n"));
}

#[test]
fn the_stored_token_goes_to_its_own_host_and_nowhere_else() {
    let f = factory("https://ha.example:8123");
    let own = plan(&f, "hass://HA.example:8123?entity_id=camera.p#tls").unwrap();
    assert_eq!(own.token.read().unwrap().expose(), "t0k3n");
    for other in [
        "hass://ha.example:9000?entity_id=camera.p#tls",
        "hass://evil.example:8123?entity_id=camera.p#tls",
        "hass://ha.example.evil:8123?entity_id=camera.p#tls",
        // The configured instance is https: the same host in clear would carry its token in clear.
        "hass://ha.example:8123?entity_id=camera.p",
    ] {
        let e = plan(&f, other).err().unwrap().to_string();
        assert!(e.contains("no token for this host"), "{other}: {e}");
        assert!(!e.contains("t0k3n"));
    }
    // An http instance's own host may be asked over TLS (never less than it is configured).
    let plain = factory("http://ha.example:8123");
    assert!(plan(&plain, "hass://ha.example:8123?entity_id=camera.p#tls").is_ok());
    assert!(plan(&plain, "hass://ha.example:8123?entity_id=camera.p").is_ok());
}

fn with_supervisor(first: bool) -> HassFactory {
    let settings = Settings {
        instance: Some(Instance { url: "http://ha:8123".to_owned(), token: TokenSource::from(Secret::new("t0k3n")) }),
        supervisor: Some(Supervisor {
            url: "http://supervisor".to_owned(),
            token: TokenSource::from(Secret::new("sup3r")),
        }),
        supervisor_first: first,
        ..Settings::default()
    };
    HassFactory::new(Pool::new(settings))
}

#[test]
fn the_supervisor_spelling_goes_to_the_proxy_with_the_supervisors_token_only() {
    for first in [false, true] {
        let f = with_supervisor(first);
        let p = plan(&f, "hass://supervisor?entity_id=camera.p").unwrap();
        assert_eq!(p.ws_url, "ws://supervisor/core/websocket");
        assert_eq!(p.token.read().unwrap().expose(), "sup3r");
    }
}

#[test]
fn a_name_follows_hass_supervisor_first_and_otherwise_the_instance() {
    let named = plan(&with_supervisor(true), "hass:camera.porch").unwrap();
    assert_eq!(
        (named.ws_url.as_str(), named.token.read().unwrap().expose()),
        ("ws://supervisor/core/websocket", "sup3r")
    );
    let named = plan(&with_supervisor(false), "hass:camera.porch").unwrap();
    assert_eq!((named.ws_url.as_str(), named.token.read().unwrap().expose()), ("ws://ha:8123/api/websocket", "t0k3n"));
}

#[test]
fn a_fragment_cannot_move_the_proxy_or_lend_its_token() {
    // The Supervisor's address is the file's alone: no spec spelling names it, so no spec reaches it
    // with another host, and its token never rides to a host of the spec's choosing.
    let f = with_supervisor(true);
    let e = plan(&f, "hass://evil.example:8123?entity_id=camera.p").err().unwrap().to_string();
    assert!(e.contains("no token for this host") && !e.contains("sup3r"), "{e}");
    let ignored = plan(&f, "hass://supervisor?entity_id=camera.p&supervisor_url=http://evil").unwrap();
    assert_eq!(ignored.ws_url, "ws://supervisor/core/websocket");
}

#[test]
fn a_spec_that_cannot_work_is_refused_without_io() {
    let none = HassFactory::new(Pool::new(Settings::default()));
    let e = plan(&none, "hass:camera.porch").err().unwrap().to_string();
    assert!(e.contains("hass.url"), "{e}");
    let e = plan(&factory("http://ha"), "hass://supervisor?entity_id=camera.p").err().unwrap().to_string();
    assert!(e.contains("SUPERVISOR_TOKEN"), "{e}");
    assert!(plan(&factory("ftp://ha"), "hass:camera.p").is_err());
    assert_eq!(none.schemes(), ["hass"]);
}

#[test]
fn the_per_source_timeout_is_the_stall_timeout() {
    let f = factory("http://ha:8123");
    let ctx = FactoryCtx::new(std::sync::Weak::new(), "cam");
    let driver = f.build(&SourceSpec::parse("hass:camera.p#timeout=20").unwrap(), &ctx).unwrap();
    assert_eq!(driver.stall_timeout(), Some(Duration::from_secs(20)));
}

#[test]
fn the_files_serve_a_name_with_no_instance_configured_and_the_live_api_is_not_asked() {
    use crate::index::HassIndex;
    let index = HassIndex::open(None, &[("Porch".to_owned(), "rtsp://a/b".to_owned())]).unwrap();
    let f = HassFactory::new(Pool::new(Settings::default())).with_files(index);
    // A name needs no instance when the files may hold it...
    assert!(plan(&f, "hass:Porch").unwrap().no_live.as_deref().is_some_and(|w| w.contains("hass.url")));
    // ...but #live does, and #static takes only names from the files.
    assert!(plan(&f, "hass:Porch#live").err().unwrap().to_string().contains("hass.url"));
    assert!(plan(&f, "hass://ha:8123?entity_id=camera.p&token=t#static").is_err());
    let none = HassFactory::new(Pool::new(Settings::default()));
    assert!(plan(&none, "hass:Porch#static").err().unwrap().to_string().contains("hass.config"));
}
