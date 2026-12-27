//! Tests of the whitelists: which kind of input gets which, and that an
//! operator's own is never hidden behind ours.

use super::*;

#[test]
fn the_kind_of_an_input_is_its_scheme() {
    for (url, kind) in [
        ("rtsp://cam/live", Some(InputKind::Rtsp)),
        ("RTSPS://cam/live", Some(InputKind::Rtsp)),
        ("rtsp://127.0.0.1:8554/camera_1?video", Some(InputKind::Rtsp)),
        ("http://cam/stream.mjpeg", Some(InputKind::Http)),
        ("HTTPS://cam/live.m3u8", Some(InputKind::Http)),
        ("file:///etc/passwd", None),
        ("concat:a|b", None),
        ("udp://@:1234", None),
        ("camera_1", None),
    ] {
        assert_eq!(InputKind::of_url(url), kind, "{url}");
    }
}

#[test]
fn each_kind_gets_the_protocols_it_needs_and_none_that_reaches_a_file_or_a_datagram() {
    for kind in [InputKind::Rtsp, InputKind::Http] {
        let list: Vec<&str> = kind.protocols().split(',').collect();
        for banned in ["file", "pipe", "concat", "subfile", "data", "async", "cache", "unix", "lavfi", "httpproxy"] {
            assert!(!list.contains(&banned), "{kind:?} allows {banned}");
        }
        assert!(list.contains(&"tcp") && list.contains(&"tls"), "{kind:?}");
    }
    // An HTTP input (a playlist, a redirect) cannot open a datagram socket; an RTSP one needs them for RTP.
    assert!(!HTTP.split(',').any(|p| matches!(p, "udp" | "rtp")));
    assert!(RTSP.split(',').any(|p| p == "udp") && RTSP.split(',').any(|p| p == "rtp"));
    assert_eq!(FILE.split(',').collect::<Vec<_>>(), ["file", "crypto"]);
}

#[test]
fn the_input_is_given_its_whitelist_in_front_and_an_operator_s_own_stays() {
    let input = "-fflags nobuffer -flags low_delay -i {input}";
    assert_eq!(guard(InputKind::Http, input), format!("-protocol_whitelist {HTTP} {input}"));
    let own = "-protocol_whitelist rtsp,tcp,rtp,udp -i {input}";
    assert_eq!(guard(InputKind::Rtsp, own), own);
    // Only a word of its own counts: a value that merely holds the text is no whitelist.
    let value = "-user_agent -protocol_whitelist_x -i {input}";
    assert!(guard(InputKind::Http, value).starts_with("-protocol_whitelist http,"));
}

#[test]
fn the_demuxers_of_a_file_are_single_files_and_leave_out_the_ones_that_name_others() {
    let list: Vec<&str> = FILE_DEMUXERS.split(',').collect();
    for banned in
        ["hls", "applehttp", "dash", "concat", "image2", "image2pipe", "sdp", "rtsp", "lavfi", "tee", "ffmetadata"]
    {
        assert!(!list.contains(&banned), "{banned}");
    }
    for needed in ["mov", "matroska", "mpegts", "avi", "wav", "flac", "ogg", "mp3", "aac", "h264", "hevc"] {
        assert!(list.contains(&needed), "{needed}");
    }
    assert!(!FILE_DEMUXERS.contains(char::is_whitespace));
}
