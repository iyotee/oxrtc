//! An HLS playlist read through FFmpeg (HSPR2, D223): which input template a
//! source gets, and what that template says, word for word.

use std::collections::BTreeMap;

use super::*;
use crate::protocols::HTTP;

fn args_of(spec: &str, config: &[(&str, &str)]) -> Vec<String> {
    let map: BTreeMap<String, String> = config.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&map), "127.0.0.1:8554", "camera_1")
        .unwrap()
        .args_with_whitelist("{output}")
}

fn line(args: &[String]) -> String {
    args.join(" ")
}

/// The input part: from the whitelist to the URL after `-i`.
fn input(args: &[String]) -> String {
    let from = args.iter().position(|a| a == "-protocol_whitelist").unwrap();
    let to = args.iter().position(|a| a == "-i").unwrap() + 2;
    line(&args[from..to])
}

const HLS: &str =
    "-readrate_initial_burst 0.001 -re -extension_picky 0 -rw_timeout 5000000 -fflags nobuffer -flags low_delay";

#[test]
fn a_playlist_url_is_read_with_the_hls_template_behind_the_http_whitelist() {
    for url in ["http://cam/live/index.m3u8", "https://cam/live/index.m3u8?token=abc", "http://cam/INDEX.M3U8"] {
        let args = args_of(&format!("ffmpeg:{url}#video=copy"), &[]);
        assert_eq!(input(&args), format!("-protocol_whitelist {HTTP} {HLS} -i {url}"), "{url}");
    }
}

#[test]
fn a_url_that_is_no_playlist_keeps_go2rtcs_http_template() {
    for url in ["http://cam/video.mjpg", "http://cam/live.m3u8.txt", "http://cam/stream?file=x.m3u8", "http://cam/m3u8"]
    {
        let args = args_of(&format!("ffmpeg:{url}#video=copy"), &[]);
        assert_eq!(
            input(&args),
            format!("-protocol_whitelist {HTTP} -fflags nobuffer -flags low_delay -i {url}"),
            "{url}"
        );
    }
}

#[test]
fn input_hls_names_the_template_for_a_playlist_with_no_extension() {
    let args = args_of("ffmpeg:http://cam/api/hls/token/playlist#video=copy#input=hls", &[]);
    assert_eq!(input(&args), format!("-protocol_whitelist {HTTP} {HLS} -i http://cam/api/hls/token/playlist"));
}

#[test]
fn the_read_timeout_is_the_timeout_of_the_source_or_the_file() {
    let at = |args: &[String]| args.iter().position(|a| a == "-rw_timeout").map(|i| args[i + 1].clone());
    assert_eq!(at(&args_of("ffmpeg:http://cam/a.m3u8#video=copy", &[])).as_deref(), Some("5000000"));
    assert_eq!(at(&args_of("ffmpeg:http://cam/a.m3u8#video=copy#timeout=9", &[])).as_deref(), Some("9000000"));
    assert_eq!(at(&args_of("ffmpeg:http://cam/a.m3u8#video=copy", &[("timeout", "3")])).as_deref(), Some("3000000"));
}

/// go2rtc's rule: a template of the operator's is theirs for what it names.
#[test]
fn the_operators_own_templates_win() {
    let own_http = [("http", "-probesize 1000 -i {input}")];
    let args = args_of("ffmpeg:http://cam/a.m3u8#video=copy", &own_http);
    assert_eq!(input(&args), format!("-protocol_whitelist {HTTP} -probesize 1000 -i http://cam/a.m3u8"));
    // ... but a playlist named `hls` still gets the built-in one.
    let args = args_of("ffmpeg:http://cam/a.m3u8#video=copy#input=hls", &own_http);
    assert_eq!(input(&args), format!("-protocol_whitelist {HTTP} {HLS} -i http://cam/a.m3u8"));

    let own_hls = [("hls", "-allowed_extensions ALL -i {input}")];
    let args = args_of("ffmpeg:http://cam/a.m3u8#video=copy", &own_hls);
    assert_eq!(input(&args), format!("-protocol_whitelist {HTTP} -allowed_extensions ALL -i http://cam/a.m3u8"));
    // and a plain http source is still go2rtc's.
    let args = args_of("ffmpeg:http://cam/x.mjpg#video=copy", &own_hls);
    assert!(input(&args).contains("-fflags nobuffer -flags low_delay -i http://cam/x.mjpg"));
}

#[test]
fn a_rtsp_input_and_a_stream_name_never_get_it() {
    for spec in ["ffmpeg:rtsp://cam/live.m3u8#video=copy", "ffmpeg:camera_1#video=h264"] {
        let args = args_of(spec, &[]);
        assert!(!line(&args).contains("-extension_picky"), "{spec}: {args:?}");
    }
}

mod properties {
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1000))]

        /// Whatever the text, the question is answered and a query or fragment never changes it.
        #[test]
        fn a_playlist_is_told_by_its_path_alone(path in "[a-z0-9/._-]{0,30}", tail in "[?#][ -~]{0,30}|", any in "\\PC{0,60}") {
            let _ = super::super::reads_a_playlist(&any);
            let playlist = format!("{path}.m3u8");
            let with_tail = format!("{playlist}{tail}");
            let hidden = format!("{path}?x={path}.m3u8");
            prop_assert!(super::super::reads_a_playlist(&playlist));
            prop_assert!(super::super::reads_a_playlist(&with_tail));
            // A name in the query is not the path's: `a?x=b.m3u8` is a playlist only if `a` is one.
            prop_assert_eq!(super::super::reads_a_playlist(&hidden), path.to_ascii_lowercase().ends_with(".m3u8"));
        }
    }
}
