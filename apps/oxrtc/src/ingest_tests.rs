use oxrtc_core::{Drivers, Limits, PublishRequest};

use super::*;

fn hub() -> Arc<Hub> {
    Hub::new(Drivers::new(), Limits::default())
}

fn config(yaml: &str) -> Config {
    oxrtc_api::config::parse(yaml).unwrap().0
}

fn ask(
    ingest: &Ingest,
    peer: &str,
    credentials: Option<&oxrtc_core::Credentials>,
) -> Result<(), oxrtc_core::PublishRefusal> {
    ingest
        .check(&PublishRequest { protocol: "rtsp", path: "cam", peer: peer.parse().unwrap(), credentials })
        .map(|_| ())
}

#[test]
fn the_rtsp_server_is_given_the_registry_only_while_publishing_is_on() {
    let hub = hub();
    for text in ["", "rtsp:\n  publish: off\n  username: u\n  password: p\n"] {
        let config = config(text);
        let ingest = build(&config, &hub);
        assert!(rtsp_ingest(&config, &ingest).is_none(), "{text:?}");
        assert_eq!(ingest.policy("rtsp"), PublishPolicy::Off);
    }
    let on = config("rtsp:\n  publish: streams\n");
    assert!(rtsp_ingest(&on, &build(&on, &hub)).is_some());
}

#[test]
fn http_ingest_is_let_in_as_the_api_let_it_in_and_only_into_streams_that_exist() {
    let hub = hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    // A credential on RTSP publishing does not become a second one on HTTP.
    let ingest = build(&config("rtsp:\n  publish: off\n  username: u\n  password: p\n"), &hub);
    let from = |path| {
        ingest.check(&PublishRequest {
            protocol: oxrtc_api::INGEST_PROTOCOL,
            path,
            peer: "192.168.1.9:5000".parse().unwrap(),
            credentials: None,
        })
    };
    assert!(from("cam").is_ok());
    assert!(matches!(from("nothing"), Err(oxrtc_core::PublishRefusal::NoSuchStream)));
    assert!(matches!(ask(&ingest, "192.168.1.9:5000", None), Err(oxrtc_core::PublishRefusal::Disabled)));
}

#[test]
fn the_readers_credential_is_the_publishers_unless_the_file_gives_one() {
    let hub = hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let readers = build(&config("rtsp:\n  publish: streams\n  username: viewer\n  password: vp\n"), &hub);
    let given = oxrtc_core::Credentials::new("viewer", "vp");
    assert!(ask(&readers, "192.168.1.9:5000", Some(&given)).is_ok());
    assert!(matches!(ask(&readers, "192.168.1.9:5000", None), Err(oxrtc_core::PublishRefusal::NeedCredentials)));

    let own = build(
        &config(
            "rtsp:\n  publish: streams\n  username: viewer\n  password: vp\n  publish_username: cam\n  publish_password: cp\n",
        ),
        &hub,
    );
    assert!(
        matches!(ask(&own, "192.168.1.9:5000", Some(&given)), Err(oxrtc_core::PublishRefusal::BadCredentials)),
        "a reader's credential does not publish once the file names a publisher's"
    );
    assert!(ask(&own, "192.168.1.9:5000", Some(&oxrtc_core::Credentials::new("cam", "cp"))).is_ok());
}

#[test]
fn with_no_credential_only_the_machine_itself_publishes() {
    let hub = hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = build(&config("rtsp:\n  publish: streams\n"), &hub);
    assert!(ask(&ingest, "127.0.0.1:5000", None).is_ok());
    assert!(matches!(ask(&ingest, "192.168.1.9:5000", None), Err(oxrtc_core::PublishRefusal::Forbidden)));
}

#[test]
fn loopback_needs_the_credential_too_unless_local_auth_is_off() {
    let hub = hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let strict = build(&config("rtsp:\n  publish: streams\n  username: u\n  password: p\n"), &hub);
    assert!(matches!(ask(&strict, "127.0.0.1:5000", None), Err(oxrtc_core::PublishRefusal::NeedCredentials)));
    let free = build(&config("rtsp:\n  publish: streams\n  username: u\n  password: p\n  local_auth: false\n"), &hub);
    assert!(ask(&free, "127.0.0.1:5000", None).is_ok());
    assert!(matches!(ask(&free, "192.168.1.9:5000", None), Err(oxrtc_core::PublishRefusal::NeedCredentials)));
}

#[test]
fn the_bounds_and_the_override_switch_reach_the_registry() {
    let ingest = build(
        &config(
            "rtsp:\n  publish: any\n  max_publishers: 5\n  max_publishers_per_ip: 2\n  override_publisher: false\n",
        ),
        &hub(),
    );
    assert_eq!(ingest.config().max_publishers, 5);
    assert_eq!(ingest.config().max_per_address, 2);
    assert!(!ingest.config().override_publisher);
    assert_eq!(ingest.policy("rtsp"), PublishPolicy::Any);
    let defaults = build(&config("rtsp:\n  publish: streams\n"), &hub());
    assert_eq!(defaults.config().max_publishers, 64);
    assert!(defaults.config().override_publisher);
}
