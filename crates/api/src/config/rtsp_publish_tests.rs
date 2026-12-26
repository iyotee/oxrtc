use oxrtc_core::PublishPolicy;

use crate::config::{ConfigError, parse};

fn rtsp(yaml: &str) -> Result<super::RtspPublish, ConfigError> {
    parse(yaml).map(|(config, _)| config.rtsp.publish)
}

#[test]
fn publishing_is_off_and_overrides_by_default() {
    let publish = rtsp("rtsp:\n  listen: :8554\n").unwrap();
    assert_eq!(publish.policy, PublishPolicy::Off);
    assert!(publish.override_publisher);
    assert_eq!(publish.max_publishers, None);
}

#[test]
fn every_key_is_read() {
    let publish = rtsp(
        "rtsp:\n  publish: streams\n  publish_username: cam\n  publish_password: pw\n  max_publishers: 10\n  max_publishers_per_ip: 3\n  override_publisher: false\n",
    )
    .unwrap();
    assert_eq!(publish.policy, PublishPolicy::Streams);
    assert_eq!(publish.username.as_deref(), Some("cam"));
    assert_eq!(publish.password.as_deref(), Some("pw"));
    assert_eq!((publish.max_publishers, publish.max_per_address), (Some(10), Some(3)));
    assert!(!publish.override_publisher);
    assert_eq!(rtsp("rtsp:\n  publish: any\n").unwrap().policy, PublishPolicy::Any);
    assert_eq!(rtsp("rtsp:\n  publish: false\n").unwrap().policy, PublishPolicy::Off);
}

#[test]
fn a_file_that_cannot_mean_what_it_says_is_refused_at_start_naming_the_key() {
    for (yaml, key) in [
        ("rtsp:\n  publish: yes-please\n", "rtsp.publish"),
        ("rtsp:\n  publish: 3\n", "rtsp.publish"),
        ("rtsp:\n  publish_username: cam\n", "rtsp.publish_password"),
        ("rtsp:\n  publish_password: pw\n", "rtsp.publish_username"),
        ("rtsp:\n  publish_username: \"a:b\"\n  publish_password: pw\n", "rtsp.publish_username"),
        ("rtsp:\n  max_publishers: 0\n", "rtsp.max_publishers"),
        ("rtsp:\n  max_publishers: 100000\n", "rtsp.max_publishers"),
        ("rtsp:\n  max_publishers: 2\n  max_publishers_per_ip: 3\n", "rtsp.max_publishers_per_ip"),
        ("rtsp:\n  override_publisher: maybe\n", "rtsp.override_publisher"),
    ] {
        let error = rtsp(yaml).expect_err(yaml).to_string();
        assert!(error.contains(key), "{yaml:?}: {error}");
    }
}

#[test]
fn the_password_never_prints() {
    let publish = rtsp("rtsp:\n  publish_username: cam\n  publish_password: hunter2\n").unwrap();
    assert!(!format!("{publish:?}").contains("hunter2"));
}
