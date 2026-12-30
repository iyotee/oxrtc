use crate::config::parse as read;

#[test]
fn there_is_no_listener_until_the_file_gives_an_address() {
    for text in ["", "rtmp:\n", "rtmp: false\n", "rtmp: {listen: ''}\n"] {
        let (config, warnings) = read(text).unwrap();
        assert!(config.rtmp.listen.is_empty(), "{text:?}");
        assert!(warnings.is_empty(), "{text:?}: {warnings:?}");
    }
    let (config, _) = read("rtmp:\n  listen: \":1935\"\n").unwrap();
    assert_eq!(config.rtmp.listen, ":1935");
    assert!(config.rtmp.override_publisher && !config.rtmp.create_streams);
}

#[test]
fn every_key_is_read() {
    let text = "rtmp:\n  listen: 127.0.0.1:1936\n  max_connections: 10\n  max_connections_per_ip: 2\n  \
                handshake_timeout_seconds: 3\n  read_timeout_seconds: 4\n  write_timeout_seconds: 5\n  \
                max_message_mib: 16\n  queue_max_mib: 6\n  queue_max_seconds: 7\n  create_streams: true\n  \
                override_publisher: false\n";
    let (config, warnings) = read(text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let rtmp = config.rtmp;
    assert_eq!((rtmp.max_connections, rtmp.max_connections_per_ip), (Some(10), Some(2)));
    assert_eq!(
        (rtmp.handshake_timeout_seconds, rtmp.read_timeout_seconds, rtmp.write_timeout_seconds),
        (Some(3), Some(4), Some(5))
    );
    assert_eq!((rtmp.max_message_mib, rtmp.queue.max_mib, rtmp.queue.max_seconds), (Some(16), Some(6), Some(7)));
    assert!(rtmp.create_streams && !rtmp.override_publisher);
}

#[test]
fn a_wrong_value_names_its_key_and_an_unknown_key_is_warned_about() {
    for (text, key) in [
        ("rtmp: true\n", "rtmp"),
        ("rtmp: {max_message_mib: 17}\n", "rtmp.max_message_mib"),
        ("rtmp: {read_timeout_seconds: 0}\n", "rtmp.read_timeout_seconds"),
        ("rtmp: {max_connections: none}\n", "rtmp.max_connections"),
        ("rtmp: {create_streams: 1}\n", "rtmp.create_streams"),
    ] {
        let error = read(text).unwrap_err().to_string();
        assert!(error.contains(key), "{text:?}: {error}");
    }
    let (_, warnings) = read("rtmp: {listne: ':1935'}\n").unwrap();
    assert!(warnings.iter().any(|w| w.contains("rtmp.listne")), "{warnings:?}");
}
