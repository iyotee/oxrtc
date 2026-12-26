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
fn nothing_is_built_while_publishing_is_off() {
    assert!(build(&Config::default(), &hub()).is_none());
    assert!(build(&config("rtsp:\n  publish: off\n  username: u\n  password: p\n"), &hub()).is_none());
}

#[test]
fn the_readers_credential_is_the_publishers_unless_the_file_gives_one() {
    let hub = hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let readers = build(&config("rtsp:\n  publish: streams\n  username: viewer\n  password: vp\n"), &hub).unwrap();
    let given = oxrtc_core::Credentials::new("viewer", "vp");
    assert!(ask(&readers, "192.168.1.9:5000", Some(&given)).is_ok());
    assert!(matches!(ask(&readers, "192.168.1.9:5000", None), Err(oxrtc_core::PublishRefusal::NeedCredentials)));

    let own = build(
        &config(
            "rtsp:\n  publish: streams\n  username: viewer\n  password: vp\n  publish_username: cam\n  publish_password: cp\n",
        ),
        &hub,
    )
    .unwrap();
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
    let ingest = build(&config("rtsp:\n  publish: streams\n"), &hub).unwrap();
    assert!(ask(&ingest, "127.0.0.1:5000", None).is_ok());
    assert!(matches!(ask(&ingest, "192.168.1.9:5000", None), Err(oxrtc_core::PublishRefusal::Forbidden)));
}

#[test]
fn loopback_needs_the_credential_too_unless_local_auth_is_off() {
    let hub = hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let strict = build(&config("rtsp:\n  publish: streams\n  username: u\n  password: p\n"), &hub).unwrap();
    assert!(matches!(ask(&strict, "127.0.0.1:5000", None), Err(oxrtc_core::PublishRefusal::NeedCredentials)));
    let free =
        build(&config("rtsp:\n  publish: streams\n  username: u\n  password: p\n  local_auth: false\n"), &hub).unwrap();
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
    )
    .unwrap();
    assert_eq!(ingest.config().max_publishers, 5);
    assert_eq!(ingest.config().max_per_address, 2);
    assert!(!ingest.config().override_publisher);
    assert_eq!(ingest.policy("rtsp"), PublishPolicy::Any);
    let defaults = build(&config("rtsp:\n  publish: streams\n"), &hub()).unwrap();
    assert_eq!(defaults.config().max_publishers, 64);
    assert!(defaults.config().override_publisher);
}
