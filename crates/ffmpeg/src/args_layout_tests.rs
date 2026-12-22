//! Home Assistant's mirrored and turned camera (D6, narrowed): the exact
//! strings its go2rtc integration writes after `#raw=` become one video
//! filter chain; any other text is still a template name.

use std::collections::BTreeMap;

use super::*;

const RELAY: &str = "127.0.0.1:8554";
const OUTPUT: &str = "rtsp://127.0.0.1:8554/_publish/t";

fn plan_of(spec: &str, config: &[(&str, &str)]) -> Result<Plan, SpecError> {
    let map: BTreeMap<String, String> = config.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&map), RELAY, "camera_1")
}

/// The value of each `-vf` of the command line.
fn filters(args: &[String]) -> Vec<String> {
    args.windows(2).filter(|pair| pair[0] == "-vf").map(|pair| pair[1].clone()).collect()
}

/// Home Assistant's own source, as its integration builds it for a camera
/// whose orientation was set (2026.11.3, `_update_stream_source`).
fn home_assistant(raw: &str) -> String {
    format!("ffmpeg:rtsp://cam/stream1#video=h264#audio=copy#raw={raw}")
}

#[test]
fn a_mirrored_camera_is_one_horizontal_flip_of_its_h264_transcode() {
    let plan = plan_of(&home_assistant("-vf hflip"), &[]).unwrap();
    let args = plan.args(OUTPUT);
    assert_eq!(filters(&args), ["hflip"], "{args:?}");
    assert!(args.iter().any(|a| a == "libx264"), "{args:?}");
    assert!(args.windows(2).any(|w| w == ["-c:a", "copy"]), "{args:?}");
    assert!(plan.transcodes());
    assert_eq!(plan.declared(), None, "the audio is copied: nothing is declared (as before)");
    // The text of the source reaches no argument.
    assert!(!args.iter().any(|a| a == "-vf hflip"), "{args:?}");
}

#[test]
fn each_layout_home_assistant_writes_is_its_filter_chain() {
    for (raw, chain) in [
        ("-vf hflip", "hflip"),
        ("-vf vflip", "vflip"),
        ("-vf transpose=2,vflip", "transpose=2,vflip"),
        ("-vf transpose=1,vflip", "transpose=1,vflip"),
        ("-vf transpose=1", "transpose=1"),
        ("-vf transpose=2", "transpose=2"),
    ] {
        let args = plan_of(&home_assistant(raw), &[]).unwrap().args(OUTPUT);
        assert_eq!(filters(&args), [chain], "{raw}: {args:?}");
    }
}

#[test]
fn a_layout_joins_the_filters_of_the_other_options_in_one_chain() {
    // FFmpeg keeps the last of two -vf: the chain must be one.
    let args = plan_of("ffmpeg:camera_1#video=h264#width=640#raw=-vf hflip", &[]).unwrap().args(OUTPUT);
    assert_eq!(filters(&args), ["scale=640:-1,hflip"], "{args:?}");
    let args = plan_of("ffmpeg:camera_1#video=h264#rotate=90#raw=-vf vflip", &[]).unwrap().args(OUTPUT);
    assert_eq!(filters(&args), ["transpose=1,vflip"], "{args:?}");
}

#[test]
fn a_layout_may_come_with_a_template_of_the_file() {
    let args =
        plan_of("ffmpeg:camera_1#video=h264#raw=my_flags#raw=-vf hflip", &[("my_flags", "-fps_mode:v passthrough")])
            .unwrap()
            .args(OUTPUT);
    assert_eq!(filters(&args), ["hflip"], "{args:?}");
    assert!(args.windows(2).any(|w| w == ["-fps_mode:v", "passthrough"]), "{args:?}");
}

#[test]
fn an_operator_s_template_of_that_name_wins() {
    let args =
        plan_of("ffmpeg:camera_1#video=h264#raw=-vf hflip", &[("-vf hflip", "-vf negate")]).unwrap().args(OUTPUT);
    assert_eq!(filters(&args), ["negate"], "{args:?}");
}

#[test]
fn anything_else_is_not_a_layout() {
    // Not a layout: either refused outright, or (a lawful filter of its own)
    // read as inline arguments, which is the allow-list's doing, not the layouts'.
    for raw in [
        "-vf hflip,movie=secret",
        "-vf hflip  x",
        "-VF hflip",
        "-vf hflip -y out.mp4",
        "-i /etc/passwd",
        "-vf hflip#raw=-y",
    ] {
        let Ok(spec) = SourceSpec::parse(&home_assistant(raw)) else { continue };
        let refused = plan(&spec, &Templates::new(&BTreeMap::new()), RELAY, "camera_1");
        assert!(matches!(&refused, Err(SpecError::Invalid(_))), "{raw:?}: {refused:?}");
    }
    for raw in ["-vf  hflip", "-vf scale=1:1", "-vf transpose=3"] {
        assert!(crate::orientation::layout(raw).is_none(), "{raw:?} is no layout");
    }
}

#[test]
fn the_documents_list_what_the_code_takes() {
    let listed: Vec<&str> = crate::orientation::layouts().collect();
    assert!(listed.contains(&"-vf hflip") && listed.contains(&"-vf transpose=1,vflip"));
    assert_eq!(listed.len(), 10);
}
