#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

fn resolved(method: &str, uri: &str) -> Option<Resolved> {
    resolve(method, &uri.parse::<Uri>().unwrap())
}

fn checks(method: &str, uri: &str) -> Vec<Required> {
    match resolved(method, uri) {
        Some(Resolved::Checks(checks)) => checks,
        other => panic!("{method} {uri}: {other:?}"),
    }
}

fn need(action: Action, protocol: Protocol, subject: Subject) -> Required {
    Required { action, protocol, subject }
}

fn named(name: &str) -> Subject {
    Subject::Named(name.to_owned())
}

#[test]
fn a_pattern_matches_whole_segments() {
    assert!(matches("/api/streams", "/api/streams"));
    assert!(!matches("/api/streams", "/api/streams/"));
    assert!(!matches("/api/streams", "/api/streams.dot"));
    assert!(matches("/stream/{id}/info", "/stream/cam1/info"));
    assert!(!matches("/stream/{id}/info", "/stream//info"), "an empty segment is no id");
    assert!(!matches("/stream/{id}/info", "/stream/a/b/info"));
    assert!(matches("/debug/pprof/", "/debug/pprof/"));
    assert!(!matches("/debug/pprof", "/debug/pprof/"));
}

#[test]
fn the_action_names_round_trip_and_the_path_ones_are_those_of_the_contract() {
    for action in Action::ALL {
        assert_eq!(Action::parse(action.as_str()), Some(action));
    }
    assert_eq!(Action::parse("admin"), None);
    let per_stream: Vec<&str> = Action::ALL.into_iter().filter(|a| a.needs_path()).map(Action::as_str).collect();
    assert_eq!(per_stream, ["publish", "read", "playback", "streams", "talk", "record"]);
}

#[test]
fn a_listing_is_filtered_and_a_named_read_is_checked_on_its_name() {
    assert_eq!(checks("GET", "/api/streams"), [need(Action::Read, Protocol::Http, Subject::Listing)]);
    assert_eq!(checks("GET", "/api/streams?src=cam1"), [need(Action::Read, Protocol::Http, named("cam1"))]);
    assert_eq!(checks("GET", "/api/preload"), [need(Action::Read, Protocol::Http, Subject::Listing)]);
    assert_eq!(checks("PUT", "/api/preload?src=cam1"), [need(Action::Read, Protocol::Http, named("cam1"))]);
}

#[test]
fn a_recording_is_played_back_under_the_stream_src_or_path_names() {
    assert_eq!(checks("GET", "/api/recordings"), [need(Action::Playback, Protocol::Http, Subject::Listing)]);
    for query in ["src=cam1", "path=cam1", "path=other&src=cam1"] {
        for route in ["list", "get", "segments"] {
            let uri = format!("/api/recordings/{route}?{query}");
            assert_eq!(checks("GET", &uri), [need(Action::Playback, Protocol::Http, named("cam1"))], "{uri}");
        }
    }
}

#[test]
fn a_read_only_grant_cannot_make_the_server_open_a_source() {
    // go2rtc's GetOrPatch: `name=` beside `src=` opens the source as `name`.
    assert_eq!(checks("GET", "/api/frame.jpeg?src=cam1"), [need(Action::Read, Protocol::Http, named("cam1"))]);
    assert_eq!(
        checks("GET", "/api/stream.mp4?src=rtsp://x/y&name=new"),
        [need(Action::Streams, Protocol::Http, named("new")), need(Action::Read, Protocol::Http, named("rtsp://x/y"))]
    );
}

#[test]
fn a_stream_change_is_checked_on_the_name_it_writes() {
    assert_eq!(
        checks("PUT", "/api/streams?name=cam2&src=rtsp://x"),
        [need(Action::Streams, Protocol::Http, named("cam2"))]
    );
    let derived = crate::streams::named_after("rtsp://x");
    assert_eq!(checks("PUT", "/api/streams?src=rtsp://x"), [need(Action::Streams, Protocol::Http, named(&derived))]);
    assert_eq!(
        checks("PUT", "/api/streams?name=b&from=a&src=x"),
        [need(Action::Streams, Protocol::Http, named("b")), need(Action::Streams, Protocol::Http, named("a"))]
    );
    assert_eq!(checks("DELETE", "/api/streams?src=cam1"), [need(Action::Streams, Protocol::Http, named("cam1"))]);
    // A maintenance slate changes what the stream's readers see (F24P3).
    for method in ["POST", "DELETE"] {
        assert_eq!(checks(method, "/api/slate?src=cam1"), [need(Action::Streams, Protocol::Http, named("cam1"))]);
    }
    assert_eq!(
        checks("DELETE", "/api/publish?id=7"),
        [need(Action::Streams, Protocol::Http, Subject::ById("7".into()))]
    );
    assert_eq!(
        checks("POST", "/api/streams?src=cam1&dst=rtmp://y"),
        [need(Action::Streams, Protocol::Http, named("cam1")), need(Action::Read, Protocol::Http, named("cam1"))]
    );
}

#[test]
fn a_missing_name_is_the_empty_one() {
    assert_eq!(checks("DELETE", "/api/streams"), [need(Action::Streams, Protocol::Http, named(""))]);
    assert_eq!(checks("PUT", "/api/streams"), [need(Action::Streams, Protocol::Http, named(""))]);
}

#[test]
fn the_protocol_is_the_one_the_route_speaks() {
    assert_eq!(checks("POST", "/api/webrtc?src=cam1"), [need(Action::Read, Protocol::Webrtc, named("cam1"))]);
    // A publisher's offer is asked `Publish` on `dst`, never `Read` of no name.
    assert_eq!(checks("POST", "/api/webrtc?dst=cam1"), [need(Action::Publish, Protocol::Webrtc, named("cam1"))]);
    assert_eq!(checks("POST", "/api/webrtc?src=&dst=cam1"), [need(Action::Publish, Protocol::Webrtc, named("cam1"))]);
    assert_eq!(
        checks("POST", "/api/webrtc?src=cam2&dst=cam1"),
        [need(Action::Publish, Protocol::Webrtc, named("cam1")), need(Action::Read, Protocol::Webrtc, named("cam2"))]
    );
    assert_eq!(checks("GET", "/api/stream.m3u8?src=cam1"), [need(Action::Read, Protocol::Hls, named("cam1"))]);
    assert_eq!(checks("GET", "/api/stream.mpd?src=cam1"), [need(Action::Read, Protocol::Hls, named("cam1"))]);
}

#[test]
fn the_control_routes_need_api_and_the_configuration_needs_config() {
    let api = [need(Action::Api, Protocol::Http, Subject::None)];
    for (method, uri) in [
        ("POST", "/api/restart"),
        ("POST", "/api/exit"),
        ("GET", "/api/streams.dot"),
        ("DELETE", "/api/log"),
        ("PUT", "/api/webrtc/ice"),
        ("GET", "/api/v1/streams/cam1"),
        ("POST", "/api/hooks/flush"),
    ] {
        assert_eq!(checks(method, uri), api, "{method} {uri}");
    }
    for method in ["GET", "POST", "PATCH"] {
        assert_eq!(checks(method, "/api/config"), [need(Action::Config, Protocol::Http, Subject::None)]);
    }
    assert_eq!(checks("GET", "/api/v1/profile"), [need(Action::Pprof, Protocol::Http, Subject::None)]);
}

#[test]
fn an_id_in_the_path_is_the_stream_and_is_decoded() {
    assert_eq!(checks("POST", "/stream/cam%201/add"), [need(Action::Streams, Protocol::Http, named("cam 1"))]);
    assert_eq!(checks("POST", "/stream/a+b/add"), [need(Action::Streams, Protocol::Http, named("a+b"))]);
    assert_eq!(checks("GET", "/stream/cam1/channel/0/info"), [need(Action::Read, Protocol::Http, named("cam1"))]);
    assert_eq!(checks("POST", "/stream/cam1/channel/0/webrtc"), [need(Action::Read, Protocol::Webrtc, named("cam1"))]);
    assert_eq!(checks("GET", "/streams"), [need(Action::Read, Protocol::Http, Subject::Listing)]);
}

#[test]
fn a_session_resource_is_a_capability_and_the_socket_is_checked_per_message() {
    assert_eq!(resolved("PATCH", "/api/webrtc/abc"), Some(Resolved::Capability));
    assert_eq!(resolved("DELETE", "/api/webrtc/abc"), Some(Resolved::Capability));
    assert_eq!(resolved("GET", "/api/hls/segment.m4s?id=1"), Some(Resolved::Capability));
    assert_eq!(resolved("GET", "/api/ws?src=cam1"), Some(Resolved::Socket));
    assert_eq!(socket_message("webrtc", "cam1"), Some(need(Action::Read, Protocol::Webrtc, named("cam1"))));
    assert_eq!(socket_message("hls", "cam1"), Some(need(Action::Read, Protocol::Hls, named("cam1"))));
    for kind in ["mse", "mp4", "mjpeg"] {
        assert_eq!(socket_message(kind, "cam1"), Some(need(Action::Read, Protocol::Http, named("cam1"))), "{kind}");
    }
    assert_eq!(socket_message("ping", "cam1"), None);
    assert_eq!(
        socket_publish("cam1"),
        need(Action::Publish, Protocol::Webrtc, named("cam1")),
        "a dst socket publishes"
    );
}

#[test]
fn the_login_and_its_page_are_public_and_the_other_pages_need_a_grant() {
    assert_eq!(resolved("POST", "/api/login"), Some(Resolved::Public));
    assert_eq!(resolved("GET", "/api/login"), Some(Resolved::Public));
    assert_eq!(resolved("POST", "/api/logout"), Some(Resolved::Public));
    assert_eq!(resolved("GET", "/login.html"), Some(Resolved::Public));
    assert_eq!(resolved("GET", "/log.html"), Some(Resolved::Grant));
    assert_eq!(resolved("HEAD", "/log.html"), Some(Resolved::Grant));
    assert_eq!(resolved("GET", "/api"), Some(Resolved::Grant));
    assert_eq!(resolved("GET", "/debug/pprof/heap"), Some(Resolved::Own));
}

#[test]
fn a_route_with_no_row_is_unclassified() {
    assert_eq!(resolved("GET", "/no/such/route"), None);
    assert_eq!(resolved("DELETE", "/api"), None);
    assert_eq!(resolved("PUT", "/api/login"), None);
    assert_eq!(resolved("POST", "/log.html"), None);
}

#[test]
fn mediamtx_v3_routes_are_the_api_action_and_a_wildcard_takes_slashes() {
    let api = vec![need(Action::Api, Protocol::Http, Subject::None)];
    for uri in [
        "/v3/info",
        "/v3/paths/list?page=1",
        "/v3/paths/get/cam",
        "/v3/paths/get/live/cam",
        "/v3/paths/get//cam",
        "/v3/paths/get/",
        "/v3/paths/static-sources/get/a/b/c",
        "/v3/paths/forward-dests/get?path=cam&id=x",
    ] {
        assert_eq!(checks("GET", uri), api, "{uri}");
    }
    assert!(resolved("POST", "/v3/paths/get/cam").is_none(), "only GET is bound");
    assert!(resolved("GET", "/v3/paths/get").is_none(), "the wildcard needs a name");
    assert!(matches("/v3/paths/get/{*name}", "/v3/paths/get/x"));
    assert!(!matches("/v3/paths/get/{*name}", "/v3/paths/get"));
}

#[test]
fn a_name_with_slashes_is_checked_whole_on_mediamtxs_routes() {
    for (method, uri, action, protocol) in [
        ("POST", "/live/cam1/whep", Action::Read, Protocol::Webrtc),
        ("POST", "/live/cam1/whip", Action::Publish, Protocol::Webrtc),
        ("GET", "/live/cam1/index.m3u8", Action::Read, Protocol::Hls),
        ("HEAD", "/live/cam1/index.m3u8", Action::Read, Protocol::Hls),
    ] {
        assert_eq!(checks(method, uri), [need(action, protocol, named("live/cam1"))], "{method} {uri}");
    }
    assert_eq!(checks("GET", "/cam/index.m3u8"), [need(Action::Read, Protocol::Hls, named("cam"))]);
    assert_eq!(resolved("DELETE", "/live/cam1/whep/ab12"), Some(Resolved::Capability));
    assert_eq!(resolved("OPTIONS", "/live/cam1/whep"), Some(Resolved::Grant));
    for uri in ["/api/x/whep", "/live/%63am1/whep", "/live/../whep"] {
        assert_eq!(resolved("POST", uri), None, "{uri}");
    }
}
