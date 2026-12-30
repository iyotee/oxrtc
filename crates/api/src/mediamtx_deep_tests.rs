use super::*;

#[test]
fn a_name_with_slashes_is_read_before_its_action() {
    let read = |path| deep(path).map(|tail| (tail.name, pattern(&tail), tail.id));
    assert_eq!(read("/live/cam1/whep"), Some(("live/cam1", "/{name}/whep", None)));
    assert_eq!(read("/a/b/c/whip"), Some(("a/b/c", "/{name}/whip", None)));
    assert_eq!(read("/a/b/whep/x1"), Some(("a/b", "/{name}/whep/{id}", Some("x1"))));
    assert_eq!(read("/a/b/index.m3u8"), Some(("a/b", "/{name}/index.m3u8", None)));
}

#[test]
fn another_routes_path_one_segment_and_what_is_no_name_are_left_alone() {
    let long = format!("/a/{}/whep", "n".repeat(MAX_PATH));
    for no in [
        "/cam/whep",
        "/cam/whep/x1",
        "/cam/index.m3u8",
        "/api/x/whep",
        "/stream/x/channel/0/hls/live/index.m3u8",
        "/ui/x/index.m3u8",
        "/v3/x/whep",
        "/a/%63am/whep",
        "/a/../whep",
        "/a//whep",
        "/a/b c/whep",
        "/a/b/publish",
        long.as_str(),
    ] {
        assert_eq!(deep(no), None, "{no}");
    }
}

#[test]
fn the_playlists_query_keeps_the_media_and_drops_src() {
    assert_eq!(media_query(""), "video&audio=aac,opus");
    assert_eq!(media_query("src=other&s%72c=x&a=1"), "a=1&video&audio=aac,opus");
    assert_eq!(media_query("mp4=flac&src=other"), "mp4=flac");
    assert_eq!(media_query("video=h264"), "video=h264");
}

#[test]
fn a_session_id_of_this_layout_is_kept_out_of_a_log_line() {
    use crate::resource::loggable;
    assert_eq!(loggable("/live/cam1/whep/0123abcd"), "/{name}/whep/{id}");
    assert_eq!(loggable("/cam/whip/0123abcd"), "/{name}/whip/{id}");
    assert_eq!(loggable("/live/cam1/whep"), "/live/cam1/whep");
    assert_eq!(loggable("/api/webrtc/ice"), "/api/webrtc/ice");
}
