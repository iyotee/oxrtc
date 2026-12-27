use super::*;

#[test]
fn a_configured_name_has_go2rtcs_freedom() {
    // Measured on go2rtc 1.9.15: every one of these is a stream there.
    for name in
        ["cam", "a/b", "A/B/c", "a b", "ü", "x:y", "Cam 1 (front)", "日本/カメラ", "a@b", "a%20b", "~cam", "a=b&c"]
    {
        assert_eq!(validate_stream_name(name), Ok(()), "{name}");
        assert_eq!(StreamName::parse(name).map(StreamName::into_string), Ok(name.to_owned()));
    }
}

#[test]
fn a_configured_name_refuses_what_ends_a_path_or_climbs_out_of_one() {
    for (name, why) in [
        ("", NameError::Empty),
        ("a?b", NameError::Forbidden),
        ("a#b", NameError::Forbidden),
        ("a\\b", NameError::Forbidden),
        ("rtsp://admin:pw@x", NameError::UrlLike),
        ("a://b", NameError::UrlLike),
        ("a\tb", NameError::Control),
        ("a\nb", NameError::Control),
        ("a\u{7f}b", NameError::Control),
        ("a\u{85}b", NameError::Control),
        ("a\u{2028}b", NameError::Control),
        ("a\0b", NameError::Control),
        ("/a", NameError::EdgeSlash),
        ("a/", NameError::EdgeSlash),
        ("/", NameError::EdgeSlash),
        (".", NameError::DotSegment),
        ("..", NameError::DotSegment),
        ("a/./b", NameError::DotSegment),
        ("a/../b", NameError::DotSegment),
        ("_publish", NameError::Reserved),
        ("_publish/x", NameError::Reserved),
    ] {
        assert_eq!(validate_stream_name(name), Err(why), "{name:?}");
    }
    // A name that only looks like a dot segment, or the reserved word, is fine.
    for name in ["...", "a/.b", "a./b", ".a", "_publisher", "_publish2/x", "x/_publish", "a//b", "a///b"] {
        assert_eq!(validate_stream_name(name), Ok(()), "{name}");
    }
}

#[test]
fn a_name_is_at_most_256_bytes_not_characters() {
    assert_eq!(validate_stream_name(&"a".repeat(256)), Ok(()));
    assert_eq!(validate_stream_name(&"a".repeat(257)), Err(NameError::TooLong));
    // 128 two-byte characters are 256 bytes.
    assert_eq!(validate_stream_name(&"é".repeat(128)), Ok(()));
    assert_eq!(validate_stream_name(&"é".repeat(129)), Err(NameError::TooLong));
    assert_eq!(validate_client_path(&"a".repeat(256)), Ok(()));
    assert_eq!(validate_client_path(&"a".repeat(257)), Err(NameError::TooLong));
}

#[test]
fn a_client_path_is_mediamtxs_grammar() {
    for name in ["cam", "a/b/c", "cam_1", "cam-1", "cam.1", "A9", "a.b/c.d", "...", "a/.b", "a//b"] {
        assert_eq!(ClientPathName::parse(name).map(ClientPathName::into_string), Ok(name.to_owned()), "{name}");
    }
    for name in ["a b", "a:b", "ü", "a@b", "a%20b", "~a", "a=b", "a,b", "a;b", "a+b", "a*b", "a'b", "a$b", "a(b)"] {
        assert_eq!(ClientPathName::parse(name), Err(NameError::NotClientGrammar), "{name}");
    }
    for (name, why) in [
        ("", NameError::Empty),
        ("/a", NameError::EdgeSlash),
        ("a/", NameError::EdgeSlash),
        ("..", NameError::DotSegment),
        ("a/../b", NameError::DotSegment),
        ("_publish/abc", NameError::Reserved),
    ] {
        assert_eq!(ClientPathName::parse(name), Err(why), "{name:?}");
    }
}

#[test]
fn a_client_path_is_always_a_stream_name() {
    for name in ["cam", "a/b", "a.b-c_d/e", "...", "_publisher"] {
        let client = ClientPathName::parse(name).unwrap();
        let stream: StreamName = client.clone().into();
        assert_eq!(stream.as_str(), client.as_str());
    }
}

#[test]
fn the_plain_rule_is_the_one_a_recorder_writes() {
    for name in ["cam", "Cam_1.sub-2", "a.b", &"a".repeat(128)] {
        assert!(is_plain_name(name), "{name}");
    }
    for name in ["", "a b", "a/b", "a\\b", "é", "~a", "a%", "a:b", &"a".repeat(129)] {
        assert!(!is_plain_name(name), "{name}");
    }
}

#[test]
fn an_error_never_holds_the_name() {
    for name in ["secret?", "secret/../x", "\u{1}secret", "/secret"] {
        let shown = StreamName::parse(name).map(drop).unwrap_err().to_string();
        assert!(!shown.contains("secret"), "{shown}");
    }
}

#[test]
fn the_reserved_namespace_is_exactly_publish_and_what_is_under_it() {
    assert!(is_reserved("_publish"));
    assert!(is_reserved("_publish/x"));
    assert!(!is_reserved("_publisher"));
    assert!(!is_reserved("a/_publish"));
    assert!(!is_reserved("_Publish"));
}
