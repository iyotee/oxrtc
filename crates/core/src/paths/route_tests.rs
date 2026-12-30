use super::*;

fn target(path: &str) -> RtspTarget {
    rtsp_target(path, None).expect("a path that decodes")
}

#[test]
fn slashes_at_the_edges_go_and_inner_ones_stay() {
    assert_eq!(target("/live/cam1").path(), "live/cam1");
    assert_eq!(target("//a//b//").path(), "a//b");
    assert_eq!(target("/").path(), "");
    assert_eq!(target("").path(), "");
}

#[test]
fn escapes_are_decoded_once() {
    assert_eq!(target("/a%20b").path(), "a b");
    assert_eq!(target("/caf%C3%A9").path(), "café");
    assert_eq!(target("/x%3Ay").path(), "x:y");
    assert_eq!(target("/a%2Fb").path(), "a/b");
    // Decoded once: the result of a decoding is not decoded again.
    assert_eq!(target("/a%2520b").path(), "a%20b");
    assert_eq!(target("/a+b").path(), "a+b");
}

#[test]
fn a_bad_escape_or_bytes_that_are_not_utf8_are_refused() {
    assert_eq!(rtsp_target("/a%2", None), Err(TargetError::BadEscape));
    assert_eq!(rtsp_target("/a%zz", None), Err(TargetError::BadEscape));
    assert_eq!(rtsp_target("/a%", None), Err(TargetError::BadEscape));
    assert_eq!(rtsp_target("/a%ff", None), Err(TargetError::NotUtf8));
}

#[test]
fn the_query_is_kept_as_written() {
    let t = rtsp_target("/cam", Some("video=h264&x=%23")).expect("ok");
    assert_eq!(t.query(), "video=h264&x=%23");
    assert_eq!(rtsp_target("/cam", None).expect("ok").query(), "");
}

#[test]
fn a_decoded_name_is_still_checked() {
    for bad in ["/a%00b", "/%2E%2E/x", "/a/%2e%2e/b", "/a%3Fb", "/a%5Cb", "/http%3A%2F%2Fx", "/_publish/t"] {
        assert!(target(bad).stream_name().is_err(), "{bad}");
    }
    for good in ["/live/cam1", "/a%20b", "/x%3Ay"] {
        assert!(target(good).stream_name().is_ok(), "{good}");
    }
    let long = format!("/{}", "a".repeat(257));
    assert_eq!(target(&long).stream_name(), Err(NameError::TooLong));
    let edge = format!("/{}", "a".repeat(256));
    assert!(target(&edge).stream_name().is_ok());
}

#[test]
fn a_control_suffix_is_stripped_only_on_request() {
    let t = target("/cam/trackID=0");
    assert_eq!(t.path(), "cam/trackID=0");
    assert_eq!(t.without_control(), Some("cam"));
    assert_eq!(target("/live/cam1/streamid=12").without_control(), Some("live/cam1"));
    assert_eq!(target("/a/b").without_control(), None);
    assert_eq!(target("/trackID=0").without_control(), None);
    assert_eq!(target("/cam/trackID=").without_control(), None);
    assert_eq!(target("/cam/trackID=1x").without_control(), None);
    assert_eq!(target("/cam/trackID=1234").without_control(), None);
    assert_eq!(target("/cam/TRACKID=1").without_control(), None);
    // The stripped path is itself a path; a second strip takes a second control only.
    assert_eq!(target("/cam/trackID=0/trackID=1").without_control(), Some("cam/trackID=0"));
}

/// MediaMTX 1.21.3's `^/(.+?)/(whip|whep)$` and the route with an id.
#[test]
fn a_route_tail_takes_every_segment_before_the_action() {
    let read = |path| split_route_tail(path, &["whip", "whep"], &["whip", "whep"]);
    let tail = |name, action, id| Some(RouteTail { name, action, id });
    assert_eq!(read("/cam/whep"), tail("cam", "whep", None));
    assert_eq!(read("/a/b/c/whep"), tail("a/b/c", "whep", None));
    assert_eq!(read("/a/whep/whip"), tail("a/whep", "whip", None));
    assert_eq!(read("/a/b/whep/0123"), tail("a/b", "whep", Some("0123")));
    for no in ["/whep", "cam/whep", "/a//whep", "/a/../whep", "/./whep", "//whep", "/a/whep/", "/a/whep/..", "/a/b", ""]
    {
        assert_eq!(read(no), None, "{no}");
    }
}
