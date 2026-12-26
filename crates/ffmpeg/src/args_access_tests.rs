//! The protocol whitelist of each input of a plan (F16 FFIN3, D203): go2rtc's
//! vectors in `args_tests.rs` are compared without it, so it is pinned here.

use std::collections::BTreeMap;

use super::*;
use crate::protocols::{HTTP, RTSP};

fn plan_with(spec: &str, config: &[(&str, &str)]) -> Plan {
    let map: BTreeMap<String, String> = config.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&map), "127.0.0.1:8554", "camera_1").unwrap()
}

/// The words after the first `-protocol_whitelist`, and where it is.
fn whitelist(args: &[String]) -> Option<(usize, &str)> {
    let at = args.iter().position(|a| a == "-protocol_whitelist")?;
    Some((at, args.get(at + 1)?.as_str()))
}

#[test]
fn every_input_has_its_kinds_whitelist_before_its_i() {
    for (spec, list) in [
        ("ffmpeg:rtsp://cam/live#video=h264", RTSP),
        ("ffmpeg:rtsps://cam/live#video=copy", RTSP),
        ("ffmpeg:http://cam/stream.mjpeg#video=h264", HTTP),
        ("ffmpeg:https://cam/live.m3u8#video=copy", HTTP),
        ("ffmpeg:camera_1_src#video=h264", RTSP),
        ("ffmpeg:camera_1_src#audio=opus", RTSP),
    ] {
        let args = plan_with(spec, &[]).args_with_whitelist("{output}");
        let (at, said) = whitelist(&args).unwrap_or_else(|| panic!("{spec}: {args:?}"));
        assert_eq!(said, list, "{spec}");
        let input = args.iter().position(|a| a == "-i").unwrap();
        assert!(at < input, "{spec}: the whitelist is an input option and must come before -i: {args:?}");
        assert_eq!(args.iter().filter(|a| *a == "-protocol_whitelist").count(), 1, "{spec}");
        assert!(!list.split(',').any(|p| p == "file" || p == "pipe" || p == "concat"));
    }
}

#[test]
fn a_template_that_says_its_own_whitelist_keeps_it_alone() {
    let own = "-protocol_whitelist rtsp,rtp,tcp -i {input}";
    let args = plan_with("ffmpeg:rtsp://cam/live#video=copy", &[("rtsp", own)]).args_with_whitelist("{output}");
    assert_eq!(whitelist(&args).map(|(_, list)| list), Some("rtsp,rtp,tcp"));
    assert_eq!(args.iter().filter(|a| *a == "-protocol_whitelist").count(), 1, "{args:?}");
}

#[test]
fn the_whitelist_is_not_in_front_of_the_global_arguments_and_the_rate_guess_stays_first() {
    // `-hide_banner -v error` (the `global` template) come before the input's own words.
    let args = plan_with("ffmpeg:camera_1_src#video=h264", &[]).args_with_whitelist("{output}");
    assert_eq!(args.first().map(String::as_str), Some("-hide_banner"));
    assert!(whitelist(&args).is_some_and(|(at, _)| at >= 3), "{args:?}");
}

#[test]
fn a_run_with_a_credential_keeps_the_whitelist_and_puts_the_credential_in_the_url_only() {
    let plan = plan_with("ffmpeg:camera_1_src#video=h264", &[]);
    let args = plan.args_reading_as("{output}", Some(("run", "secret")), &Caps::modern());
    assert!(whitelist(&args).is_some());
    let words: Vec<&String> = args.iter().filter(|a| a.contains("secret")).collect();
    assert_eq!(words.len(), 1, "{args:?}");
    assert!(words.first().is_some_and(|w| w.starts_with("rtsp://run:secret@")));
}
